use crate::{check, invalid, path_limit, Files, ARCHIVE, COUNT, TOTAL};
use flate2::{write::DeflateEncoder, Compression, Decompress, FlushDecompress, Status};
use std::io::{Result, Write};

const RATIO: usize = 200;

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (bytes, rest) = input
        .split_at_checked(n)
        .ok_or_else(|| invalid("truncated zip"))?;
    *input = rest;
    Ok(bytes)
}

fn short(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn word(b: &[u8], i: usize) -> u32 {
    u32::from(short(b, i)) | (u32::from(short(b, i + 2)) << 16)
}

fn inflate(payload: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut stream = Decompress::new(false);
    let mut bytes = Vec::new();
    let mut buf = [0; 16384];
    loop {
        let start = stream.total_in() as usize;
        let size = buf.len().min(limit - bytes.len() + 1);
        let status = stream
            .decompress(&payload[start..], &mut buf[..size], FlushDecompress::None)
            .map_err(|_| invalid("invalid deflate stream"))?;
        let n = stream.total_out() as usize - bytes.len();
        check(
            n <= limit - bytes.len(),
            "unpacked size or compression ratio exceeded",
        )?;
        bytes.extend_from_slice(&buf[..n]);
        if status == Status::StreamEnd {
            check(
                stream.total_in() as usize == payload.len(),
                "trailing compressed data",
            )?;
            return Ok(bytes);
        }
        check(
            n != 0 || stream.total_in() as usize != start,
            "unfinished deflate stream",
        )?;
    }
}

pub fn unpack(zip: &[u8]) -> Result<Files> {
    check(zip.len() >= 22, "truncated zip")?;
    let (body, end) = zip.split_at(zip.len() - 22);
    check(
        end.starts_with(b"PK\x05\x06") && word(end, 4) == 0 && short(end, 20) == 0,
        "invalid zip end",
    )?;
    let count = short(end, 10) as usize;
    check(
        (2..=COUNT).contains(&count) && short(end, 8) as usize == count,
        "invalid file count",
    )?;
    let directory_offset = word(end, 16) as usize;
    let (mut data, mut directory) = body
        .split_at_checked(directory_offset)
        .ok_or_else(|| invalid("zip directory offset"))?;
    check(
        directory.len() == word(end, 12) as usize,
        "zip directory size",
    )?;
    let mut files = Files::new();
    let mut remaining = TOTAL;
    for _ in 0..count {
        let c = take(&mut directory, 46)?;
        check(
            c.starts_with(b"PK\x01\x02")
                && short(c, 6) <= 20
                && word(c, 30) == 0
                && short(c, 34) == 0,
            "unsupported zip header or extensions",
        )?;
        let mode = short(c, 40);
        check(
            matches!(mode & 0xf000, 0 | 0x8000) && mode & 0o7000 == 0 && short(c, 38) & !0x27 == 0,
            "special zip entry",
        )?;
        let method = short(c, 10);
        let flags = if method == 8 { 0x806 } else { 0x800 };
        check(
            matches!(method, 0 | 8) && short(c, 8) & !flags == 0,
            "unsupported zip compression or flags",
        )?;
        let name = take(&mut directory, short(c, 28) as usize)?;
        let path = std::str::from_utf8(name).map_err(|_| invalid("zip name"))?;
        let limit = path_limit(path)?.min(remaining);
        check(!files.contains_key(path), "duplicate zip name")?;
        check(
            word(c, 42) as usize == directory_offset - data.len(),
            "non-contiguous zip entries",
        )?;
        let local = take(&mut data, 30)?;
        check(
            local.starts_with(b"PK\x03\x04")
                && local[4..28] == c[6..30]
                && short(local, 28) == 0
                && take(&mut data, name.len())? == name,
            "zip headers disagree",
        )?;
        let payload = take(&mut data, word(c, 20) as usize)?;
        let bytes = if method == 0 {
            check(payload.len() <= limit, "stored file too large")?;
            payload.to_vec()
        } else {
            inflate(payload, limit.min(payload.len().saturating_mul(RATIO)))?
        };
        check(
            bytes.len() == word(c, 24) as usize && crc32fast::hash(&bytes) == word(c, 16),
            "zip size or CRC mismatch",
        )?;
        remaining -= bytes.len();
        files.insert(path.to_owned(), bytes);
    }
    check(
        directory.is_empty() && data.is_empty(),
        "unexpected zip data",
    )?;
    Ok(files)
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

pub fn pack(files: &Files) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, bytes) in files {
        let mut compressor = DeflateEncoder::new(Vec::new(), Compression::fast());
        compressor.write_all(bytes)?;
        let compressed = compressor.finish()?;
        let deflate =
            compressed.len() < bytes.len() && compressed.len().saturating_mul(RATIO) >= bytes.len();
        let data = if deflate { &compressed } else { bytes };
        check(out.len() + data.len() <= ARCHIVE, "archive too large")?;
        let offset = out.len();
        out.extend(b"PK\x03\x04");
        put16(&mut out, 20);
        put16(&mut out, 0);
        put16(&mut out, if deflate { 8 } else { 0 });
        put16(&mut out, 0);
        put16(&mut out, 33);
        put32(&mut out, crc32fast::hash(bytes));
        put32(&mut out, data.len() as u32);
        put32(&mut out, bytes.len() as u32);
        put16(&mut out, name.len() as u16);
        put16(&mut out, 0);

        directory.extend(b"PK\x01\x02");
        put16(&mut directory, 0x0314);
        directory.extend(&out[offset + 4..]);
        put32(&mut directory, 0);
        put16(&mut directory, 0);
        put32(&mut directory, 0o100600 << 16);
        put32(&mut directory, offset as u32);
        directory.extend(name.as_bytes());
        out.extend(name.as_bytes());
        out.extend(data);
    }
    let offset = out.len();
    out.extend(&directory);
    out.extend(b"PK\x05\x06");
    put32(&mut out, 0);
    put16(&mut out, files.len() as u16);
    put16(&mut out, files.len() as u16);
    put32(&mut out, directory.len() as u32);
    put32(&mut out, offset as u32);
    put16(&mut out, 0);
    check(out.len() <= ARCHIVE, "archive too large")?;
    Ok(out)
}

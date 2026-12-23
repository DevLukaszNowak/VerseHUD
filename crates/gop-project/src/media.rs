use crate::{check, invalid, FileType, MIB};
use std::io::Result;

fn short(b: &[u8], i: usize) -> usize {
    u16::from_be_bytes([b[i], b[i + 1]]) as usize
}

fn word(b: &[u8], i: usize) -> usize {
    (short(b, i) << 16) | short(b, i + 2)
}

fn pixels(w: usize, h: usize) -> Result<usize> {
    check(
        (1..=4096).contains(&w) && (1..=4096).contains(&h),
        "invalid image dimensions",
    )?;
    Ok(w * h)
}

fn png(mut b: &[u8]) -> Result<usize> {
    let mut area = 0;
    let mut palette = false;
    let mut color = 0;
    let mut depth = 0;
    let mut started = false;
    let mut data = 0;
    let mut ended = false;
    while b.len() >= 12 {
        let n = word(b, 0);
        check(n <= b.len() - 12, "invalid PNG length")?;
        let tag = &b[4..8];
        check(
            tag.iter().all(u8::is_ascii_alphabetic)
                && tag[2].is_ascii_uppercase()
                && crc32fast::hash(&b[4..8 + n]) as usize == word(b, 8 + n),
            "invalid PNG chunk or CRC",
        )?;
        let chunk = &b[8..8 + n];
        b = &b[12 + n..];
        if area == 0 {
            check(tag == b"IHDR" && n == 13, "missing PNG header")?;
            area = pixels(word(chunk, 0), word(chunk, 4))?;
            depth = chunk[8];
            color = chunk[9];
            check(
                matches!(
                    (color, depth),
                    (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) | (2 | 4 | 6, 8 | 16)
                ) && chunk[10..12] == [0, 0]
                    && chunk[12] <= 1,
                "invalid PNG header",
            )?;
            continue;
        }
        if started && tag != b"IDAT" {
            ended = true
        }
        match tag {
            b"PLTE" => {
                check(
                    !palette
                        && !started
                        && !matches!(color, 0 | 4)
                        && (3..=768).contains(&n)
                        && n.is_multiple_of(3)
                        && (color != 3 || n / 3 <= 1 << depth),
                    "invalid PNG palette",
                )?;
                palette = true;
            }
            b"IDAT" => {
                check(!ended && (color != 3 || palette), "misplaced PNG data")?;
                started = true;
                data += n;
            }
            b"IEND" => {
                check(data > 0 && n == 0 && b.is_empty(), "invalid PNG end")?;
                return Ok(area);
            }
            b"acTL" | b"fcTL" | b"fdAT" => return Err(invalid("animated PNG")),
            _ => check(
                tag[0].is_ascii_lowercase(),
                "unknown or repeated critical PNG chunk",
            )?,
        }
    }
    Err(invalid("incomplete PNG"))
}

fn jpeg(mut b: &[u8]) -> Result<usize> {
    let mut area = 0;
    let mut scanned = false;
    while b.len() >= 2 {
        check(b[0] == 255, "invalid JPEG marker")?;
        let marker = b[1];
        if marker == 255 {
            b = &b[1..];
            continue;
        }
        b = &b[2..];
        if marker == 0xd9 {
            check(b.is_empty() && scanned, "invalid JPEG end")?;
            return Ok(area);
        }
        check(b.len() >= 2, "truncated JPEG")?;
        let n = short(b, 0);
        check(n >= 2 && n <= b.len(), "invalid JPEG length")?;
        match marker {
            0xc0..=0xc2 => {
                check(
                    area == 0 && n >= 11 && b[2] == 8 && n == 8 + 3 * b[7] as usize,
                    "invalid JPEG frame",
                )?;
                area = pixels(short(b, 5), short(b, 3))?;
            }
            0xda => {
                check(
                    area > 0 && n >= 8 && n == 6 + 2 * b[2] as usize,
                    "invalid JPEG scan",
                )?;
                scanned = true;
                b = &b[n..];
                let before = b.len();
                while b.len() >= 2 {
                    if b[0] != 255 {
                        b = &b[1..]
                    } else if matches!(b[1], 0 | 0xd0..=0xd7) {
                        b = &b[2..]
                    } else {
                        break;
                    }
                }
                check(before > b.len(), "empty JPEG scan")?;
                continue;
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => (),
            _ => return Err(invalid("unsupported JPEG marker")),
        }
        b = &b[n..];
    }
    Err(invalid("incomplete JPEG"))
}

fn font(b: &[u8]) -> Result<()> {
    check((12..=8 * MIB).contains(&b.len()), "invalid font size")?;
    let count = short(b, 4);
    let end = 12 + 16 * count;
    check(
        (1..4096).contains(&count) && end <= b.len(),
        "invalid sfnt table count",
    )?;
    let power = count.ilog2() as usize;
    let range = 16 << power;
    check(
        short(b, 6) == range && short(b, 8) == power && short(b, 10) == 16 * count - range,
        "invalid sfnt search fields",
    )?;
    let mut ranges = Vec::with_capacity(count);
    let mut tags = std::collections::BTreeSet::new();
    for row in b[12..end].as_chunks::<16>().0 {
        let start = word(row, 8);
        let len = word(row, 12);
        check(
            tags.insert(&row[..4])
                && start.is_multiple_of(4)
                && start >= end
                && start <= b.len()
                && len <= b.len() - start,
            "invalid sfnt table",
        )?;
        ranges.push((start, start + len));
    }
    ranges.sort_unstable();
    check(
        ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "overlapping sfnt tables",
    )?;
    let last = ranges[count - 1].1;
    check(
        last > end && b.len() - last <= 3 && b[last..].iter().all(|&x| x == 0),
        "trailing font data",
    )
}

pub fn detect(b: &[u8], remaining: &mut usize) -> Result<FileType> {
    check(
        !b.windows(4).any(|x| x == b"PK\x05\x06") || !b.windows(4).any(|x| x == b"PK\x03\x04"),
        "nested zip",
    )?;
    let (kind, area) = if let Some(data) = b.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        (FileType::Png, png(data)?)
    } else if let Some(data) = b.strip_prefix(b"\xff\xd8") {
        (FileType::Jpeg, jpeg(data)?)
    } else if b.starts_with(b"OTTO") || b.starts_with(b"\0\x01\0\0") {
        font(b)?;
        (
            if b[0] == b'O' {
                FileType::Otf
            } else {
                FileType::Ttf
            },
            0,
        )
    } else {
        return Err(invalid("unsupported asset type"));
    };
    check(area <= *remaining, "pixel budget exceeded")?;
    *remaining -= area;
    Ok(kind)
}

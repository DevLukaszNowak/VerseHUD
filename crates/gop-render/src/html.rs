use super::*;

fn varint(bytes: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        bytes.push(n as u8 | 128);
        n >>= 7
    }
    bytes.push(n as u8)
}

pub fn chart_html(session: &Session, path: &Path) -> Result<()> {
    let n = session.frames.len();
    let logged = !session.logged_ns.is_empty();
    if logged && session.logged_ns.len() != n {
        return Err(Error::other("expected a duration for every logged frame"));
    }
    let mut bytes = Vec::with_capacity(n * 4);
    let mut prev = 0;
    let mut failed = false;
    for (i, f) in session.frames.iter().enumerate() {
        if f.present_ns < prev || f.present_ns >= (1 << 53) {
            return Err(Error::other("expected ordered timestamps below 2^53 ns"));
        }
        varint(
            &mut bytes,
            ((f.present_ns - prev) << 1) | u64::from(f.flags & 3 != 0 || failed),
        );
        if logged {
            varint(&mut bytes, session.logged_ns[i])
        }
        prev = f.present_ns;
        failed = f.flags & 2 != 0;
    }
    let notice = if session.meta["system"]["software_rendering"] == true {
        format!("<aside>{WARNING}</aside>")
    } else {
        String::new()
    };
    let name = xml(session.meta["name"].as_str().unwrap_or("–"));
    let (head, tail) = include_str!("chart.html").split_once("/*DATA*/").unwrap();
    let sampled = session.meta["frame_kind"] == "sampled";
    write_atomic(path, |out| {
        write!(
            out,
            "{}const count={n}, logged={logged}, sampled={sampled}, raw=atob('{}');{tail}",
            head.replace("<!--notice-->", &notice)
                .replace("<!--name-->", &name),
            STANDARD.encode(bytes)
        )
    })
}

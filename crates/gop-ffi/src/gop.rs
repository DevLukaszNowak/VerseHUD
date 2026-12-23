mod compose;

use gop_core::{compare::compare, export::Format, Session};
use serde_json::Value;
use std::ffi::OsString;
use std::io::{self, Error, Result};

fn runs(files: &[OsString]) -> Result<Vec<Value>> {
    if files.is_empty() {
        return Err(Error::other("empty group"));
    }
    files
        .iter()
        .map(|p| Ok(Session::open(p)?.summary()))
        .collect()
}

fn render(args: &[OsString]) -> Result<()> {
    use gop_render::{Labels, Source};
    use std::path::Path;
    let (mut scene, mut out, mut width) = (None, None, None);
    let mut labels = Labels::default();
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if !arg.as_encoded_bytes().starts_with(b"--") || arg == "--vs" {
            files.push(arg.clone());
            continue;
        }
        let value = it
            .next()
            .ok_or_else(|| Error::other("missing option value"))?;
        let text = || value.to_str().ok_or_else(|| Error::other("expected UTF-8"));
        match arg.to_str() {
            Some("--scene") => scene = Some(Path::new(value)),
            Some("--out") => out = Some(Path::new(value)),
            Some("--width") => width = Some(text()?.parse::<u32>().map_err(Error::other)?),
            Some("--title") => labels.title = Some(text()?),
            Some("--subtitle") => labels.subtitle = Some(text()?),
            Some("--author") => labels.author = Some(text()?),
            _ => return Err(Error::other(format!("unknown option {arg:?}"))),
        }
    }
    let (Some(scene), Some(out), Some(width)) = (scene, out, width) else {
        return Err(Error::other(
            "expected --scene NAME|PATH --width W --out FILE.png|FILE.svg",
        ));
    };
    if let [file] = files.as_slice() {
        return gop_render::render(
            Source::Single(&Session::open(file)?),
            scene,
            out,
            width,
            labels,
        );
    }
    let mut groups = files.split(|v| v == "--vs");
    let (Some(a), Some(b), None) = (groups.next(), groups.next(), groups.next()) else {
        return Err(Error::other("expected FILE or A... --vs B..."));
    };
    if a.len().max(b.len()) > 4096 {
        return Err(Error::other("at most 4096 runs per group"));
    }
    let (a, b) = (runs(a)?, runs(b)?);
    let mut data = compare(&a, &b);
    for (name, group) in [("a", &a), ("b", &b)] {
        let res = &group[0]["meta"]["graphics"]["resolution"];
        let label = match (res[0].as_u64(), res[1].as_u64()) {
            (Some(w), Some(h))
                if group
                    .iter()
                    .all(|v| v["meta"]["graphics"]["resolution"] == *res) =>
            {
                format!("{}   {w} × {h}", name.to_uppercase())
            }
            _ => format!("Group {}", name.to_uppercase()),
        };
        data[name]["label"] = label.into();
    }
    labels.title.get_or_insert("Frame rate comparison");
    labels.subtitle.get_or_insert("Mean of individual runs");
    gop_render::render(Source::Comparison(&data), scene, out, width, labels)
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, file, out] if cmd=="chart-html" => {
            return gop_render::chart_html(&Session::open(file)?, std::path::Path::new(out))
        }
        [cmd, args @ ..] if cmd=="render" => return render(args),
        [cmd, args @ ..] if cmd=="compose" => return compose::run(args),
        [cmd, file] if cmd=="stats" => Session::open(file)?.summary(),
        [cmd, file, option, out] if cmd=="export" => {
            let name=option.to_str().and_then(|o|o.strip_prefix("--")).ok_or_else(||Error::other("missing format"))?;
            return Session::open(file)?.export(out,Format::parse(name)?)
        }
        [cmd, files @ ..] if cmd=="compare" => {
            let mut groups=files.split(|v|v=="--vs");
            let (Some(a),Some(b),None)=(groups.next(),groups.next(),groups.next()) else {
                return Err(Error::other("expected one --vs"))
            };
            compare(&runs(a)?,&runs(b)?)
        }
        _ => return Err(Error::other(concat!(
            "usage: gop stats FILE | export FILE --json|--json-frames|--frames-csv|--summary-csv OUT",
            " | compare A... --vs B... | render FILE [--vs FILE...] --scene NAME --width W --out PATH",
            " | chart-html FILE OUT.html | compose check|render|export|inspect|import ..."
        ))),
    };
    serde_json::to_writer_pretty(io::stdout().lock(), &result)?;
    println!();
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("gop: {e}");
        std::process::exit(1)
    }
}

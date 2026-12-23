use std::{
    env, fs,
    io::{BufRead, BufReader},
};

pub fn cpu(name: &str) -> String {
    let name = name.replace("(R)", "").replace("(TM)", "");
    let name = name.split(" CPU @").next().unwrap_or_default().trim();
    if let Some((model, cores)) = name
        .strip_suffix("-Core Processor")
        .and_then(|s| s.rsplit_once(' '))
    {
        if cores.parse::<u32>().is_ok() {
            return model.trim_end().to_owned();
        }
    }
    name.to_owned()
}

pub fn gpu(name: &str) -> &str {
    if let Some((model, suffix)) = name.strip_suffix(')').and_then(|s| s.rsplit_once(" (")) {
        if suffix.starts_with("RADV ") || suffix.starts_with("LLVM ") {
            return model;
        }
    }
    name
}

/// The program a player knows. Under Wine every process is called wine64-preloader,
/// the name of the game is then the first word of its command line.
pub fn program(info: &gop_ring::Info) -> String {
    let name = gop_ring::string(&info.executable);
    if !name.starts_with("wine") {
        return name;
    }
    let line = fs::read(format!("/proc/{}/cmdline", info.pid)).unwrap_or_default();
    let first = line.split(|b| *b == 0).next().unwrap_or_default();
    let first = String::from_utf8_lossy(first);
    let last = first.rsplit(['/', '\\']).next().unwrap_or_default();
    if last.to_lowercase().ends_with(".exe") {
        last.to_owned()
    } else {
        name
    }
}

pub fn proton() -> Option<String> {
    let path = env::split_paths(&env::var_os("STEAM_COMPAT_TOOL_PATHS")?).next()?;
    if path.as_os_str().is_empty() {
        return None;
    }
    let file = fs::File::open(path.join("version")).ok()?;
    let line = BufReader::new(file).lines().next()?.ok()?;
    Some(line.split_whitespace().next_back()?.to_owned())
}

pub fn clock() -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut t = std::mem::zeroed();
        libc::localtime_r(&now, &mut t);
        format!("{:02}:{:02}", t.tm_hour, t.tm_min)
    }
}

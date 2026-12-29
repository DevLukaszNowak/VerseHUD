mod hud;
mod recorder;
mod sensors;
mod session;

use gop_ring::{directory, now, string, Reader};
use std::{
    env,
    ffi::OsString,
    fs, io,
    os::unix::{
        fs::DirBuilderExt,
        net::UnixDatagram,
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SEC: u64 = 1_000_000_000;
const SOCKET: &str = "ctl.sock";
/// The command has been started, successfully or not.
static STARTED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed)
}
const USAGE: &str = "usage:
  gop-capture run [options] -- command...
  gop-capture attach --pid PID [options]
  gop-capture list
  gop-capture ctl hud|hud-on|hud-off|reset|record [SECONDS [DELAY]]|stop|layout NAME|PATH|animations on|off
options:
  --hud NAME|PATH   draw the overlay: full, compact, mangohud-equivalent, a layout file
                    or a composition project directory
  --no-animations   show every state at once
  --manual          record only after ctl record
  --state DIR       tell the window about the session there and take its commands
  --duration S  --countdown S  --name N  --game-key K  --out FILE  --dir DIR";
#[derive(Default)]
struct Options {
    duration: Option<u32>,
    countdown: u32,
    name: Option<String>,
    out: Option<PathBuf>,
    dir: Option<PathBuf>,
    game: Option<String>,
    pid: Option<u32>,
    hud: Option<String>,
    state: Option<PathBuf>,
    manual: bool,
    still: bool,
    cmd: Vec<OsString>,
}
fn parse() -> Result<Options> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().ok_or(USAGE)?;
    let mut o = Options::default();
    while let Some(k) = args.next() {
        if k == "--" {
            o.cmd = args.collect();
            break;
        }
        if k == "--manual" {
            o.manual = true;
            continue;
        }
        if k == "--no-animations" {
            o.still = true;
            continue;
        }
        let v = args.next().ok_or(USAGE)?;
        let s = v.to_str().ok_or(USAGE)?;
        match k.to_str() {
            Some("--duration") => o.duration = Some(s.parse()?),
            Some("--countdown") => o.countdown = s.parse()?,
            Some("--out") => o.out = Some(v.into()),
            Some("--dir") => o.dir = Some(v.into()),
            Some("--state") => o.state = Some(v.into()),
            Some("--name") => o.name = Some(s.into()),
            Some("--game-key") => o.game = Some(s.into()),
            Some("--hud") => o.hud = Some(s.into()),
            Some("--pid") => o.pid = Some(s.parse()?),
            _ => return Err(USAGE.into()),
        }
    }
    if o.duration == Some(0)
        || o.pid == Some(0)
        || (o.manual && (o.out.is_some() || o.cmd.is_empty()))
        || (o.hud.is_some() && o.cmd.is_empty())
        || !matches!(
            (mode.to_str(), o.pid, o.cmd.is_empty()),
            (Some("list"), None, true)
                | (Some("run"), None, false)
                | (Some("attach"), Some(_), true)
        )
    {
        return Err(USAGE.into());
    }
    Ok(o)
}
fn root() -> Result<PathBuf> {
    if let Some(p) = env::var_os("GAMEOPT_PERF_DIR") {
        return Ok(p.into());
    }
    // shared with the Steam container, unlike XDG_RUNTIME_DIR
    let base = Some(PathBuf::from("/dev/shm"))
        .filter(|p| p.is_dir())
        .unwrap_or_else(env::temp_dir);
    let p = base.join(format!("gameopt-perf-{}", unsafe { libc::geteuid() }));
    match fs::DirBuilder::new().mode(0o700).create(&p) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => {}
    }
    directory(&p)?;
    Ok(p)
}
fn sessions(root: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(fs::read_dir(root)?
        .flatten()
        .filter(|e| e.file_name().as_encoded_bytes().starts_with(b"run-"))
        .map(|e| e.path())
        .collect())
}
fn rings(path: &Path) -> Vec<(String, Reader)> {
    let (Ok(dir), Ok(entries)) = (directory(path), fs::read_dir(path)) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let r = Reader::open(&dir, &name).ok()?;
            Some((name, r))
        })
        .collect()
}
fn clean(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let known = [".ring", ".hud", ".json", SOCKET];
        if known
            .iter()
            .any(|x| name.as_encoded_bytes().ends_with(x.as_bytes()))
        {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(dir);
}
fn clean_stale(root: &Path) -> io::Result<()> {
    for dir in sessions(root)? {
        let owner = dir
            .file_name()
            .and_then(|n| n.to_str()?.split('-').nth(1)?.parse::<i32>().ok());
        let alive = owner.is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0);
        if !alive && !rings(&dir).iter().any(|r| r.1.active()) {
            clean(&dir)
        }
    }
    Ok(())
}
fn launch(o: &Options, dir: &Path) -> Result<Child> {
    let here = env::current_exe()?;
    let base = here.parent().ok_or("no program directory")?;
    let found: Vec<_> = [
        ("x86_64", "64", ["", "../lib"]),
        ("x86", "32", ["lib32", "../lib32"]),
    ]
    .into_iter()
    .filter_map(|(arch, bits, places)| {
        places
            .iter()
            .find_map(|p| {
                base.join(p)
                    .join("libVkLayer_gameopt_perf.so")
                    .canonicalize()
                    .ok()
            })
            .map(|lib| (arch, bits, lib))
    })
    .collect();
    if found.is_empty() {
        return Err("libVkLayer_gameopt_perf.so not found".into());
    }
    for (arch, bits, lib) in found {
        let manifest = include_str!("../../gop-layer/layer.json.in")
            .replace("\"@LIBRARY@\"", &serde_json::to_string(&lib)?)
            .replace("@ARCH@", arch)
            .replace("@BITS@", bits);
        fs::write(dir.join(format!("gameopt.{arch}.json")), manifest)?;
    }
    let mut paths = vec![dir.to_owned()];
    if let Some(old) = env::var_os("VK_ADD_IMPLICIT_LAYER_PATH") {
        paths.extend(env::split_paths(&old))
    }
    let mut cmd = Command::new(&o.cmd[0]);
    cmd.args(&o.cmd[1..])
        .env("GAMEOPT_PERF", "1")
        .env("GAMEOPT_PERF_DIR", dir)
        .env("VK_ADD_IMPLICIT_LAYER_PATH", env::join_paths(paths)?);
    if o.hud.is_some() {
        cmd.env("GAMEOPT_HUD", "1");
    }
    STARTED.store(true, Ordering::Relaxed);
    Ok(cmd.spawn()?)
}
fn exited(child: &mut Option<Child>) -> io::Result<Option<u8>> {
    let Some(c) = child else { return Ok(None) };
    Ok(c.try_wait()?
        .map(|s| s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)) as u8))
}
/// Orphans of the launcher belong to this process. Reaps them and tells whether any is left.
fn children() -> bool {
    loop {
        match unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } {
            0 => return true,
            pid if pid > 0 => {}
            _ => return false,
        }
    }
}
fn control() -> Result<u8> {
    let words: Vec<_> = env::args().skip(2).collect();
    if words.is_empty() {
        return Err(USAGE.into());
    }
    let socket = UnixDatagram::unbound()?;
    let sent = sessions(&root()?)?
        .iter()
        .filter(|dir| {
            socket
                .send_to(words.join(" ").as_bytes(), dir.join(SOCKET))
                .is_ok()
        })
        .count();
    if sent == 0 {
        return Err("no running session".into());
    }
    Ok(0)
}
fn run() -> Result<u8> {
    if env::args().nth(1).as_deref() == Some("ctl") {
        return control();
    }
    let o = parse()?;
    let root = root()?;
    directory(&root)?;
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM] {
            libc::signal(signal, stop as *const () as libc::sighandler_t);
        }
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1);
    }
    if o.cmd.is_empty() {
        let mut dirs = sessions(&root)?;
        dirs.push(root);
        for dir in dirs {
            for (name, r) in rings(&dir) {
                if !r.active() {
                    continue;
                }
                if o.pid == Some(r.info.pid) {
                    return session::attach(&o, &dir, name, r);
                }
                if o.pid.is_none() {
                    println!(
                        "{}\t{}\t{}x{}\t{}",
                        r.info.pid,
                        string(&r.info.executable),
                        r.info.width,
                        r.info.height,
                        string(&r.info.device)
                    )
                }
            }
        }
        return if o.pid.is_some() {
            Err("no active ring for pid".into())
        } else {
            Ok(0)
        };
    }
    clean_stale(&root)?;
    let dir = root.join(format!("run-{}-{}", std::process::id(), now()));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let mut child = match launch(&o, &dir) {
        Ok(child) => Some(child),
        Err(e) => {
            clean(&dir);
            return Err(e);
        }
    };
    let result = session::run(&o, &dir, &mut child).or_else(|e| {
        eprintln!("gop-capture: {e}, the game keeps running");
        loop {
            if let Some(code) = exited(&mut child)? {
                return Ok(code);
            }
            if STOP.swap(false, Ordering::Relaxed) {
                if let Some(c) = &child {
                    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
                }
            }
            std::thread::sleep(Duration::from_millis(500))
        }
    });
    if exited(&mut child)?.is_some() && !rings(&dir).iter().any(|(_, r)| r.active()) {
        clean(&dir)
    } else {
        let _ = fs::remove_file(dir.join(SOCKET));
    }
    result
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("gop-capture: {e}");
            // a game must start even when nothing can be drawn over it
            if let Some(o) = parse().ok().filter(|o| !o.cmd.is_empty()) {
                if !STARTED.load(Ordering::Relaxed) {
                    let e = Command::new(&o.cmd[0]).args(&o.cmd[1..]).exec();
                    eprintln!("gop-capture: {e}");
                }
            }
            ExitCode::FAILURE
        }
    }
}

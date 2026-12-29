//! A folder shared with the window: it reads what the session does and leaves commands there.
//! `PID.json` is written every second, `PID.cmd` is taken and removed.
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};

pub struct Link {
    state: PathBuf,
    commands: PathBuf,
    last: Value,
}

impl Link {
    pub fn new(dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let pid = std::process::id();
        let commands = dir.join(format!("{pid}.cmd"));
        let _ = fs::remove_file(&commands);
        let app = env::var("SteamAppId").ok().filter(|v| v != "0");
        let mut link = Self {
            state: dir.join(format!("{pid}.json")),
            commands,
            last: json!({"app": app, "ended": false, "saved": null}),
        };
        link.tell(json!({"overlay": "waiting"}));
        Ok(link)
    }
    pub fn tell(&mut self, news: Value) {
        if let (Some(all), Value::Object(news)) = (self.last.as_object_mut(), news) {
            all.extend(news)
        }
        let fresh = self.state.with_extension("new");
        let done = fs::write(&fresh, self.last.to_string());
        if let Err(e) = done.and_then(|_| fs::rename(&fresh, &self.state)) {
            eprintln!("state for the window: {e}")
        }
    }
    pub fn end(&mut self) {
        self.tell(json!({"ended": true, "recording": null}));
        let _ = fs::remove_file(&self.commands);
    }
    pub fn commands(&self) -> Vec<String> {
        let mut text = String::new();
        let Ok(file) = fs::File::open(&self.commands) else {
            return vec![];
        };
        let read = file.take(4096).read_to_string(&mut text);
        let _ = fs::remove_file(&self.commands);
        if read.is_err() {
            return vec![];
        }
        text.lines().map(str::to_owned).collect()
    }
}

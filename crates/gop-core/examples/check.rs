use gop_core::Session;
use std::{env, fs::File};
fn main() {
    let s = Session::read(File::open(env::args_os().nth(1).unwrap()).unwrap()).unwrap();
    assert!(s
        .frames
        .windows(2)
        .all(|p| p[0].present_ns <= p[1].present_ns));
    if let Some(end) = &s.end {
        assert_eq!(end["frames"], s.frames.len());
    }
    println!(
        "{}",
        serde_json::json!({"frames":s.frames.len(),"first":s.frames.first().map(|f|f.present_ns),"last":s.frames.last().map(|f|f.present_ns),"sensors":s.sensors.len(),"truncated":s.truncated,"end":s.end,"software_rendering":s.meta["system"]["software_rendering"]})
    );
}

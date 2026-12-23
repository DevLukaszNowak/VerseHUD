use gop_hud::{layout::Layout, live::Live, Renderer, Values};
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let json = Layout::builtin(&args[1])
        .map(str::to_owned)
        .unwrap_or_else(|| std::fs::read_to_string(&args[1]).unwrap());
    let layout = Layout::parse(&json).unwrap();
    let mut live = Live::new(layout.window_s);
    let mut t = 0;
    for i in 0..4000u64 {
        let ns = 13_000_000 + (i * 7919 % 997) * 2500 + if i % 157 == 0 { 9_000_000 } else { 0 };
        t += ns;
        live.push(t, ns)
    }
    let mut v = Values {
        recording: true,
        ..Values::default()
    };
    for (k, n) in [
        ("fps", 71.8),
        ("frametime_ms", 13.93),
        ("avg_fps", live.average_fps().unwrap()),
        ("low1_avg_fps", live.low_average_fps(100).unwrap()),
        (
            "low01_avg_fps",
            live.low_average_fps(1000).unwrap_or_default(),
        ),
        ("recording_s", 12.),
        ("gpu.load", 98.),
        ("gpu.temperature_c", 67.),
        ("gpu.power_w", 131.),
        ("gpu.vram_used_bytes", 6.4e9),
        ("gpu.vram_total_bytes", 8589934592.),
        ("cpu.load", 41.),
        ("cpu.temperature_c", 62.),
        ("cpu.mhz", 4075.),
        ("ram.used_bytes", 1.32e10),
    ] {
        v.numbers.insert(k.into(), n);
    }
    for (k, text) in [
        ("gpu.name", "AMD Radeon RX 6600 XT"),
        ("cpu.name", "AMD Ryzen 5 3600"),
        ("gpu.driver", "radv Mesa 26.3.1-arch1.1"),
        ("engine", "VKD3D-Proton"),
        ("resolution", "1920x1080"),
        ("proton", "10.0-4"),
    ] {
        v.texts.insert(k.into(), text.into());
    }
    let mut r = Renderer::new().unwrap();
    let scale = args[3].parse().unwrap();
    r.draw(&layout, scale, &v, &live, t);
    let start = std::time::Instant::now();
    for _ in 0..200 {
        r.draw(&layout, scale, &v, &live, t);
    }
    println!("{:.0} us", start.elapsed().as_micros() as f64 / 200.);
    r.draw(&layout, scale, &v, &live, t)
        .save_png(&args[2])
        .unwrap();
}

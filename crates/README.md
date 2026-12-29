# VerseHUD engine and build

The engine is a set of Rust crates. The window in `python/versehud` uses it through `gop-gui`, and it also works without the window. The C interface can still change.

## Build

```sh
cargo build --release
cargo build --release -p gop-layer --target i686-unknown-linux-gnu
```

The second command needs 32-bit C libraries. `gop-capture` looks for the 64-bit layer next to itself or in `../lib`, and for the 32-bit one in `lib32` or `../lib32`. Copy the 32-bit library from `target/i686-unknown-linux-gnu/release` to `target/release/lib32` to use it from the build folder.

## The window

The window is written in Python with [Slint](https://slint.dev) and has two modes. Basic lets you pick a layout and tick what it shows. Studio adds layers, properties, rules, guides and a timeline. Both work on the same projects.

```sh
cargo build --release -p gop-gui
pip install slint==1.19.1b1
VERSEHUD_ENGINE=target/release/libgop_gui.so PYTHONPATH=python python3 -m versehud
```

`--live` reopens the window after every saved `.slint` file, which helps when changing the look. Colours and sizes are in `data/ui/theme.slint`, translations in `python/versehud/lang`.

## How it works

A small Vulkan layer loads into one game at a time. It timestamps every present and writes 32 bytes to shared memory. It never touches the disk, reads sensors or draws text.

A separate process reads those records, samples the hardware (amdgpu through sysfs, NVIDIA through NVML, Intel i915 and xe through sysfs and fdinfo), computes statistics and prepares the overlay as a finished image. The layer places that image on the frame as one textured rectangle. If the helper process stops, the game keeps running.

Native Vulkan, DXVK and VKD3D-Proton games go through the same path, 64-bit and 32-bit.

## Use

```sh
gop-capture run --hud full -- vkcube
gop-capture run --hud full --manual --dir ~/benchmarks -- %command%   # Steam launch options
gop-capture ctl record 60
gop-capture ctl hud

gop stats run.gobench
gop export run.gobench --frames-csv frames.csv
gop compare before-*.gobench --vs after-*.gobench
gop render run.gobench --scene benchmark-16x9 --width 1920 --out result.png

gop compose check my-hud
gop compose render my-hud --size 1920x1080 --session run.gobench --out preview.png
gop compose export my-hud my-hud.gopkg --title "My HUD" --author Me --license CC0-1.0
gop compose import my-hud.gopkg ~/.local/share/versehud/projects
```

An overlay is a project: a directory with `composition.json` and its images and fonts. Every number, label, shape, gauge and graph is a separate object. Objects can be grouped, saved as reusable components, styled with shared colors and changed by rules, for example when the frame rate drops or a sensor disappears. Projects contain data only and cannot run anything. The overlay reloads whenever the file is saved, and `--no-animations` turns all motion off.

Do not use it with games that have anti-cheat protection. A Vulkan layer can be treated as tampering.

## Crates

| Crate | Purpose |
|---|---|
| `gop-layer` | Vulkan layer: timing and overlay drawing |
| `gop-ring` | shared memory between the game and the helper |
| `gop-capture` | launcher, sensors, live statistics, recording |
| `gop-compose` | projects as data: components, styles, rules, motion, layout |
| `gop-edit` | editing operations with undo |
| `gop-project` | project directories and shareable `.gopkg` packages |
| `gop-hud` | drawing |
| `gop-core` | sessions, metrics, comparison, export |
| `gop-render` | charts and result graphics |
| `gop-ffi` | C library and the `gop` command, used by `python/gameopt_perf` |
| `gop-gui` | connects the VerseHUD window with the engine |

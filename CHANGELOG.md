# Changelog

## 1.1.0 (2026-12-28)

### Added

- Readings from NVIDIA cards with the proprietary driver (NVML): load, video memory, temperature, power and power limit, core and memory clocks, fan speed in percent and what holds the card back. Memory load is saved in recordings.
- Readings from Intel cards (i915 and xe): load and video memory of the game, taken from its fdinfo, so they do not cover the whole card. Clock. Temperature, power and fan only if the driver reports them.
- AMD (amdgpu): power limit, voltage, what holds the card back (gpu_metrics v1.3 and v2.2 to v2.4) and video memory used by the game.
- CPU core panel and busiest core. CPU power where the system allows reading it; many distributions restrict it to root.
- RAM used by the game, RAM temperature (modules with a sensor), disk reads and writes of the game, network traffic of physical adapters.
- Laptop battery power and time left, with two batteries counted together.
- Active add-ons (GameMode, vkBasalt, Lossless Scaling) and whether the game is 32-bit or 64-bit.
- The new readings are saved in benchmark recordings.

### Changed

- A single bar or gauge without a reading is not drawn, so it no longer looks like zero. Ready layouts show a dash next to an empty track.
- Projects that read cards by number (`gpu.card0.load` and similar) no longer get those values. Only the card used by the game is read, so that a sleeping card stays asleep.
- The window lists the global shortcuts that the desktop has granted.
- Captions in the Studio library take two lines.
- More room around the titles in result graphics.

### Fixed

- Temperatures, power, clocks and memory from MangoHud logs were missing in the benchmark view.
- Logs sampled by MangoHud at intervals were shown much shorter than they were.
- The benchmark view failed when a reading stayed at zero for the whole run.
- The overlay preview played sampled MangoHud logs with the sampling rate instead of the frame rate, and kept the last value of a sensor that had disappeared from the recording.
- MangoHud logs with a version header (`log_versioning`) could not be opened.
- Stopping a recording during the countdown could announce the results of the previous one.
- Failed presents were counted as frames in recordings. Older recordings are now counted correctly too.
- Trimming a run could move its frames against its sensors and change the results slightly. Trims made in 1.0.0 are converted.
- A run trimmed to a pause without frames disappeared from the list.
- The SVG chart of a sampled MangoHud log had a wrong time axis.
- Comparing two runs failed when the shorter one had ended before the chosen range.
- A run opened while it was still being recorded kept its first results.
- With the overlay on, a recording kept the first resolution after the game had changed it.
- Ending the program after the launcher had closed could leave the recording unfinished.
- VerseHUD did not start with a damaged settings file, and did not repair a helper with a missing file until “Show in a game” was opened.

NVIDIA and Intel support has only been tested with simulated data, not on real cards.

## 1.0.0 (2026-12-23)

First release.

- Overlays built from separate blocks: each number, label, bar and graph can be moved, resized, coloured, grouped and saved as a component.
- Readings shown as a number, bar, gauge or graph, with rules that change the look when a value crosses a limit.
- Ten ready layouts, Basic mode and Studio mode with layers, rules, guides and a timeline.
- Overlay in Vulkan and Proton games started from Steam, with a layout for each game.
- Benchmark recording, trimming, comparison of two runs and stutter detection. MangoHud logs can be opened.
- Result graphics saved as PNG, JPG, WebP or SVG.
- English and Polish.

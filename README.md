<p align="center">
  <img src="data/share/versehud.svg" alt="VerseHUD logo" width="112">
</p>

<h1 align="center">VerseHUD</h1>

<p align="center">
  Build your own in-game overlay for Linux from separate blocks,<br>
  record benchmarks and turn them into charts.
</p>

<p align="center">
  <img src="data/readme/banner.webp" alt="HUD with FPS, GPU temperature and CPU usage displayed over a game" width="960">
</p>

<p align="center">
  <a href="https://devlukasznowak.github.io/VerseHUD/"><img src="data/readme/website.svg" alt="Website" height="44"></a>
  <a href="https://devlukasznowak.github.io/VerseHUD/guide.html"><img src="data/readme/guide.svg" alt="Guide" height="44"></a>
  <a href="https://github.com/DevLukaszNowak/VerseHUD/releases"><img src="data/readme/download.svg" alt="Download" height="44"></a>
</p>

## What you can do with it

- Put FPS, temperatures, clocks, power, memory and other readings anywhere on the screen, each as its own block
- Show a reading as a number, bar, gauge or graph, and set rules that change its colour when a value crosses a limit
- Turn the overlay on for a Steam game with one switch and give every game its own layout
- Record a benchmark, cut the menu out of it and compare two runs
- Save the results as a chart in PNG, JPG, WebP or SVG
- Work in Basic mode with ready layouts or in Studio with layers and a timeline, in English or Polish

The [website](https://devlukasznowak.github.io/VerseHUD/) describes every feature in detail.

| Studio | Basic |
| --- | --- |
| ![Overlay selected on the canvas with its layers and properties](data/readme/studio.webp) | ![Ready layout with gauges and a list of readings to tick](data/readme/basic.webp) |

| Benchmark | Graphics |
| --- | --- |
| ![Frame times of two runs with results next to them](data/readme/benchmark.webp) | ![Result graphic with bars, a chart and a table](data/readme/graphics.webp) |

The runs in these pictures are samples of `vkcube` with software rendering.

## Status

Version 1.0 is the first release. So far it has been tested on one computer: Arch Linux, KDE Plasma on Wayland and a Radeon RX 6600 XT, with a DirectX 12 game running through Proton.

It is made for Vulkan games and for Windows games started with Proton. OpenGL is not supported yet, and Steam from Flathub has not been tested.

**Do not use it in games with anti-cheat.** You could lose your account. VerseHUD blocks the games it recognises, but it cannot recognise all of them.

## Install

Download the `.flatpak` file from [Releases](https://github.com/DevLukaszNowak/VerseHUD/releases), then run:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user ./VerseHUD-1.0.0-x86_64.flatpak
```

## Build from source

The steps and a description of the engine are in [crates/README.md](crates/README.md).

## Licence

VerseHUD is free software under the [GNU GPL v3](LICENSE) with [additional terms](LICENSES/VerseHUD-additional-terms.md). You can use, change and share the code. If you share it or build something on it, keep the source open under the same licence, mark your changes, use a different name and logo, and keep this credit in your README and "About" window:

> Based on VerseHUD by DevŁukaszNowak, https://github.com/DevLukaszNowak/VerseHUD

Other components keep their own licences, listed in [THIRD_PARTY.md](THIRD_PARTY.md).

Game pictures on this page come from [SuperTuxKart](https://supertuxkart.net), STK dev team, [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).

## Support development

I build VerseHUD on my own, in my free time. If it makes gaming on Linux easier for you and you would like to help, you can send a voluntary contribution through PayPal. Thank you.

<a href="https://paypal.me/lukaszNowakPL"><img src="data/readme/support-paypal.svg" alt="Support development via PayPal" height="56"></a>

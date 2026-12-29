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

## New in 1.1.0

- NVIDIA cards (proprietary driver): load, video memory, temperature, power and its limit, clocks, fan speed and what holds the card back
- Intel cards (i915 and xe): load and video memory of the game (not of the whole card) and the clock; temperature, power and fan only if the driver reports them
- AMD cards: power limit, voltage, what holds the card back and video memory used by the game
- CPU core panel and busiest core, game RAM and disk use, RAM temperature, network, laptop battery, active add-ons and 32-bit or 64-bit game
- The new readings are saved in benchmark recordings

A reading your system does not provide shows a dash. CPU power is often one of them, because many distributions let only root read it. See [CHANGELOG.md](CHANGELOG.md) for the full list.

[GameOpti 2.7.0](https://github.com/DevLukaszNowak/Game-Optimization-Linux) records with the VerseHUD engine, and `.gobench` files open in both programs.

## Status

**AMD.** Version 1.1.0 has been run on a computer with a Radeon RX 6600 XT, Arch Linux and KDE Plasma on Wayland. The AMD readings added in this version have not been checked one by one on that card, only in automated tests.

**NVIDIA and Intel, simulated only.** Automated tests feed the program copies of system files and a stand-in for the NVIDIA library. Nobody has run it on a real NVIDIA or Intel card yet, so expect that some readings may be missing or wrong.

If you have one of these cards, or a different AMD one, please [open an issue](https://github.com/DevLukaszNowak/VerseHUD/issues) and include:

- the graphics card
- the driver and its version
- your distribution
- which readings show a dash

VerseHUD is made for Vulkan games and for Windows games started with Proton. OpenGL is not supported, there is no FPS limiter (Gamescope can do that), and Steam from Flathub has not been tested on a real installation.

**Do not use it in games with anti-cheat.** You could lose your account. VerseHUD blocks the games it recognises, but it cannot recognise all of them.

## Install

Download the `.flatpak` file from [Releases](https://github.com/DevLukaszNowak/VerseHUD/releases), then run:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user ./VerseHUD-1.1.0-x86_64.flatpak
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

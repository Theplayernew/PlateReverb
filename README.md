# Plate Reverb [![Build](https://github.com/Theplayernew/PlateReverb/actions/workflows/build.yml/badge.svg)](https://github.com/Theplayernew/PlateReverb/actions/workflows/build.yml)

A stereo plate reverb in Rust: VST3, or standalone.

## Install

From [Releases](https://github.com/Theplayernew/PlateReverb/releases/latest), take one:

- `PlateReverb-Setup-<system>.zip`: installs or updates the VST3 and/or standalone.
- `PlateReverb-VST3-<system>.zip`: manual install. Copy `Plate Reverb.vst3` to your VST3 folder:
  - Windows: `C:\Program Files\Common Files\VST3`
  - macOS: `~/Library/Audio/Plug-Ins/VST3`
  - Linux: `~/.vst3`
- `PlateReverb-Standalone-x86_64.AppImage` (Linux): `chmod +x`, then run. No FUSE needed. Gear Lever can update it from the release's `.zsync` file.

On macOS, run `xattr -cr` on it if it won't open.

The standalone starts on your default input, so wear headphones. The gear button picks the source and output, and has the tray and startup options. On Linux it can also process what one program, or everything on an output, is playing (needs `pactl`).

## Use

Drag the dots and knobs. Shift is fine adjust, double-click resets, scroll on an EQ dot changes Q.

## Build

    rustc scripts/sync.rs --out-dir target && ./target/sync
    cargo xtask dist

To update dependencies, run `cargo update` and then sync again. Sync must run before cargo on a fresh clone. Files land in `target/dist`. Windows needs LLVM; Linux needs the packages in [the workflow](.github/workflows/build.yml).

## License

[GPL-3.0-or-later](LICENSE). Copyright (c) 2026-Present Theplayernew and ShadowElixir.

# Plate Reverb

A stereo plate reverb VST3, written in Rust. It has a 5-band EQ for the reverb, a spectrum view, a de-esser, presets and a built-in updater.

## Install

Download the zip for your system from [Releases](https://github.com/Theplayernew/PlateReverb/releases/latest) and copy `Plate Reverb.vst3` to:

- Windows: `C:\Program Files\Common Files\VST3`
- macOS: `~/Library/Audio/Plug-Ins/VST3`
- Linux: `~/.vst3`

The macOS build is unsigned. If it won't load, run `xattr -cr` on it.

## Controls

- Window: drag the bottom-right corner (or the window edge) to resize. The interface scales with it.
- Decay graph: drag dot 1 for pre-delay, dot 2 for reverb time, dot 3 for damping. Double-click to reset.
- Density: how many echoes the plate produces. Low values give separate repeats, 100% is the classic sound.
- Knobs: drag or scroll. Hold Shift for fine steps, double-click to reset.
- EQ: drag a dot to move it, scroll over it to change Q, double-click to reset its gain.
- Presets: pick one from the list or step with `<` `>`. **Save** stores your own in `~/.config/PlateReverb/Presets` (Windows: `%APPDATA%`, macOS: `~/Library/Application Support`).
- The power button (top left) bypasses the plugin. Your DAW's own bypass works too.

## Build

You need the latest stable Rust (`rustup update stable`).

    cargo update
    ./scripts/sync-cargo.sh
    ./scripts/sync-egui.sh
    cargo xtask bundle plate_reverb --release

`cargo update` updates dependencies, `./scripts/sync-cargo.sh` stamps the version and edition, and `./scripts/sync-egui.sh` keeps `egui` aligned with `nice-plug-egui`. Run both after updating.

The plugin ends up in `target/bundled`. On Linux, you'll also need the packages listed in [the workflow](.github/workflows/build.yml).

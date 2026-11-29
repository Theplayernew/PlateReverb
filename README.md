# Plate Reverb (VST3, Rust)

Stereo plate reverb built on the Dattorro topology: pre-delay → bandwidth filter → 4 input diffusers → figure-eight
tank with modulated allpasses, damping and cross-feedback → 14 decorrelated output taps. The wet path has low/high cut,
a **5-band graphical reverb EQ** and width. All DSP runs in 64-bit float internally.

Written in Rust with [nih-plug](https://github.com/robbert-vdh/nih-plug) and an egui interface. The engine output is
sample-identical to the original C++ version when the EQ is flat.

Parameters: Pre-Delay, Reverb Time (0.1–20 s RT60), Mix, Diffusion, Motion, Width, Damping, Bandwidth, Low Cut,
High Cut, Reverb EQ on/off, and per band (×5) Frequency, Gain (±18 dB) and Q.

## Reverb EQ + spectrum

The graph shows the live spectrum of the reverb signal (filled, after the EQ) and of the input (outline) behind the EQ
response curve (dBFS, 4096-point FFT).

- Bands: low shelf, three peaking bands, high shelf.
- Drag a node to set frequency and gain, scroll over it to change Q, double-click to reset its gain.
- The row below the graph edits the selected band numerically and toggles the EQ.
- Knobs: drag, scroll, shift = fine, double-click = reset.

## Build
Requires a recent stable Rust toolchain (1.80+).

    cargo xtask bundle plate_reverb --release

Output: `target/bundled/Plate Reverb.vst3`
- Windows: copy to `C:\Program Files\Common Files\VST3`
- macOS: `cargo xtask bundle-universal plate_reverb --release`, copy to `~/Library/Audio/Plug-Ins/VST3`
  (unsigned; right-click-open or `xattr -cr`)
- Linux: copy to `~/.vst3` (needs ALSA, GL and X11/xcb dev packages, see the workflow)

No local toolchain? Push to GitHub: the included workflow builds Windows, macOS and Linux VST3s (Actions tab → artifacts).

`src/engine.rs`, `src/eq.rs` and `src/spectrum.rs` are framework-free; `cargo test --release` runs the stability /
RT60 check plus EQ and spectrum tests.

## Notes
- nih-plug processes 32-bit host buffers only (the old JUCE build also accepted 64-bit host buffers); the engine is
  still 64-bit internally. Layouts: stereo→stereo and mono→mono.
- Licensed under GPL-3.0 (see `LICENSE`); this also matches nih-plug's GPLv3 VST3 bindings.

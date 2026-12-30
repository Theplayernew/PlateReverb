//! Plate Reverb as an app of its own. With no arguments it picks the default input device;
//! any argument is passed straight to the wrapper (see `--help`).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "macos"))]
use cpal::traits::{DeviceTrait, HostTrait};
use nice_plug::prelude::{nice_export_standalone, nice_export_standalone_with_args};
use plate_reverb::PlateReverb;

/// Arguments that select `backend` with its default input, if it has one.
#[cfg(any(windows, target_os = "macos"))]
fn with_default_input(host: cpal::HostId, backend: &str) -> Option<Vec<String>> {
    let device = cpal::host_from_id(host).ok()?.default_input_device()?;
    let name = device.description().ok()?.name().to_string();
    let program = std::env::args().next().unwrap_or_default();
    let args = [&program, "--backend", backend, "--input-device", &name, "--input-latency", "0.03"];
    Some(args.iter().map(|a| a.to_string()).collect())
}

fn main() {
    plate_reverb::update::set_standalone();
    if std::env::args().len() > 1 {
        nice_export_standalone::<PlateReverb>();
        return;
    }

    #[cfg(all(windows, feature = "asio"))]
    if let Some(args) = with_default_input(cpal::HostId::Asio, "asio") {
        if nice_export_standalone_with_args::<PlateReverb, _>(args) {
            return;
        }
    }

    #[cfg(windows)]
    let native = with_default_input(cpal::HostId::Wasapi, "wasapi");
    #[cfg(target_os = "macos")]
    let native = with_default_input(cpal::HostId::CoreAudio, "core-audio");
    // Linux: the automatic choice is JACK (or PipeWire's JACK), then ALSA.
    #[cfg(not(any(windows, target_os = "macos")))]
    let native: Option<Vec<String>> = None;

    if let Some(args) = native {
        if nice_export_standalone_with_args::<PlateReverb, _>(args) {
            return;
        }
    }
    nice_export_standalone::<PlateReverb>();
}

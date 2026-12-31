//! Plate Reverb as an app of its own. With no arguments it picks the default input device;
//! any argument is passed straight to the wrapper (see `--help`).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod linux;
mod tray;

use cpal::traits::{DeviceTrait, HostTrait};
use nice_plug::prelude::{nice_export_standalone, nice_export_standalone_with_args};
use plate_reverb::standalone::{self, Devices, Hooks, Settings};
use plate_reverb::PlateReverb;

fn name_of(device: &cpal::Device) -> Option<String> {
    Some(device.description().ok()?.name().to_string())
}

/// Arguments that select `backend` and its devices, if there is an input.
fn device_args(id: cpal::HostId, backend: &str, settings: &Settings) -> Option<Vec<String>> {
    let host = cpal::host_from_id(id).ok()?;
    // Linux picks sources through pactl, so here it always opens the ALSA default
    let (input, output) = if cfg!(target_os = "linux") {
        let default = host
            .input_devices()
            .ok()?
            .find(|d| d.description().is_ok_and(|x| x.driver() == Some("default")))
            .and_then(|d| name_of(&d));
        (default.or_else(|| host.default_input_device().and_then(|d| name_of(&d)))?, None)
    } else {
        // a device that was unplugged falls back to the default
        let saved = settings.source.strip_prefix("mic:").filter(|name| {
            host.input_devices().is_ok_and(|mut all| all.any(|d| name_of(&d).as_deref() == Some(*name)))
        });
        let input = match saved {
            Some(name) => name.to_string(),
            None => name_of(&host.default_input_device()?)?,
        };
        let output = Some(settings.output.clone()).filter(|name| {
            host.output_devices().is_ok_and(|mut all| all.any(|d| name_of(&d).as_ref() == Some(name)))
        });
        (input, output)
    };
    let program = std::env::args().next().unwrap_or_default();
    let mut args: Vec<String> = [&program, "--backend", backend, "--input-device", &input, "--input-latency", "0.03"]
        .map(str::to_string)
        .into();
    if let Some(output) = output {
        args.extend(["--output-device".to_string(), output]);
    }
    Some(args)
}

#[cfg(not(target_os = "linux"))]
fn devices() -> Devices {
    #[cfg(windows)]
    let host = cpal::host_from_id(cpal::HostId::Wasapi);
    #[cfg(not(windows))]
    let host = cpal::host_from_id(cpal::HostId::CoreAudio);
    let mut devices = Devices {
        sources: vec![(String::new(), "Default microphone".to_string())],
        outputs: vec![(String::new(), "Default output".to_string())],
    };
    if let Ok(host) = host {
        if let Ok(all) = host.input_devices() {
            let names = all.filter_map(|d| name_of(&d));
            devices.sources.extend(names.map(|n| (format!("mic:{n}"), format!("Input: {n}"))));
        }
        if let Ok(all) = host.output_devices() {
            devices.outputs.extend(all.filter_map(|d| name_of(&d)).map(|n| (n.clone(), n)));
        }
    }
    devices
}

#[cfg(target_os = "linux")]
fn devices() -> Devices {
    linux::devices()
}

/// Undoes the audio routing.
fn stop() {
    #[cfg(target_os = "linux")]
    linux::stop();
}

/// Runs the app on the chosen devices; false if they could not be opened.
fn run_chosen(settings: &Settings) -> bool {
    let run = |args: Option<Vec<String>>| args.is_some_and(nice_export_standalone_with_args::<PlateReverb, _>);

    #[cfg(all(windows, feature = "asio"))]
    if settings.source.is_empty() && settings.output.is_empty() && run(device_args(cpal::HostId::Asio, "asio", settings)) {
        return true;
    }
    #[cfg(windows)]
    let ran = run(device_args(cpal::HostId::Wasapi, "wasapi", settings));
    #[cfg(target_os = "macos")]
    let ran = run(device_args(cpal::HostId::CoreAudio, "core-audio", settings));
    #[cfg(target_os = "linux")]
    let ran = run(device_args(cpal::HostId::Alsa, "alsa", settings));
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let ran = false;
    ran
}

fn main() {
    plate_reverb::update::set_standalone();
    if std::env::args().len() > 1 {
        nice_export_standalone::<PlateReverb>();
        return;
    }
    standalone::register(Hooks { devices, tray: tray::set, stop });
    let settings = Settings::load();
    #[cfg(target_os = "linux")]
    linux::start(&settings);

    if !run_chosen(&settings) {
        nice_export_standalone::<PlateReverb>();
    }
    stop();
}

//! Audio sources through `pactl` (PipeWire or PulseAudio). To process a program, its stream is
//! moved to a silent sink, whose monitor we capture and play back with the effect on it.
use plate_reverb::standalone::{Devices, Settings};
use serde_json::Value;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SINK: &str = "plate_reverb_capture";
static STOP: AtomicBool = AtomicBool::new(false);

fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").env("LC_NUMERIC", "C").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn list(kind: &str) -> Vec<Value> {
    pactl(&["-f", "json", "list", kind]).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn program_of(stream: &Value) -> &str {
    let p = &stream["properties"];
    p["application.name"].as_str().or_else(|| p["application.process.binary"].as_str()).unwrap_or_default()
}

fn is_ours(stream: &Value) -> bool {
    let p = &stream["properties"];
    // PipeWire's ALSA plugin gives no process id, only the executable's name
    let exe = std::env::current_exe().ok().and_then(|e| Some(e.file_name()?.to_string_lossy().into_owned()));
    text(p, "application.process.id") == std::process::id().to_string()
        || exe.is_some_and(|exe| text(p, "application.name") == format!("PipeWire ALSA [{exe}]"))
}

pub fn devices() -> Devices {
    let mut sources = vec![(String::new(), "Default microphone".to_string())];
    for s in list("sources") {
        let name = text(&s, "name");
        if !name.ends_with(".monitor") {
            sources.push((format!("mic:{name}"), format!("Input: {}", text(&s, "description"))));
        }
    }
    let mut outputs = vec![(String::new(), "Default output".to_string())];
    for s in list("sinks") {
        let (name, label) = (text(&s, "name"), text(&s, "description"));
        if name != SINK {
            sources.push((format!("sink:{name}"), format!("Everything playing on: {label}")));
            outputs.push((name.to_string(), label.to_string()));
        }
    }
    // only programs that are playing right now have a stream
    let mut programs: Vec<String> = list("sink-inputs")
        .iter()
        .filter(|s| !is_ours(s))
        .map(|s| program_of(s).to_string())
        .filter(|n| !n.is_empty())
        .collect();
    programs.sort();
    programs.dedup();
    sources.extend(programs.into_iter().map(|n| (format!("app:{n}"), format!("Program: {n}"))));
    Devices { sources, outputs }
}

fn remove_sink() {
    for line in pactl(&["list", "short", "modules"]).unwrap_or_default().lines() {
        if line.contains(&format!("sink_name={SINK}")) {
            if let Some(id) = line.split_whitespace().next() {
                pactl(&["unload-module", id]);
            }
        }
    }
}

/// Moves our own streams, and the captured programs', to where the settings want them.
fn apply(source: &str, output: &str, default_output: &str) {
    let sinks = list("sinks");
    let sink_index = |name: &str| sinks.iter().find(|s| text(s, "name") == name).map(|s| s["index"].clone());
    let (kind, name) = source.split_once(':').unwrap_or(("", ""));
    let capture = kind == "sink" || kind == "app";
    let playback = if output.is_empty() { default_output } else { output };

    let wanted_source = match kind {
        "mic" => Some(name.to_string()),
        "sink" | "app" => Some(format!("{SINK}.monitor")),
        _ => None,
    };
    if let Some(wanted) = wanted_source {
        let index = list("sources").iter().find(|s| text(s, "name") == wanted).map(|s| s["index"].clone());
        for stream in list("source-outputs").iter().filter(|s| is_ours(s)) {
            if index.as_ref().is_some_and(|i| *i != stream["source"]) {
                pactl(&["move-source-output", &stream["index"].to_string(), &wanted]);
            }
        }
    }

    let captured = sink_index(name);
    for stream in list("sink-inputs") {
        let index = stream["index"].to_string();
        if is_ours(&stream) {
            if (capture || !output.is_empty()) && sink_index(playback).is_some_and(|i| i != stream["sink"]) {
                pactl(&["move-sink-input", &index, playback]);
            }
        } else if (kind == "app" && program_of(&stream) == name)
            || (kind == "sink" && captured.as_ref() == Some(&stream["sink"]))
        {
            if sink_index(SINK).is_some_and(|i| i != stream["sink"]) {
                pactl(&["move-sink-input", &index, SINK]);
            }
        }
    }
}

/// Logging out or `kill` must not leave programs playing into the silent sink.
fn stop_on_signal() {
    use signal_hook::consts::{SIGHUP, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGHUP, SIGTERM]) else { return };
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            stop();
            std::process::exit(0);
        }
    });
}

pub fn start(settings: &Settings) {
    remove_sink(); // left over if the app was killed
    stop_on_signal();
    let (source, output) = (settings.source.clone(), settings.output.clone());
    let default_output = pactl(&["get-default-sink"]).unwrap_or_default();
    if source.starts_with("sink:") || source.starts_with("app:") {
        let name = format!("sink_name={SINK}");
        let description = "sink_properties=device.description=PlateReverbCapture";
        if pactl(&["load-module", "module-null-sink", &name, description]).is_none() {
            eprintln!("Plate Reverb: could not create the capture sink");
            return;
        }
    }
    if source.is_empty() && output.is_empty() {
        return;
    }
    // programs open new streams all the time, so keep looking
    std::thread::spawn(move || {
        while !STOP.load(Ordering::Relaxed) {
            apply(&source, &output, &default_output);
            std::thread::sleep(Duration::from_millis(700));
        }
    });
}

/// Unloading the sink sends the captured programs back to the default output.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    remove_sink();
}

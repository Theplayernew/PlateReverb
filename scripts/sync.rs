//! Run from the repository root, before any cargo command:
//!
//!     rustc scripts/sync.rs --out-dir target && ./target/sync
//!
//! 1. Stamps `version` (YYYY.M.D+HHMM) and `edition` (newest rustc supports) into every manifest.
//! 2. Locks `egui` and `cpal` to the versions nice-plug uses (only Cargo.lock changes).
//!
//! It is compiled on its own because cargo cannot read the manifests before they are stamped.
//! PLATE_VERSION and CARGO_EDITION override the detected values; TZ applies on Linux and macOS.
use std::fs;
use std::process::{Command, Stdio};

const MANIFESTS: [&str; 5] = [
    "Cargo.toml",
    "xtask/Cargo.toml",
    "standalone/Cargo.toml",
    "setup/Cargo.toml",
    "appimage/Cargo.toml",
];

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("{}: {}", program, e))?;
    if !out.status.success() {
        return Err(format!("{} {} failed", program, args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn now() -> Result<String, String> {
    if cfg!(windows) {
        output("powershell", &["-NoProfile", "-Command", "Get-Date -Format 'yyyy.M.d+HHmm'"])
    } else {
        output("date", &["+%Y.%-m.%-d+%H%M"])
    }
}

/// Newest edition the installed rustc accepts, starting from the current year.
fn edition(year: u32) -> Result<String, String> {
    fs::create_dir_all("target/probe").map_err(|e| e.to_string())?;
    fs::write("target/probe/lib.rs", "").map_err(|e| e.to_string())?;
    let found = (2015..=year).rev().find(|y| {
        Command::new("rustc")
            .args(&["--edition", &y.to_string(), "--crate-type", "lib", "--out-dir", "target/probe"])
            .arg("target/probe/lib.rs")
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    });
    let _ = fs::remove_dir_all("target/probe");
    found.map(|y| y.to_string()).ok_or_else(|| "rustc not found".to_string())
}

/// Replaces `version` and `edition` in the [package] section only.
fn stamp(path: &str, version: &str, edition: &str) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {}", path, e))?;
    let mut package = false;
    let mut out = String::new();
    for line in text.lines() {
        if line.starts_with('[') {
            package = line.trim() == "[package]";
        }
        if package && line.starts_with("version = ") {
            out.push_str(&format!("version = \"{}\"", version));
        } else if package && line.starts_with("edition = ") {
            out.push_str(&format!("edition = \"{}\"", edition));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| format!("{}: {}", path, e))
}

/// Locks `ours`'s copy of `dependency` to the version that `theirs` (a dependency of `ours`) uses.
fn lock(ours: &str, theirs: &str, dependency: &str) -> Result<(), String> {
    let tree = output(
        "cargo",
        &["tree", "-p", ours, "-e", "normal", "--depth", "2", "--prefix", "depth"],
    )?;
    let (mut have, mut want, mut parent) = (None, None, String::new());
    for line in tree.lines() {
        let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
        let mut words = line[digits..].split_whitespace();
        let name = words.next().unwrap_or("");
        let version = words.next().map(|v| v.trim_start_matches('v').to_string());
        match &line[..digits] {
            "1" => {
                parent = name.to_string();
                if name == dependency {
                    have = version;
                }
            }
            "2" if parent == theirs && name == dependency => want = version,
            _ => {}
        }
    }
    match (have, want) {
        (Some(have), Some(want)) if have == want => Ok(()),
        (Some(have), Some(want)) => {
            let spec = format!("{}@{}", dependency, have);
            output("cargo", &["update", "-p", &spec, "--precise", &want]).map(|_| ())
        }
        _ => Err(format!("{} version not found", dependency)),
    }
}

fn run() -> Result<(), String> {
    let version = match var("PLATE_VERSION") {
        Some(v) => v,
        None => now()?,
    };
    let edition = match var("CARGO_EDITION") {
        Some(e) => e,
        None => {
            let year = version.split('.').next().and_then(|y| y.parse().ok()).ok_or("bad version")?;
            edition(year)?
        }
    };
    for path in MANIFESTS.iter() {
        stamp(path, &version, &edition)?;
    }
    lock("plate_reverb", "nice-plug-egui", "egui")?;
    lock("plate-reverb-standalone", "nice-plug", "cpal")
}

fn main() {
    if let Err(e) = run() {
        eprintln!("sync: {}", e);
        std::process::exit(1);
    }
}

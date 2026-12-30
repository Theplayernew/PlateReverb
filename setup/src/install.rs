//! Copies the embedded files into place. Running it again updates them; presets are never touched.
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.zip"));
const BUNDLE: &str = "Plate Reverb.vst3";
const EXE: &str = if cfg!(windows) { "plate-reverb.exe" } else { "plate-reverb" };

fn env(key: &str) -> PathBuf {
    std::env::var_os(key).map(PathBuf::from).unwrap_or_default()
}

/// The same folder the plugin uses.
fn config_dir() -> PathBuf {
    if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| env("HOME").join(".config"), PathBuf::from)
    }
    .join("PlateReverb")
}

fn record() -> serde_json::Value {
    std::fs::read_to_string(config_dir().join("install.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Folder that receives the .vst3 bundle: the previous one if there is one.
pub fn vst3_dir() -> PathBuf {
    if let Some(parent) = record()["vst3"].as_str().and_then(|p| Path::new(p).parent()) {
        return parent.to_path_buf();
    }
    if cfg!(windows) {
        // older manual installs; updating them needs "Run as administrator"
        let shared = env("CommonProgramFiles").join("VST3");
        if shared.join(BUNDLE).exists() {
            return shared;
        }
        env("LOCALAPPDATA").join("Programs").join("Common").join("VST3")
    } else if cfg!(target_os = "macos") {
        env("HOME").join("Library/Audio/Plug-Ins/VST3")
    } else {
        env("HOME").join(".vst3")
    }
}

/// Folder that receives the standalone app.
pub fn app_dir() -> PathBuf {
    if let Some(app) = record()["standalone"].as_str().map(Path::new) {
        // on macOS the folder of the .app, elsewhere the folder of the executable
        let up = if cfg!(target_os = "macos") { 4 } else { 1 };
        if let Some(dir) = app.ancestors().nth(up) {
            return dir.to_path_buf();
        }
    }
    if cfg!(windows) {
        env("LOCALAPPDATA").join("Programs").join("PlateReverb")
    } else if cfg!(target_os = "macos") {
        env("HOME").join("Applications")
    } else {
        env("HOME").join(".local/bin")
    }
}

/// Writes next to the target and swaps, so files in use can be replaced.
fn write(target: &Path, data: &[u8], executable: bool) -> std::io::Result<()> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let with = |ext: &str| {
        let mut name = target.as_os_str().to_owned();
        name.push(ext);
        PathBuf::from(name)
    };
    let (new, old) = (with(".new"), with(".old"));
    std::fs::write(&new, data)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    let _ = std::fs::remove_file(&old);
    if target.exists() {
        std::fs::rename(target, &old)?;
    }
    std::fs::rename(&new, target)?;
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Start menu entry, desktop file or app bundle metadata.
fn register(app: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let menu = env("APPDATA").join(r"Microsoft\Windows\Start Menu\Programs");
        mslnk::ShellLink::new(app)
            .and_then(|link| link.create_lnk(menu.join("Plate Reverb.lnk")))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Plate Reverb</string>
<key>CFBundleIdentifier</key><string>audio.plate.plate-reverb</string>
<key>CFBundleExecutable</key><string>plate-reverb</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSMicrophoneUsageDescription</key><string>Plate Reverb processes your audio input.</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
"#;
        let contents = app.ancestors().nth(2).ok_or("bad app path")?;
        write(&contents.join("Info.plist"), plist.as_bytes(), false).map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Plate Reverb\nExec=\"{}\"\nCategories=AudioVideo;Audio;\n",
            app.display()
        );
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| env("HOME").join(".local/share"), PathBuf::from);
        write(&data.join("applications/plate-reverb.desktop"), entry.as_bytes(), false)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Installs the chosen parts. `None` leaves that part as it is.
pub fn install(vst3: Option<&Path>, standalone: Option<&Path>) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(PAYLOAD))
        .map_err(|_| "This setup was built without its files. Build it with `cargo xtask dist`.")?;
    let app = standalone.map(|dir| {
        if cfg!(target_os = "macos") {
            dir.join("Plate Reverb.app/Contents/MacOS").join(EXE)
        } else {
            dir.join(EXE)
        }
    });

    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        if file.is_dir() {
            continue;
        }
        // rejects paths that would leave the destination
        let path = file.enclosed_name().ok_or("bad file name in setup")?;
        let (target, executable) = if let (Some(dir), Ok(rest)) = (vst3, path.strip_prefix("vst3")) {
            (dir.join(rest), true)
        } else if let (Some(app), true) = (&app, path.starts_with("standalone")) {
            (app.clone(), true)
        } else {
            continue;
        };
        let mut data = Vec::new();
        file.read_to_end(&mut data).map_err(|e| e.to_string())?;
        write(&target, &data, executable).map_err(|e| format!("Cannot write {}: {e}", target.display()))?;
    }
    if let Some(app) = &app {
        register(app)?;
    }

    // remembered for the next run and for the built-in updater
    let mut record = record();
    if let Some(dir) = vst3 {
        record["vst3"] = dir.join(BUNDLE).to_string_lossy().into_owned().into();
    }
    if let Some(app) = &app {
        record["standalone"] = app.to_string_lossy().into_owned().into();
    }
    write(&config_dir().join("install.json"), record.to_string().as_bytes(), false)
        .map_err(|e| format!("Installed, but could not save the install record: {e}"))
}

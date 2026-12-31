//! Settings of the standalone app. The platform's audio and tray code lives in the app itself and
//! reaches the editor through `Hooks`; inside a DAW there are none, so there is no settings button.
use crate::preset::{config_dir, Values};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// (stored id, label) pairs. An empty id means the system default.
#[derive(Default)]
pub struct Devices {
    pub sources: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
}

pub struct Hooks {
    pub devices: fn() -> Devices,
    /// Shows or removes the tray icon. Called on the GUI thread.
    pub tray: fn(bool),
    /// Undoes any audio routing before the app goes away.
    pub stop: fn(),
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();
static POWER: OnceLock<Arc<AtomicBool>> = OnceLock::new();

pub fn register(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

pub fn hooks() -> Option<&'static Hooks> {
    HOOKS.get()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum OnOpen {
    #[default]
    Last,
    On,
    Off,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub source: String,
    pub output: String,
    pub tray: bool,
    pub autostart: bool,
    pub on_open: OnOpen,
    pub last_power: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: String::new(),
            output: String::new(),
            tray: false,
            autostart: false,
            on_open: OnOpen::Last,
            last_power: true,
        }
    }
}

fn file(name: &str) -> Option<PathBuf> {
    config_dir().map(|d| d.join(name))
}

fn write(name: &str, value: &Value) {
    if let Some(path) = file(name) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, value.to_string());
    }
}

fn read(name: &str) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(file(name)?).ok()?).ok()
}

impl Settings {
    pub fn load() -> Self {
        let v = read("standalone.json").unwrap_or_default();
        let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
        Self {
            source: text("source"),
            output: text("output"),
            tray: v["tray"].as_bool().unwrap_or(false),
            autostart: v["autostart"].as_bool().unwrap_or(false),
            on_open: match v["on_open"].as_str() {
                Some("on") => OnOpen::On,
                Some("off") => OnOpen::Off,
                _ => OnOpen::Last,
            },
            last_power: v["last_power"].as_bool().unwrap_or(true),
        }
    }

    pub fn save(&self) {
        let on_open = match self.on_open {
            OnOpen::Last => "last",
            OnOpen::On => "on",
            OnOpen::Off => "off",
        };
        write(
            "standalone.json",
            &json!({
                "source": self.source,
                "output": self.output,
                "tray": self.tray,
                "autostart": self.autostart,
                "on_open": on_open,
                "last_power": self.last_power,
            }),
        );
    }

    pub fn initial_power(&self) -> bool {
        match self.on_open {
            OnOpen::Last => self.last_power,
            OnOpen::On => true,
            OnOpen::Off => false,
        }
    }
}

/// Lets the tray reach the power switch.
pub fn set_power_switch(power: Arc<AtomicBool>) {
    let _ = POWER.set(power);
}

pub fn toggle_power() {
    if let Some(power) = POWER.get() {
        let on = !power.fetch_xor(true, Ordering::Relaxed);
        remember_power(on);
    }
}

pub fn remember_power(on: bool) {
    let mut s = Settings::load();
    if s.last_power != on {
        s.last_power = on;
        s.save();
    }
}

/// The knob positions, carried over a restart.
pub struct Session {
    pub values: Values,
    pub preset: String,
    pub reverb_on: bool,
    pub power_on: bool,
}

/// Restarts the app so that new audio devices take effect.
pub fn restart(session: Session) -> Result<(), String> {
    write(
        "session.json",
        &json!({
            "values": session.values,
            "preset": session.preset,
            "reverb_on": session.reverb_on,
            "power_on": session.power_on,
        }),
    );
    let program = program().ok_or("cannot locate the app")?;
    if let Some(hooks) = hooks() {
        (hooks.stop)();
    }
    std::process::Command::new(program).spawn().map_err(|e| e.to_string())?;
    std::process::exit(0);
}

/// The session saved by `restart`, once.
pub fn take_session() -> Option<Session> {
    let v = read("session.json")?;
    let _ = std::fs::remove_file(file("session.json")?);
    Some(Session {
        values: serde_json::from_value(v["values"].clone()).ok()?,
        preset: v["preset"].as_str().unwrap_or("Init").to_string(),
        reverb_on: v["reverb_on"].as_bool().unwrap_or(true),
        power_on: v["power_on"].as_bool().unwrap_or(true),
    })
}

fn program() -> Option<PathBuf> {
    // inside an AppImage the executable is a temporary copy
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

/// Adds the app to, or removes it from, the programs started at login.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let program = program().ok_or("cannot locate the app")?;
    let program = program.to_string_lossy();
    let err = |e: std::io::Error| e.to_string();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut reg = std::process::Command::new("reg");
        reg.creation_flags(NO_WINDOW);
        if on {
            let quoted = format!("\"{program}\"");
            reg.args(["add", KEY, "/v", "PlateReverb", "/t", "REG_SZ", "/d", &quoted, "/f"]);
        } else {
            reg.args(["delete", KEY, "/v", "PlateReverb", "/f"]);
        }
        let status = reg.status().map_err(err)?;
        if on && !status.success() {
            return Err("could not write the startup entry".into());
        }
    }
    #[cfg(not(windows))]
    {
        let (path, text) = if cfg!(target_os = "macos") {
            let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("no home folder")?;
            let xml = program.replace('&', "&amp;").replace('<', "&lt;");
            (
                home.join("Library/LaunchAgents/audio.plate.plate-reverb.plist"),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>audio.plate.plate-reverb</string>\n<key>ProgramArguments</key><array><string>{xml}</string></array>\n<key>RunAtLoad</key><true/>\n</dict></plist>\n"
                ),
            )
        } else {
            let config = config_dir().and_then(|d| d.parent().map(PathBuf::from)).ok_or("no config folder")?;
            (
                config.join("autostart/plate-reverb.desktop"),
                format!("[Desktop Entry]\nType=Application\nName=Plate Reverb\nExec=\"{program}\"\n"),
            )
        };
        if on {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
            std::fs::write(path, text).map_err(err)?;
        } else if path.exists() {
            std::fs::remove_file(path).map_err(err)?;
        }
    }
    Ok(())
}

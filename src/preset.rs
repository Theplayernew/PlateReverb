//! Factory and user presets. A preset is a JSON object of parameter id -> plain value;
//! anything it leaves out is reset to its default. Bypass is never part of a preset.
use crate::PlateParams;
use nice_plug::prelude::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

pub type Values = BTreeMap<String, f32>;

const EQ_ON: &str = "eq_on";

/// Name, then the values that differ from the defaults.
const FACTORY: &[(&str, &[(&str, f32)])] = &[
    ("Init", &[]),
    ("Vocal Plate", &[("predelay", 35.0), ("time", 1.8), ("damping", 6500.0), ("lowcut", 180.0), ("deess", 0.85), ("mix", 0.25)]),
    ("Drum Plate", &[("predelay", 8.0), ("time", 1.2), ("damping", 7000.0), ("lowcut", 140.0), ("mod", 0.2), ("mix", 0.22)]),
    ("Small Bright", &[("predelay", 0.0), ("time", 0.8), ("damping", 12000.0), ("bandwidth", 16000.0), ("highcut", 15000.0)]),
    ("Long Wash", &[("predelay", 40.0), ("time", 7.0), ("damping", 4000.0), ("mod", 0.6), ("mix", 0.4)]),
    ("Dark Plate", &[("time", 3.0), ("damping", 2200.0), ("bandwidth", 5000.0), ("highcut", 5000.0)]),
];

fn floats(params: &PlateParams) -> Vec<(String, &FloatParam)> {
    let mut list: Vec<(String, &FloatParam)> = [
        ("predelay", &params.predelay),
        ("time", &params.time),
        ("damping", &params.damping),
        ("bandwidth", &params.bandwidth),
        ("diffusion", &params.diffusion),
        ("density", &params.density),
        ("deess", &params.deess),
        ("mod", &params.modulation),
        ("lowcut", &params.lowcut),
        ("highcut", &params.highcut),
        ("width", &params.width),
        ("mix", &params.mix),
    ]
    .into_iter()
    .map(|(id, p)| (id.to_string(), p))
    .collect();
    for (i, band) in params.eq_bands.iter().enumerate() {
        let n = i + 1;
        list.push((format!("eq{n}_freq"), &band.freq));
        list.push((format!("eq{n}_gain"), &band.gain));
        list.push((format!("eq{n}_q"), &band.q));
    }
    list
}

pub fn capture(params: &PlateParams) -> Values {
    let mut values: Values = floats(params).into_iter().map(|(id, p)| (id, p.value())).collect();
    values.insert(EQ_ON.to_string(), if params.eq_on.load(Ordering::Relaxed) { 1.0 } else { 0.0 });
    values
}

pub fn apply(values: &Values, params: &PlateParams, setter: &ParamSetter) {
    for (id, p) in floats(params) {
        let v = values.get(&id).map_or(p.default_normalized_value(), |v| p.preview_normalized(*v));
        setter.begin_set_parameter(p);
        setter.set_parameter_normalized(p, v);
        setter.end_set_parameter(p);
        // Hosts only echo edits back while they process audio, and Cubase stops processing idle
        // plugins, so also store the value here.
        // SAFETY: the pointer is valid while `params` lives and the value is stored atomically.
        unsafe { p.as_ptr()._internal_set_normalized_value(v) };
    }
    params.eq_on.store(values.get(EQ_ON).map_or(true, |v| *v >= 0.5), Ordering::Relaxed);
}

fn dir() -> Option<PathBuf> {
    config_dir().map(|d| d.join("Presets"))
}

/// Where presets, the theme choice and the setup's install record live.
pub(crate) fn config_dir() -> Option<PathBuf> {
    let env = |key| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "windows") {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    base.map(|b| b.join("PlateReverb"))
}

fn is_factory(name: &str) -> bool {
    FACTORY.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

/// Turns typed text into a safe file name that does not collide with a factory preset.
pub fn clean_name(name: &str) -> String {
    let safe: String = name.chars().filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c)).take(60).collect();
    let safe = safe.trim().trim_start_matches('.').trim_end_matches('.').trim();
    if is_factory(safe) {
        format!("{safe} (user)")
    } else {
        safe.to_string()
    }
}

/// Factory presets first, then user presets in alphabetical order.
pub fn names() -> Vec<String> {
    let mut user: Vec<String> = dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
        .filter(|n| !is_factory(n))
        .collect();
    user.sort_by_key(|n| n.to_lowercase());
    FACTORY.iter().map(|(n, _)| n.to_string()).chain(user).collect()
}

pub fn exists(name: &str) -> bool {
    dir().is_some_and(|d| d.join(format!("{name}.json")).exists())
}

pub fn load(name: &str) -> Result<Values, String> {
    if let Some((_, values)) = FACTORY.iter().find(|(n, _)| *n == name) {
        return Ok(values.iter().map(|(id, v)| (id.to_string(), *v)).collect());
    }
    let path = dir().ok_or("no preset folder")?.join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

pub fn save(name: &str, values: &Values) -> Result<(), String> {
    let dir = dir().ok_or("no preset folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(values).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{name}.json")), text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_values_are_valid() {
        let params = PlateParams::default();
        let floats = floats(&params);
        for (name, values) in FACTORY {
            for (id, v) in *values {
                let (_, p) = floats.iter().find(|(i, _)| i == id).unwrap_or_else(|| panic!("{name}: {id}"));
                let back = p.preview_plain(p.preview_normalized(*v));
                assert!((back - v).abs() <= v.abs() * 0.001 + 0.001, "{name}: {id} = {v}");
            }
        }
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(clean_name(" ../my/preset. "), "mypreset");
        assert_eq!(clean_name("init"), "init (user)");
        assert_eq!(clean_name("..."), "");
    }
}

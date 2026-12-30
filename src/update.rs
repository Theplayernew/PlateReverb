//! Self-updater. Network access happens only on a button press, on a background thread.
//! Release tags are UTC timestamps (`YYYY-MM-DD_HHMM`), so newer tags sort higher.
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;
use ureq::ResponseExt;

const REPO: &str = "Theplayernew/PlateReverb";
/// Tag this binary was built for; set by the release workflow.
pub const CURRENT: Option<&str> = option_env!("PLATE_TAG");

#[derive(Clone)]
pub struct Release {
    pub tag: String,
}

#[derive(Clone, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Installing,
    Installed,
    Failed(String),
}

#[derive(Clone, Default)]
pub struct Updater(Arc<Mutex<Status>>);

impl Updater {
    pub fn shared() -> Updater {
        static SHARED: OnceLock<Updater> = OnceLock::new();
        SHARED.get_or_init(Updater::default).clone()
    }

    pub fn check_on_startup(&self) {
        static STARTED: Once = Once::new();
        STARTED.call_once(|| {
            self.check();
        });
    }

    pub fn status(&self) -> Status {
        self.0.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn set(&self, s: Status) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = s;
        }
    }

    fn run(&self, busy: Status, job: impl FnOnce() -> Result<Status, String> + Send + 'static) {
        self.set(busy);
        let me = self.clone();
        std::thread::spawn(move || me.set(job().unwrap_or_else(Status::Failed)));
    }

    pub fn check(&self) {
        self.run(Status::Checking, check);
    }

    pub fn install(&self, release: Release) {
        self.run(Status::Installing, move || install(&release));
    }

    pub fn open_downloads(&self) {
        let _ = open::that_detached(format!("https://github.com/{REPO}/releases/latest"));
        self.set(Status::Idle);
    }
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    ureq::get(url)
        .header("User-Agent", "PlateReverb-updater")
        .config()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .call()
        .map_err(|e| e.to_string())
}

static STANDALONE: AtomicBool = AtomicBool::new(false);

/// Called by the standalone app, whose own file is the executable and not a library.
pub fn set_standalone() {
    STANDALONE.store(true, Ordering::Relaxed);
}

fn asset_name(vst3: bool) -> String {
    let os = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let kind = if vst3 { "VST3" } else { "Standalone" };
    format!("PlateReverb-{kind}-{os}.zip")
}

/// The tag from a `.../releases/tag/<tag>` address.
fn tag_of(path: &str) -> Option<&str> {
    path.split_once("/releases/tag/").map(|(_, tag)| tag).filter(|tag| !tag.is_empty())
}

/// No GitHub API (and so no API rate limit): the "latest release" web page redirects to the
/// release's tag, and asset addresses follow from the tag.
fn check() -> Result<Status, String> {
    let page = get(&format!("https://github.com/{REPO}/releases/latest"))?;
    let tag = tag_of(page.get_uri().path()).ok_or("no release found")?.to_string();
    if CURRENT.is_some_and(|c| tag.as_str() <= c) {
        return Ok(Status::UpToDate);
    }
    Ok(Status::Available(Release { tag }))
}

/// Every installed binary: the running one, plus whatever the setup recorded.
fn targets() -> Result<Vec<PathBuf>, String> {
    let current = if STANDALONE.load(Ordering::Relaxed) {
        // inside an AppImage the executable is a temporary copy: update the AppImage itself
        std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
    } else {
        process_path::get_dylib_path()
    };
    let mut found = vec![current.ok_or("cannot locate the plugin file")?];

    let record: serde_json::Value = crate::preset::config_dir()
        .and_then(|d| std::fs::read_to_string(d.join("install.json")).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if let Some(app) = record["standalone"].as_str() {
        found.push(app.into());
    }
    if let Some(bundle) = record["vst3"].as_str() {
        let arches = std::fs::read_dir(PathBuf::from(bundle).join("Contents")).into_iter().flatten();
        for arch in arches.filter_map(Result::ok) {
            let files = std::fs::read_dir(arch.path()).into_iter().flatten().filter_map(Result::ok);
            found.extend(files.map(|f| f.path()).filter(|f| {
                f.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| matches!(n, "Plate Reverb" | "Plate Reverb.so" | "Plate Reverb.vst3"))
            }));
        }
    }

    let mut unique: Vec<PathBuf> = Vec::new();
    for path in found.into_iter().filter_map(|p| p.canonicalize().ok()).filter(|p| p.is_file()) {
        if !unique.contains(&path) {
            unique.push(path);
        }
    }
    Ok(unique)
}

fn download(release: &Release, asset: &str) -> Result<Vec<u8>, String> {
    let url = format!("https://github.com/{REPO}/releases/download/{}/{asset}", release.tag);
    let mut data = Vec::new();
    get(&url)?.into_body().into_reader().read_to_end(&mut data).map_err(|e| e.to_string())?;
    Ok(data)
}

/// The new contents of `target`, taken from the release zip that holds its kind.
fn fetch(release: &Release, target: &Path, cache: &mut HashMap<bool, Vec<u8>>) -> Result<Vec<u8>, String> {
    if target.extension().is_some_and(|x| x.eq_ignore_ascii_case("appimage")) {
        let arch = std::env::consts::ARCH;
        return download(release, &format!("PlateReverb-Standalone-{arch}.AppImage"));
    }
    let name = target.file_name().and_then(|n| n.to_str()).ok_or("bad install path")?;
    let parent = target.parent().ok_or("bad install path")?;
    let in_bundle = parent.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "Contents")
        && parent.parent().and_then(|p| p.parent()).and_then(|p| p.extension()).is_some_and(|x| x == "vst3");
    let suffix = match parent.file_name().and_then(|n| n.to_str()) {
        Some(folder) if in_bundle => format!("Contents/{folder}/{name}"),
        _ => name.to_string(),
    };

    if !cache.contains_key(&in_bundle) {
        cache.insert(in_bundle, download(release, &asset_name(in_bundle))?);
    }
    let zipped = cache.get(&in_bundle).ok_or("download failed")?;
    let mut archive = zip::ZipArchive::new(Cursor::new(zipped)).map_err(|e| e.to_string())?;
    let entry = archive
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.ends_with(&suffix))
        .ok_or("release does not contain this file")?
        .to_string();
    let mut binary = Vec::new();
    archive.by_name(&entry).map_err(|e| e.to_string())?.read_to_end(&mut binary).map_err(|e| e.to_string())?;
    Ok(binary)
}

/// The old file is renamed first, which works even while it is loaded or running.
fn replace(target: &Path, binary: &[u8]) -> std::io::Result<()> {
    let with = |ext: &str| {
        let mut name = target.as_os_str().to_owned();
        name.push(ext);
        PathBuf::from(name)
    };
    let (new, old) = (with(".new"), with(".old"));
    std::fs::write(&new, binary)?;
    std::fs::set_permissions(&new, std::fs::metadata(target)?.permissions())?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(target, &old)?;
    std::fs::rename(&new, target).inspect_err(|_| {
        let _ = std::fs::rename(&old, target);
    })
}

/// Downloads everything before touching any file.
fn install(release: &Release) -> Result<Status, String> {
    let mut cache = HashMap::new();
    let mut updates = Vec::new();
    for target in targets()? {
        let binary = fetch(release, &target, &mut cache)?;
        updates.push((target, binary));
    }
    for (target, binary) in updates {
        replace(&target, &binary).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    }
    Ok(Status::Installed)
}

#[cfg(test)]
mod tests {
    use super::tag_of;

    #[test]
    fn reads_tag_from_redirect() {
        assert_eq!(tag_of("/a/b/releases/tag/2026-12-26_1200"), Some("2026-12-26_1200"));
        assert_eq!(tag_of("/a/b/releases"), None);
    }
}

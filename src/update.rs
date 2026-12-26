//! Self-updater. Network access happens only on a button press, on a background thread.
//! Release tags are UTC timestamps (`YYYY-MM-DD_HHMM`), so newer tags sort higher.
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;
use ureq::ResponseExt;

const REPO: &str = "Theplayernew/PlateReverb";
/// Tag this binary was built for; set by the release workflow.
pub const CURRENT: Option<&str> = option_env!("PLATE_TAG");

#[derive(Clone)]
pub struct Release {
    pub tag: String,
    url: String,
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

/// CPU level builds (`PLATE_LEVEL`, set by the release workflow) update to their own zip.
fn asset_name() -> String {
    let os = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let level = option_env!("PLATE_LEVEL").map(|l| format!("-{l}")).unwrap_or_default();
    format!("PlateReverb-VST3-{os}{level}.zip")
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
    let url = format!("https://github.com/{REPO}/releases/download/{tag}/{}", asset_name());
    Ok(Status::Available(Release { tag, url }))
}

/// Replace the loaded plugin binary with the one from the release zip. The old file is renamed
/// first, which works even while the DAW has it loaded.
fn install(release: &Release) -> Result<Status, String> {
    let target = process_path::get_dylib_path().ok_or("cannot locate the plugin file")?;
    let name = target.file_name().and_then(|n| n.to_str()).ok_or("bad plugin path")?;
    let dir = target.parent().ok_or("bad plugin path")?;
    let folder = dir.file_name().and_then(|n| n.to_str()).ok_or("bad plugin path")?;
    let suffix = format!("Contents/{folder}/{name}");

    let mut zipped = Vec::new();
    get(&release.url)?.into_body().into_reader().read_to_end(&mut zipped).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(Cursor::new(zipped)).map_err(|e| e.to_string())?;
    let entry = archive
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.ends_with(&suffix))
        .ok_or("release does not contain this plugin")?
        .to_string();
    let mut binary = Vec::new();
    archive.by_name(&entry).map_err(|e| e.to_string())?.read_to_end(&mut binary).map_err(|e| e.to_string())?;

    let new = dir.join(format!("{name}.new"));
    let old = dir.join(format!("{name}.old"));
    let io = |e: std::io::Error| format!("cannot write to the plugin folder: {e}");
    std::fs::write(&new, &binary).map_err(io)?;
    let perms = std::fs::metadata(&target).map_err(io)?.permissions();
    std::fs::set_permissions(&new, perms).map_err(io)?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&target, &old).map_err(io)?;
    if let Err(e) = std::fs::rename(&new, &target) {
        let _ = std::fs::rename(&old, &target);
        return Err(io(e));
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

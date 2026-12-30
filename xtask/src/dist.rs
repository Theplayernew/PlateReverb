//! Builds the release files into target/dist: VST3, standalone and setup zips, plus AppImages on Linux.
use crate::{appimage, zsync};
use anyhow::{Context, Result, ensure};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use zip::write::SimpleFileOptions;

const MAC_TARGETS: [&str; 2] = ["x86_64-apple-darwin", "aarch64-apple-darwin"];
const EXE_SUFFIX: &str = std::env::consts::EXE_SUFFIX;

fn run(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    ensure!(status.success(), "{command:?} failed");
    Ok(())
}

/// `cargo build --release`, as a universal binary on macOS. Returns the binary.
fn build(root: &Path, args: &[&str], target_dir: &Path, name: &str, payload: Option<&Path>) -> Result<PathBuf> {
    let cargo = |target: Option<&str>| {
        let mut c = Command::new("cargo");
        c.current_dir(root).args(["build", "--release"]).args(args).arg("--target-dir").arg(target_dir);
        if let Some(t) = target {
            c.args(["--target", t]);
        }
        if let Some(p) = payload {
            c.env("PLATE_PAYLOAD", p);
        }
        run(&mut c)
    };
    let file = format!("{name}{EXE_SUFFIX}");
    if !cfg!(target_os = "macos") {
        cargo(None)?;
        return Ok(target_dir.join("release").join(file));
    }
    for t in MAC_TARGETS {
        cargo(Some(t))?;
    }
    let out = target_dir.join(format!("{name}-universal"));
    run(Command::new("lipo")
        .arg("-create")
        .args(MAC_TARGETS.map(|t| target_dir.join(t).join("release").join(&file)))
        .arg("-output")
        .arg(&out))?;
    Ok(out)
}

/// (path inside the zip, file on disk) for everything under `dir`.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry?;
        let name = format!("{prefix}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), &name, out)?;
        } else {
            out.push((name, entry.path()));
        }
    }
    Ok(())
}

fn pack(path: &Path, files: &[(String, PathBuf)]) -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let options = SimpleFileOptions::default().unix_permissions(0o755);
    for (name, source) in files {
        zip.start_file(name.as_str(), options)?;
        zip.write_all(&std::fs::read(source)?)?;
    }
    zip.finish()?;
    Ok(())
}

pub fn dist(root: &Path) -> Result<()> {
    let root = std::path::absolute(root)?;
    let target = root.join("target");
    let out = target.join("dist");
    std::fs::create_dir_all(&out)?;
    let os = if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };

    let bundle = if cfg!(target_os = "macos") { "bundle-universal" } else { "bundle" };
    run(Command::new(std::env::current_exe()?).current_dir(&root).args([bundle, "plate_reverb", "--release"]))?;
    let mut vst3 = Vec::new();
    walk(&target.join("bundled/Plate Reverb.vst3"), "Plate Reverb.vst3", &mut vst3)?;

    let mut args = vec!["-p", "plate-reverb-standalone"];
    if cfg!(windows) {
        args.extend(["--features", "asio"]);
    }
    let app = build(&root, &args, &target, "plate-reverb", None)?;
    let app = vec![(format!("plate-reverb{EXE_SUFFIX}"), app)];

    pack(&out.join(format!("PlateReverb-VST3-{os}.zip")), &vst3)?;
    pack(&out.join(format!("PlateReverb-Standalone-{os}.zip")), &app)?;

    let payload = target.join("payload.zip");
    let files: Vec<_> = vst3
        .iter()
        .map(|(n, p)| (format!("vst3/{n}"), p.clone()))
        .chain(app.iter().map(|(n, p)| (format!("standalone/{n}"), p.clone())))
        .collect();
    pack(&payload, &files)?;
    let setup = build(
        &root,
        &["--manifest-path", "setup/Cargo.toml"],
        &target.join("setup"),
        "plate-reverb-setup",
        Some(&payload),
    )?;
    pack(
        &out.join(format!("PlateReverb-Setup-{os}.zip")),
        &[(format!("PlateReverb-Setup{EXE_SUFFIX}"), setup.clone())],
    )?;

    if cfg!(target_os = "linux") {
        let runtime = build(&root, &["-p", "plate-reverb-appimage"], &target, "plate-reverb-appimage", None)?;
        let arch = std::env::consts::ARCH;
        // forks built by GitHub Actions point at their own releases
        let repo = std::env::var("GITHUB_REPOSITORY").unwrap_or_else(|_| "Theplayernew/PlateReverb".into());
        let repo = repo.replace('/', "|");
        for (kind, binary, id, title) in [
            ("Standalone", &app[0].1, "plate-reverb", "Plate Reverb"),
            ("Setup", &setup, "plate-reverb-setup", "Plate Reverb Setup"),
        ] {
            let name = format!("PlateReverb-{kind}-{arch}.AppImage");
            let path = out.join(&name);
            let update_info = format!("gh-releases-zsync|{repo}|latest|{name}.zsync");
            appimage::pack(&path, &runtime, binary, id, title, &update_info)?;
            zsync::write(&path)?;
        }
    }
    Ok(())
}

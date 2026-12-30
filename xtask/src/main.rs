//! `dist` builds the release files; everything else goes to nice-plug's bundler.
mod appimage;
mod dist;
mod zsync;

fn main() -> nice_plug_xtask::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    match std::env::args().nth(1).as_deref() {
        Some("dist") => dist::dist(&root),
        _ => nice_plug_xtask::main(),
    }
}

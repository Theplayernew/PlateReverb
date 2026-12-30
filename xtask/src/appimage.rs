//! Writes AppImages: the Rust runtime followed by a squashfs image.
use anyhow::{Context, Result, ensure};
use backhand::compression::Compressor;
use backhand::{FilesystemCompressor, FilesystemWriter, NodeHeader};
use std::io::{Cursor, Write};
use std::path::Path;

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">
<rect width="256" height="256" rx="40" fill="#1c1c1e"/>
<path d="M40 200V56M72 200V88M104 200V112M136 200V136M168 200V156M200 200V174" stroke="#e0a458" stroke-width="14" stroke-linecap="round"/>
</svg>
"##;

/// Offset and size of a section in a 64-bit little-endian ELF file.
fn section(elf: &[u8], wanted: &str) -> Option<(usize, usize)> {
    let int = |at: usize, len: usize| {
        let bytes = elf.get(at..at.checked_add(len)?)?;
        Some(bytes.iter().rev().fold(0usize, |n, b| (n << 8) | usize::from(*b)))
    };
    let (table, entry) = (int(0x28, 8)?, int(0x3a, 2)?);
    let (count, names) = (int(0x3c, 2)?, int(0x3e, 2)?);
    let names = int(table + names * entry + 0x18, 8)?;
    (0..count).map(|i| table + i * entry).find_map(|header| {
        let name = elf.get(names + int(header, 4)?..)?.split(|b| *b == 0).next()?;
        (name == wanted.as_bytes()).then_some((int(header + 0x18, 8)?, int(header + 0x20, 8)?))
    })
}

pub fn pack(path: &Path, runtime: &Path, app: &Path, id: &str, title: &str, update_info: &str) -> Result<()> {
    let mut image = std::fs::read(runtime)?;
    // "AI" 2: how desktop tools recognise an AppImage; these ELF header bytes are unused
    image.get_mut(8..11).context("runtime is too small")?.copy_from_slice(b"AI\x02");

    let (offset, size) = section(&image, ".upd_info").context("runtime has no .upd_info section")?;
    ensure!(update_info.len() < size, "update information is too long");
    image
        .get_mut(offset..offset + update_info.len())
        .context("runtime is truncated")?
        .copy_from_slice(update_info.as_bytes());

    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={title}\nExec=AppRun\nIcon={id}\nCategories=AudioVideo;Audio;\n"
    );
    let header = NodeHeader { permissions: 0o755, ..NodeHeader::default() };
    let mut fs = FilesystemWriter::default();
    fs.set_compressor(FilesystemCompressor::new(Compressor::Gzip, None)?);
    fs.set_root_mode(0o755);
    fs.push_file(Cursor::new(std::fs::read(app)?), "AppRun", header)?;
    fs.push_file(Cursor::new(desktop.into_bytes()), format!("{id}.desktop"), header)?;
    fs.push_file(Cursor::new(ICON.as_bytes()), format!("{id}.svg"), header)?;
    fs.push_file(Cursor::new(ICON.as_bytes()), ".DirIcon", header)?;
    let mut squashfs = Cursor::new(Vec::new());
    fs.write(&mut squashfs)?;

    let mut out = std::fs::File::create(path)?;
    out.write_all(&image)?;
    out.write_all(squashfs.get_ref())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

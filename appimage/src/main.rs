//! AppImage runtime. `cargo xtask dist` appends a squashfs image to this binary; at launch
//! it unpacks AppRun to a private temp folder and runs it, so no FUSE is needed.

/// Filled in by `cargo xtask dist`; tools such as Gear Lever read it to find updates.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(link_section = ".upd_info")]
static UPDATE_INFO: [u8; 1024] = [0; 1024];

#[cfg(target_os = "linux")]
fn main() {
    match linux::run() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("AppImage: {e}");
            std::process::exit(127);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use backhand::{FilesystemReader, InnerNode};
    use std::error::Error;
    use std::fs::{self, File};
    use std::io::{self, BufReader, Read, Seek, SeekFrom};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::Path;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// The image starts where the ELF ends: after the section header table.
    fn elf_size(file: &mut File) -> io::Result<u64> {
        let mut header = [0u8; 64];
        file.read_exact(&mut header)?;
        if header[..6] != [0x7f, b'E', b'L', b'F', 2, 1] {
            return Err(io::Error::other("not a 64-bit little-endian ELF"));
        }
        let table = u64::from_le_bytes(std::array::from_fn(|i| header[0x28 + i]));
        let entry = u16::from_le_bytes([header[0x3a], header[0x3b]]);
        let count = u16::from_le_bytes([header[0x3c], header[0x3d]]);
        Ok(table + u64::from(entry) * u64::from(count))
    }

    fn unpack(image: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
        let mut file = File::open(image)?;
        let offset = elf_size(&mut file)?;
        file.seek(SeekFrom::Start(0))?;
        let fs = FilesystemReader::from_reader_with_offset(BufReader::new(file), offset)?;
        for node in fs.files() {
            if let InnerNode::File(data) = &node.inner {
                if node.fullpath == Path::new("/AppRun") {
                    let mut out = File::options().write(true).create_new(true).mode(0o700).open(to)?;
                    io::copy(&mut fs.file(data).reader(), &mut out)?;
                    return Ok(());
                }
            }
        }
        Err("AppRun is missing".into())
    }

    pub fn run() -> Result<i32, Box<dyn Error>> {
        let image = std::env::current_exe()?;
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = std::env::temp_dir().join(format!(".plate-reverb-{}-{nanos}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let app = dir.join("AppRun");

        let mut args = std::env::args_os();
        let name = args.next().unwrap_or_default();
        let child = unpack(&image, &app).and_then(|()| {
            Ok(Command::new(&app).arg0(name).args(args).env("APPIMAGE", &image).spawn()?)
        });
        // a running program keeps its file alive, so nothing is left behind even if killed
        let _ = fs::remove_dir_all(&dir);

        let status = child?.wait()?;
        Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
    }
}

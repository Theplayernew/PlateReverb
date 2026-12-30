//! Writes `<file>.zsync`, which lets updaters download only the blocks that changed.
use anyhow::{Context, Result};
use md4::Md4;
use sha1::{Digest, Sha1};
use std::path::Path;

const BLOCK: usize = 2048;

/// zsync's rolling checksum of one block.
fn rsum(block: &[u8]) -> [u8; 4] {
    let (mut a, mut b) = (0u16, 0u16);
    for byte in block {
        a = a.wrapping_add(u16::from(*byte));
        b = b.wrapping_add(a);
    }
    let ([a0, a1], [b0, b1]) = (a.to_be_bytes(), b.to_be_bytes());
    [a0, a1, b0, b1]
}

pub fn write(path: &Path) -> Result<()> {
    let data = std::fs::read(path)?;
    let name = path.file_name().and_then(|n| n.to_str()).context("bad file name")?;
    let sha1: String = Sha1::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    // the URL is relative: both files are assets of the same release
    let mut out = format!(
        "zsync: 0.6.2\nFilename: {name}\nBlocksize: {BLOCK}\nLength: {}\nHash-Lengths: 1,4,16\nURL: {name}\nSHA-1: {sha1}\n\n",
        data.len()
    )
    .into_bytes();
    for chunk in data.chunks(BLOCK) {
        let mut block = [0u8; BLOCK];
        block[..chunk.len()].copy_from_slice(chunk);
        out.extend_from_slice(&rsum(&block));
        out.extend_from_slice(&Md4::digest(block));
    }
    std::fs::write(path.with_file_name(format!("{name}.zsync")), out)?;
    Ok(())
}

//! Embeds the zip named by PLATE_PAYLOAD (built by `cargo xtask dist`).
fn main() {
    println!("cargo:rerun-if-env-changed=PLATE_PAYLOAD");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("payload.zip");
    match std::env::var_os("PLATE_PAYLOAD") {
        Some(payload) => {
            println!("cargo:rerun-if-changed={}", payload.to_string_lossy());
            std::fs::copy(payload, out).expect("cannot read PLATE_PAYLOAD");
        }
        None => std::fs::write(out, []).unwrap(),
    }
}

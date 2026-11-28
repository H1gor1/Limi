fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let plist = "src/audio/Info.plist";
    println!("cargo:rerun-if-changed={plist}");
    // The standalone macOS executable needs a usage description for the
    // system audio recording permission prompt.
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let path = format!("{manifest}/{plist}");
    for argument in ["-sectcreate", "__TEXT", "__info_plist", &path] {
        println!("cargo:rustc-link-arg-bin=limi=-Xlinker");
        println!("cargo:rustc-link-arg-bin=limi={argument}");
    }
}

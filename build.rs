fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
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
    } else {
        #[cfg(target_os = "windows")]
        if target_os == "windows" {
            let icon = "packaging/windows/limi.ico";
            println!("cargo:rerun-if-changed={icon}");
            let mut res = winresource::WindowsResource::new();
            res.set_icon(icon);
            res.set("ProductName", "Limi");
            res.set(
                "FileDescription",
                "Share a mouse, keyboard, audio, files, and clipboard between computers",
            );
            res.set("OriginalFilename", "limi.exe");
            res.compile().expect("embed Windows resources");
        }
    }
}

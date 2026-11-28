use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    use std::os::unix::ffi::OsStringExt;
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.contains("KDE"));
    let native = ("kdialog", ["--getopenfilename", "."]);
    let gtk = ("zenity", ["--file-selection", "--title=Enviar arquivo"]);
    for (program, args) in if kde { [native, gtk] } else { [gtk, native] } {
        match std::process::Command::new(program).args(args).output() {
            Ok(output) if output.status.success() => {
                let mut path = output.stdout;
                if path.last() == Some(&b'\n') {
                    path.pop();
                }
                return Ok(
                    (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(path)))
                );
            }
            Ok(output) if output.status.code() == Some(1) => return Ok(None),
            _ => {}
        }
    }
    Err(
        "O seletor de arquivos não abriu. Solte o arquivo na janela ou instale Zenity ou KDialog."
            .into(),
    )
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    Ok(rfd::FileDialog::new()
        .set_title("Enviar arquivo")
        .pick_file())
}

pub fn open_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    let program = "xdg-open";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
}

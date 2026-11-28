use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    use std::os::unix::ffi::OsStringExt;
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.contains("KDE"));
    let native = ("kdialog", ["--getopenfilename", "."]);
    let gtk = ("zenity", ["--file-selection", "--title=Send file"]);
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
        "Could not open the file picker. Drop the file into this window or install Zenity or KDialog."
            .into(),
    )
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn pick_file() -> Result<Option<PathBuf>, String> {
    Ok(rfd::FileDialog::new().set_title("Send file").pick_file())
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

fn validate_https_url(url: &str) -> std::io::Result<()> {
    if !url.starts_with("https://")
        || url.len() <= "https://".len()
        || url["https://".len()..].starts_with('/')
        || url
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "URL must use HTTPS without whitespace or control characters.",
        ));
    }
    Ok(())
}

/// Open an HTTPS URL in the system default browser.
pub fn open_url(url: &str) -> std::io::Result<()> {
    validate_https_url(url)?;
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::validate_https_url;

    #[test]
    fn accepts_valid_https_urls() {
        assert!(validate_https_url("https://github.com/H1gor1/Limi/releases").is_ok());
        assert!(validate_https_url("https://limi.example.com/download/linux").is_ok());
    }

    #[test]
    fn rejects_non_https_or_whitespace_urls() {
        for bad in [
            "",
            "http://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "https:///path",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://example.com/\0",
        ] {
            let err = validate_https_url(bad).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }
}

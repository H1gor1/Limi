use super::manifest::{http_agent, validate_sha256, UpdateAsset, UpdateFormat, MAX_UPDATE_BYTES};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::{BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tar::{Archive, EntryType};

const MAX_ARCHIVE_ENTRIES: usize = 2048;
const MAX_ARCHIVE_UNPACKED_BYTES: u64 = 300 * 1024 * 1024;
const PROGRESS_NOTIFY_STEP_BYTES: u64 = 256 * 1024;

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallTarget {
    AppImage(PathBuf),
    WindowsExe(PathBuf),
    MacAppBundle(PathBuf),
    ReadOnly(String),
    Unmanaged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub version: String,
    pub format: UpdateFormat,
    pub staged_path: PathBuf,
    pub target_path: PathBuf,
    pub sha256: String,
}

pub fn detect_install_target() -> InstallTarget {
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    detect_install_target_from(appimage.as_deref(), exe.as_deref())
}

pub(crate) fn detect_install_target_from(
    appimage_path: Option<&Path>,
    exe_path: Option<&Path>,
) -> InstallTarget {
    #[cfg(target_os = "linux")]
    {
        let _ = exe_path;
        let Some(path) = appimage_path.filter(|p| !p.as_os_str().is_empty() && p.is_file()) else {
            return InstallTarget::Unmanaged;
        };
        let writable = path.parent().is_some_and(dir_is_writable);
        if writable {
            InstallTarget::AppImage(path.to_path_buf())
        } else {
            InstallTarget::ReadOnly(
                "Limi cannot replace the AppImage because its folder is read-only.".into(),
            )
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = appimage_path;
        let Some(exe) = exe_path.filter(|p| p.is_file()) else {
            return InstallTarget::Unmanaged;
        };
        if exe.parent().is_some_and(dir_is_writable) {
            InstallTarget::WindowsExe(exe.to_path_buf())
        } else {
            InstallTarget::ReadOnly(
                "Limi is installed in a protected folder. Download and run the installer manually."
                    .into(),
            )
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = appimage_path;
        let Some(bundle) = exe_path.and_then(mac_bundle_root).filter(|p| p.is_dir()) else {
            return InstallTarget::Unmanaged;
        };
        if bundle.parent().is_some_and(dir_is_writable) {
            InstallTarget::MacAppBundle(bundle)
        } else {
            InstallTarget::ReadOnly(
                "Limi cannot update in place inside this Applications folder. Download the disk image manually."
                    .into(),
            )
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (appimage_path, exe_path);
        InstallTarget::Unmanaged
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn mac_bundle_root(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    (app_dir.extension()?.to_str()? == "app").then(|| app_dir.to_path_buf())
}

pub(crate) fn target_matches_format(target: &InstallTarget, format: UpdateFormat) -> bool {
    matches!(
        (target, format),
        (InstallTarget::AppImage(_), UpdateFormat::Appimage)
            | (InstallTarget::WindowsExe(_), UpdateFormat::Exe)
            | (InstallTarget::MacAppBundle(_), UpdateFormat::AppTarGz)
    )
}

fn dir_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    for _ in 0..4 {
        let probe = dir.join(format!(
            ".limi-write-test-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(&probe);
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

pub fn pending_path(updates_dir: &Path) -> PathBuf {
    updates_dir.join("pending.json")
}

pub fn read_pending(updates_dir: &Path) -> Option<PendingUpdate> {
    let text = std::fs::read_to_string(pending_path(updates_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn clear_pending(updates_dir: &Path) {
    let _ = std::fs::remove_file(pending_path(updates_dir));
    let _ = std::fs::remove_dir_all(updates_dir.join("staged"));
}

fn write_pending(updates_dir: &Path, pending: &PendingUpdate) -> Result<(), String> {
    std::fs::create_dir_all(updates_dir)
        .map_err(|e| format!("Could not prepare updates directory: {e}"))?;
    let payload = serde_json::to_vec_pretty(pending)
        .map_err(|e| format!("Could not encode pending update state: {e}"))?;
    let target = pending_path(updates_dir);
    let (tmp, mut file) = loop {
        let tmp = updates_dir.join(format!(".pending-{:016x}.tmp", rand::random::<u64>()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not write pending update file: {e}")),
        }
    };
    let result = file
        .write_all(&payload)
        .and_then(|_| file.sync_all())
        .and_then(|_| std::fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("Could not save pending update state: {e}"))
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn sanitize_version_for_filename(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        "update".into()
    } else {
        cleaned
    }
}

pub fn download_and_stage(
    updates_dir: &Path,
    version: &str,
    asset: &UpdateAsset,
    target: &InstallTarget,
    allow_local_http: bool,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PendingUpdate, String> {
    let target_path = match (target, asset.format) {
        (InstallTarget::AppImage(path), UpdateFormat::Appimage)
        | (InstallTarget::WindowsExe(path), UpdateFormat::Exe)
        | (InstallTarget::MacAppBundle(path), UpdateFormat::AppTarGz) => path.clone(),
        _ => return Err("Automatic update is not supported for this installation.".into()),
    };
    if !validate_sha256(&asset.sha256) || asset.size == 0 || asset.size > MAX_UPDATE_BYTES {
        return Err("Update metadata contains invalid integrity information.".into());
    }

    let staged_dir = updates_dir.join("staged");
    std::fs::create_dir_all(&staged_dir)
        .map_err(|e| format!("Could not create staging directory: {e}"))?;

    let (part_path, mut part_file) = loop {
        let part = staged_dir.join(format!(".download-{:016x}.part", rand::random::<u64>()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&part) {
            Ok(file) => break (part, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not create update download file: {e}")),
        }
    };

    let download_result = (|| -> Result<PendingUpdate, String> {
        let agent = http_agent(Duration::from_secs(600), allow_local_http);
        let response = agent
            .get(&asset.url)
            .call()
            .map_err(|e| format!("Could not download update: {e}"))?;
        if let Some(len) = response.body().content_length() {
            if len > MAX_UPDATE_BYTES {
                return Err("Update package exceeds the maximum allowed size.".into());
            }
        }
        let total = response.body().content_length().or(Some(asset.size));
        let mut reader = response
            .into_body()
            .into_reader()
            .take(MAX_UPDATE_BYTES + 1);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut written = 0u64;
        let mut last_notified = 0u64;
        on_progress(0, total);
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Download interrupted: {e}"))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > MAX_UPDATE_BYTES {
                return Err("Update package exceeds the maximum allowed size.".into());
            }
            part_file
                .write_all(&buf[..n])
                .map_err(|e| format!("Could not write downloaded update: {e}"))?;
            hasher.update(&buf[..n]);
            if written - last_notified >= PROGRESS_NOTIFY_STEP_BYTES {
                last_notified = written;
                on_progress(written, total);
            }
        }
        on_progress(written, total);
        if written != asset.size {
            return Err("Downloaded update size did not match the release manifest.".into());
        }
        let actual_sha = hex_lower(&hasher.finalize());
        if actual_sha != asset.sha256 {
            return Err("Downloaded update failed integrity verification.".into());
        }
        part_file
            .sync_all()
            .map_err(|e| format!("Could not flush downloaded update: {e}"))?;
        drop(part_file);

        if asset.format == UpdateFormat::AppTarGz {
            validate_tar_gz(&part_path)?;
        }

        let ext = match asset.format {
            UpdateFormat::Exe => "exe",
            UpdateFormat::Appimage => "AppImage",
            UpdateFormat::AppTarGz => "app.tar.gz",
        };
        let staged_name = format!(
            "limi-update-{}.{ext}",
            sanitize_version_for_filename(version)
        );
        let staged_path = staged_dir.join(staged_name);
        if let Ok(entries) = std::fs::read_dir(&staged_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p != part_path {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        std::fs::rename(&part_path, &staged_path)
            .map_err(|e| format!("Could not finalize staged update: {e}"))?;

        let pending = PendingUpdate {
            version: version.to_owned(),
            format: asset.format,
            staged_path,
            target_path,
            sha256: asset.sha256.clone(),
        };
        write_pending(updates_dir, &pending)?;
        Ok(pending)
    })();

    if download_result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    download_result
}

fn normalize_rel_path(path: &Path) -> Result<PathBuf, String> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Archive contains an unsafe file path.".into());
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err("Archive contains an empty file path.".into());
    }
    Ok(normalized)
}

fn validate_symlink_target(link_rel_path: &Path, target: &Path) -> Result<(), String> {
    if target.is_absolute() {
        return Err("Archive contains an absolute symlink target.".into());
    }
    let mut parts: Vec<std::ffi::OsString> = link_rel_path
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    Component::Normal(s) => Some(s.to_os_string()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err("Archive symlink escapes the application bundle.".into());
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err("Archive contains an unsafe symlink target.".into());
            }
        }
    }
    if parts.first().and_then(|s| s.to_str()) != Some("Limi.app") {
        return Err("Archive symlink points outside Limi.app.".into());
    }
    Ok(())
}

fn process_tar_gz(archive_path: &Path, extract_to: Option<&Path>) -> Result<(), String> {
    let file = std::fs::File::open(archive_path)
        .map_err(|e| format!("Could not open update archive: {e}"))?;
    let mut archive = Archive::new(GzDecoder::new(BufReader::new(file)));
    let entries = archive
        .entries()
        .map_err(|e| format!("Could not read update archive: {e}"))?;

    let mut entry_count = 0usize;
    let mut total_unpacked = 0u64;
    let mut saw_main_binary = false;

    for entry in entries {
        entry_count += 1;
        if entry_count > MAX_ARCHIVE_ENTRIES {
            return Err("Update archive contains too many entries.".into());
        }
        let mut entry = entry.map_err(|e| format!("Corrupt entry in update archive: {e}"))?;
        let raw_path = entry
            .path()
            .map_err(|e| format!("Invalid path in update archive: {e}"))?
            .into_owned();
        let rel_path = normalize_rel_path(&raw_path)?;
        if rel_path
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            != Some("Limi.app")
        {
            return Err("Update archive contains entries outside Limi.app.".into());
        }
        let kind = entry.header().entry_type();
        match kind {
            EntryType::Directory => {
                if let Some(dest_root) = extract_to {
                    std::fs::create_dir_all(dest_root.join(&rel_path))
                        .map_err(|e| format!("Could not create bundle directory: {e}"))?;
                }
            }
            EntryType::Regular | EntryType::Continuous => {
                let size = entry
                    .header()
                    .size()
                    .map_err(|e| format!("Invalid file size in update archive: {e}"))?;
                total_unpacked = total_unpacked.saturating_add(size);
                if total_unpacked > MAX_ARCHIVE_UNPACKED_BYTES {
                    return Err("Update archive exceeds maximum unpacked size.".into());
                }
                if rel_path == Path::new("Limi.app/Contents/MacOS/limi") {
                    saw_main_binary = true;
                }
                if let Some(dest_root) = extract_to {
                    let dest = dest_root.join(&rel_path);
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("Could not create parent folder: {e}"))?;
                    }
                    let mut out = std::fs::File::create(&dest)
                        .map_err(|e| format!("Could not extract {}: {e}", rel_path.display()))?;
                    std::io::copy(&mut entry, &mut out)
                        .map_err(|e| format!("Could not write {}: {e}", rel_path.display()))?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let mode = entry.header().mode().unwrap_or(0o644);
                        let perm = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(perm))
                            .map_err(|e| format!("Could not set permissions: {e}"))?;
                    }
                }
            }
            EntryType::Symlink => {
                let link_target = entry
                    .link_name()
                    .map_err(|e| format!("Invalid symlink in update archive: {e}"))?
                    .ok_or_else(|| "Symlink entry missing target.".to_owned())?
                    .into_owned();
                validate_symlink_target(&rel_path, &link_target)?;
                if let Some(_dest_root) = extract_to {
                    #[cfg(unix)]
                    {
                        let dest = _dest_root.join(&rel_path);
                        if let Some(parent) = dest.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| format!("Could not create symlink folder: {e}"))?;
                        }
                        if dest.exists() || dest.symlink_metadata().is_ok() {
                            let _ = std::fs::remove_file(&dest);
                        }
                        std::os::unix::fs::symlink(&link_target, &dest)
                            .map_err(|e| format!("Could not create symlink: {e}"))?;
                    }
                }
            }
            _ => {
                return Err("Update archive contains an unsupported entry type.".into());
            }
        }
    }

    if !saw_main_binary {
        return Err("Update archive is missing Limi.app/Contents/MacOS/limi.".into());
    }
    Ok(())
}

pub fn validate_tar_gz(archive_path: &Path) -> Result<(), String> {
    process_tar_gz(archive_path, None)
}

pub fn extract_tar_gz_safe(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    process_tar_gz(archive_path, Some(dest_dir))
}

pub(crate) fn backup_path_for(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let mut name = path.file_name()?.to_os_string();
    name.push(".old");
    Some(parent.join(name))
}

pub fn default_relaunch(format: &UpdateFormat, target_path: &Path) -> Result<(), String> {
    let result = match format {
        UpdateFormat::Appimage => Command::new(target_path)
            .env_remove("APPIMAGE")
            .env_remove("APPDIR")
            .env_remove("ARGV0")
            .env_remove("OWD")
            .spawn(),
        UpdateFormat::Exe => Command::new(target_path).spawn(),
        UpdateFormat::AppTarGz => Command::new("open").arg("-n").arg(target_path).spawn(),
    };
    result
        .map(|_| ())
        .map_err(|e| format!("Updated Limi, but could not relaunch automatically: {e}"))
}

fn copy_and_sync(src: &Path, dst: &Path, executable: bool) -> Result<(), String> {
    let mut reader =
        std::fs::File::open(src).map_err(|e| format!("Could not open {}: {e}", src.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut writer = options
        .open(dst)
        .map_err(|e| format!("Could not write {}: {e}", dst.display()))?;
    std::io::copy(&mut reader, &mut writer)
        .map_err(|e| format!("Could not copy to {}: {e}", dst.display()))?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Could not mark {} executable: {e}", dst.display()))?;
    }
    writer
        .sync_all()
        .map_err(|e| format!("Could not sync {}: {e}", dst.display()))?;
    Ok(())
}

pub fn apply_pending_at<F>(
    updates_dir: &Path,
    relaunch: bool,
    spawn_relaunch: F,
) -> Result<bool, String>
where
    F: FnOnce(&UpdateFormat, &Path) -> Result<(), String>,
{
    let Some(pending) = read_pending(updates_dir) else {
        return Ok(false);
    };
    if !pending.staged_path.is_file() {
        clear_pending(updates_dir);
        return Err("Staged update file was missing and has been cleared.".into());
    }
    let actual_sha = sha256_file(&pending.staged_path)?;
    if actual_sha != pending.sha256 {
        clear_pending(updates_dir);
        return Err("Staged update failed integrity verification and was discarded.".into());
    }

    let parent = pending
        .target_path
        .parent()
        .ok_or_else(|| "Update target path has no parent directory.".to_owned())?;
    let pid = std::process::id();

    match pending.format {
        UpdateFormat::Appimage => {
            let tmp = parent.join(format!(".limi-update-{pid}.AppImage"));
            let copy_res = (|| -> Result<(), String> {
                copy_and_sync(&pending.staged_path, &tmp, true)?;
                std::fs::rename(&tmp, &pending.target_path)
                    .map_err(|e| format!("Could not replace AppImage: {e}"))?;
                Ok(())
            })();
            if copy_res.is_err() {
                let _ = std::fs::remove_file(&tmp);
                return copy_res.map(|()| false);
            }
        }
        UpdateFormat::Exe => {
            let tmp = parent.join(format!(".limi-update-{pid}.exe"));
            let backup = backup_path_for(&pending.target_path)
                .ok_or_else(|| "Could not determine backup path for executable.".to_owned())?;
            let swap_res = (|| -> Result<(), String> {
                copy_and_sync(&pending.staged_path, &tmp, false)?;
                let _ = std::fs::remove_file(&backup);
                let moved_existing = if pending.target_path.exists() {
                    std::fs::rename(&pending.target_path, &backup)
                        .map_err(|e| format!("Could not move current executable aside: {e}"))?;
                    true
                } else {
                    false
                };
                if let Err(e) = std::fs::rename(&tmp, &pending.target_path) {
                    if moved_existing {
                        let _ = std::fs::rename(&backup, &pending.target_path);
                    }
                    return Err(format!("Could not install updated executable: {e}"));
                }
                let _ = std::fs::remove_file(&backup);
                Ok(())
            })();
            if swap_res.is_err() {
                let _ = std::fs::remove_file(&tmp);
                return swap_res.map(|()| false);
            }
        }
        UpdateFormat::AppTarGz => {
            let extract_dir = parent.join(format!(".limi-extract-{pid}"));
            let backup = parent.join(format!(".limi-old-{pid}.app"));
            let _ = std::fs::remove_dir_all(&extract_dir);
            let _ = std::fs::remove_dir_all(&backup);
            let swap_res = (|| -> Result<(), String> {
                std::fs::create_dir_all(&extract_dir)
                    .map_err(|e| format!("Could not prepare macOS update directory: {e}"))?;
                extract_tar_gz_safe(&pending.staged_path, &extract_dir)?;
                let new_bundle = extract_dir.join("Limi.app");
                if !new_bundle.join("Contents/MacOS/limi").is_file() {
                    return Err("Extracted bundle is missing Limi.app/Contents/MacOS/limi.".into());
                }
                let moved_existing = if pending.target_path.exists() {
                    std::fs::rename(&pending.target_path, &backup)
                        .map_err(|e| format!("Could not move previous Limi.app aside: {e}"))?;
                    true
                } else {
                    false
                };
                if let Err(e) = std::fs::rename(&new_bundle, &pending.target_path) {
                    if moved_existing {
                        let _ = std::fs::rename(&backup, &pending.target_path);
                    }
                    return Err(format!("Could not move new Limi.app into place: {e}"));
                }
                Ok(())
            })();
            let _ = std::fs::remove_dir_all(&extract_dir);
            if swap_res.is_ok() {
                let _ = std::fs::remove_dir_all(&backup);
            } else {
                return swap_res.map(|()| false);
            }
        }
    }

    clear_pending(updates_dir);
    if relaunch {
        spawn_relaunch(&pending.format, &pending.target_path)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tar::{Builder, Header};

    fn make_tar_gz(entries: Vec<(&str, EntryType, &[u8], Option<&str>)>) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut tar = Builder::new(&mut gz);
            for (path, kind, data, link) in entries {
                let mut header = Header::new_gnu();
                header.set_entry_type(kind);
                header.set_size(data.len() as u64);
                header.set_mode(if path.ends_with("/limi") {
                    0o755
                } else {
                    0o644
                });
                if let Some(target) = link {
                    header.set_link_name(target).unwrap();
                }
                header.set_cksum();
                tar.append_data(&mut header, path, data).unwrap();
            }
            tar.finish().unwrap();
        }
        gz.finish().unwrap()
    }

    fn make_raw_tar_gz_with_path(raw_name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut header = Header::new_ustar();
        header.set_entry_type(EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.as_mut_bytes()[..raw_name.len()].copy_from_slice(raw_name);
        header.set_cksum();

        let mut tar_bytes = Vec::new();
        tar_bytes.extend_from_slice(header.as_bytes());
        tar_bytes.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            tar_bytes.extend_from_slice(&vec![0u8; 512 - rem]);
        }
        tar_bytes.extend_from_slice(&[0u8; 1024]);

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar_bytes).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn tar_gz_validator_accepts_valid_bundle_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let valid_path = dir.path().join("valid.app.tar.gz");
        let valid_bytes = make_tar_gz(vec![
            ("Limi.app", EntryType::Directory, b"", None),
            ("Limi.app/Contents", EntryType::Directory, b"", None),
            ("Limi.app/Contents/MacOS", EntryType::Directory, b"", None),
            (
                "Limi.app/Contents/MacOS/limi",
                EntryType::Regular,
                b"#!/bin/sh\necho hi\n",
                None,
            ),
            (
                "Limi.app/Contents/Info.plist",
                EntryType::Regular,
                b"<plist/>",
                None,
            ),
            (
                "Limi.app/Contents/MacOS/alias",
                EntryType::Symlink,
                b"",
                Some("limi"),
            ),
        ]);
        std::fs::write(&valid_path, valid_bytes).unwrap();
        validate_tar_gz(&valid_path).expect("valid bundle tar");

        let extract_dir = dir.path().join("out");
        std::fs::create_dir_all(&extract_dir).unwrap();
        extract_tar_gz_safe(&valid_path, &extract_dir).expect("safe extract");
        assert!(extract_dir.join("Limi.app/Contents/MacOS/limi").is_file());

        // Path normalization rejects traversal and absolute paths directly
        assert!(normalize_rel_path(Path::new("../evil")).is_err());
        assert!(normalize_rel_path(Path::new("/etc/passwd")).is_err());
        assert!(normalize_rel_path(Path::new("Limi.app/../evil")).is_err());

        // Raw tar header path traversal in entry path
        let traversal_path = dir.path().join("traversal.tar.gz");
        let traversal_bytes = make_raw_tar_gz_with_path(b"../evil", b"nope");
        std::fs::write(&traversal_path, traversal_bytes).unwrap();
        assert!(validate_tar_gz(&traversal_path).is_err());

        // Escaping symlink
        let symlink_escape = dir.path().join("symlink.tar.gz");
        let symlink_bytes = make_tar_gz(vec![
            (
                "Limi.app/Contents/MacOS/limi",
                EntryType::Regular,
                b"bin",
                None,
            ),
            (
                "Limi.app/Contents/evil_link",
                EntryType::Symlink,
                b"",
                Some("../../../etc/passwd"),
            ),
        ]);
        std::fs::write(&symlink_escape, symlink_bytes).unwrap();
        assert!(validate_tar_gz(&symlink_escape).is_err());
    }

    #[test]
    fn detects_mac_bundle_root_from_executable_path() {
        let exe = Path::new("/Applications/Limi.app/Contents/MacOS/limi");
        assert_eq!(
            mac_bundle_root(exe),
            Some(PathBuf::from("/Applications/Limi.app"))
        );
        assert_eq!(mac_bundle_root(Path::new("/usr/local/bin/limi")), None);
    }

    #[test]
    fn applies_pending_appimage_exe_and_mac_bundle_updates() {
        let dir = tempfile::tempdir().unwrap();

        // 1. AppImage swap
        let appimage_updates = dir.path().join("u1");
        let appimage_staged = appimage_updates.join("staged");
        std::fs::create_dir_all(&appimage_staged).unwrap();
        let staged_file = appimage_staged.join("new.AppImage");
        let target_file = dir.path().join("Limi.AppImage");
        std::fs::write(&target_file, b"old-appimage").unwrap();
        std::fs::write(&staged_file, b"new-appimage-v2").unwrap();
        let sha = sha256_file(&staged_file).unwrap();
        write_pending(
            &appimage_updates,
            &PendingUpdate {
                version: "0.2.0".into(),
                format: UpdateFormat::Appimage,
                staged_path: staged_file,
                target_path: target_file.clone(),
                sha256: sha,
            },
        )
        .unwrap();

        let mut relaunched = None;
        let applied = apply_pending_at(&appimage_updates, true, |fmt, p| {
            relaunched = Some((*fmt, p.to_path_buf()));
            Ok(())
        })
        .unwrap();
        assert!(applied);
        assert_eq!(std::fs::read(&target_file).unwrap(), b"new-appimage-v2");
        assert!(!pending_path(&appimage_updates).exists());
        assert_eq!(relaunched, Some((UpdateFormat::Appimage, target_file)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("Limi.AppImage"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }

        // 2. Windows-style Exe swap
        let exe_updates = dir.path().join("u2");
        let exe_staged = exe_updates.join("staged");
        std::fs::create_dir_all(&exe_staged).unwrap();
        let staged_exe = exe_staged.join("new.exe");
        let target_exe = dir.path().join("limi.exe");
        std::fs::write(&target_exe, b"old-exe").unwrap();
        std::fs::write(&staged_exe, b"new-exe-v2").unwrap();
        let sha = sha256_file(&staged_exe).unwrap();
        write_pending(
            &exe_updates,
            &PendingUpdate {
                version: "0.2.0".into(),
                format: UpdateFormat::Exe,
                staged_path: staged_exe,
                target_path: target_exe.clone(),
                sha256: sha,
            },
        )
        .unwrap();
        assert!(apply_pending_at(&exe_updates, false, |_, _| Ok(())).unwrap());
        assert_eq!(std::fs::read(&target_exe).unwrap(), b"new-exe-v2");
        assert!(!pending_path(&exe_updates).exists());

        // 3. macOS .app bundle swap
        let mac_updates = dir.path().join("u3");
        let mac_staged = mac_updates.join("staged");
        std::fs::create_dir_all(&mac_staged).unwrap();
        let target_app = dir.path().join("Limi.app");
        std::fs::create_dir_all(target_app.join("Contents/MacOS")).unwrap();
        std::fs::write(target_app.join("Contents/MacOS/limi"), b"old-mac").unwrap();
        let tar_gz = mac_staged.join("Limi.app.tar.gz");
        let archive_bytes = make_tar_gz(vec![
            ("Limi.app", EntryType::Directory, b"", None),
            ("Limi.app/Contents", EntryType::Directory, b"", None),
            ("Limi.app/Contents/MacOS", EntryType::Directory, b"", None),
            (
                "Limi.app/Contents/MacOS/limi",
                EntryType::Regular,
                b"new-mac-v2",
                None,
            ),
        ]);
        std::fs::write(&tar_gz, archive_bytes).unwrap();
        let sha = sha256_file(&tar_gz).unwrap();
        write_pending(
            &mac_updates,
            &PendingUpdate {
                version: "0.2.0".into(),
                format: UpdateFormat::AppTarGz,
                staged_path: tar_gz,
                target_path: target_app.clone(),
                sha256: sha,
            },
        )
        .unwrap();
        assert!(apply_pending_at(&mac_updates, false, |_, _| Ok(())).unwrap());
        assert_eq!(
            std::fs::read(target_app.join("Contents/MacOS/limi")).unwrap(),
            b"new-mac-v2"
        );
        assert!(!pending_path(&mac_updates).exists());
    }
}

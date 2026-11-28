mod apply;
mod manifest;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use apply::InstallTarget;
pub use manifest::UpdateAsset;
#[cfg(test)]
pub use manifest::UpdateFormat;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableRelease {
    pub version: String,
    pub notes: String,
    pub release_url: String,
    pub download: Option<UpdateAsset>,
    pub can_self_update: bool,
    pub unsupported_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(AvailableRelease),
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Ready {
        version: String,
    },
    Failed(String),
}

pub struct Updater {
    state: Arc<Mutex<UpdateState>>,
    busy: Arc<AtomicBool>,
    manifest_url: String,
    updates_dir: PathBuf,
    allow_local_http: bool,
}

fn default_updates_dir() -> PathBuf {
    crate::config::config_dir().join("updates")
}

pub fn prepare_on_startup() {
    #[cfg(target_os = "windows")]
    if let Ok(exe) = std::env::current_exe() {
        if let Some(backup) = apply::backup_path_for(&exe) {
            let _ = std::fs::remove_file(backup);
        }
    }

    let updates_dir = default_updates_dir();
    let Some(pending) = apply::read_pending(&updates_dir) else {
        return;
    };
    let is_newer =
        manifest::is_newer_version(&pending.version, env!("CARGO_PKG_VERSION")).unwrap_or(false);
    if !is_newer || !pending.staged_path.is_file() {
        apply::clear_pending(&updates_dir);
    }
}

pub fn apply_pending_on_exit(relaunch: bool) -> Result<bool, String> {
    apply::apply_pending_at(&default_updates_dir(), relaunch, apply::default_relaunch)
}

impl Updater {
    pub fn new() -> Self {
        Self::with_config(
            manifest::DEFAULT_MANIFEST_URL.to_owned(),
            default_updates_dir(),
            false,
        )
    }

    pub(crate) fn with_config(
        manifest_url: String,
        updates_dir: PathBuf,
        allow_local_http: bool,
    ) -> Self {
        let initial_state = match apply::read_pending(&updates_dir) {
            Some(pending)
                if manifest::is_newer_version(&pending.version, env!("CARGO_PKG_VERSION"))
                    .unwrap_or(false)
                    && pending.staged_path.is_file() =>
            {
                UpdateState::Ready {
                    version: pending.version,
                }
            }
            _ => UpdateState::Idle,
        };
        Self {
            state: Arc::new(Mutex::new(initial_state)),
            busy: Arc::new(AtomicBool::new(false)),
            manifest_url,
            updates_dir,
            allow_local_http,
        }
    }

    pub fn state(&self) -> UpdateState {
        self.state.lock().unwrap().clone()
    }

    pub(crate) fn check_blocking(
        &self,
        target: &InstallTarget,
        current_version: &str,
    ) -> Result<UpdateState, String> {
        let remote = manifest::fetch_manifest(&self.manifest_url, self.allow_local_http)?;
        if !manifest::is_newer_version(&remote.version, current_version)? {
            return Ok(UpdateState::UpToDate);
        }
        let release_url = if remote.release_url.is_empty() {
            manifest::RELEASES_FALLBACK_URL.to_owned()
        } else {
            remote.release_url
        };
        let download = manifest::current_platform_key()
            .and_then(|key| remote.updates.get(key))
            .cloned();
        let (can_self_update, unsupported_reason) = match (&download, target) {
            (Some(asset), target) if apply::target_matches_format(target, asset.format) => {
                (true, None)
            }
            (Some(_), InstallTarget::ReadOnly(reason)) => (false, Some(reason.clone())),
            (Some(_), InstallTarget::Unmanaged) => (
                false,
                Some(
                    "In-app replacement applies to packaged builds. Download the latest release manually."
                        .into(),
                ),
            ),
            _ => (
                false,
                Some("No automatic update package is published for this system.".into()),
            ),
        };
        Ok(UpdateState::Available(AvailableRelease {
            version: remote.version,
            notes: remote.notes,
            release_url,
            download,
            can_self_update,
            unsupported_reason,
        }))
    }

    pub fn check_in_background(&self, ctx: egui::Context) {
        if matches!(self.state(), UpdateState::Ready { .. }) {
            return;
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        *self.state.lock().unwrap() = UpdateState::Checking;
        ctx.request_repaint();

        let state = Arc::clone(&self.state);
        let busy = Arc::clone(&self.busy);
        let manifest_url = self.manifest_url.clone();
        let updates_dir = self.updates_dir.clone();
        let allow_local_http = self.allow_local_http;

        std::thread::spawn(move || {
            let helper = Updater::with_config(manifest_url, updates_dir, allow_local_http);
            let target = apply::detect_install_target();
            let next = match helper.check_blocking(&target, env!("CARGO_PKG_VERSION")) {
                Ok(s) => s,
                Err(msg) => UpdateState::Failed(msg),
            };
            *state.lock().unwrap() = next;
            busy.store(false, Ordering::Release);
            ctx.request_repaint();
        });
    }

    pub fn download_in_background(&self, ctx: egui::Context) {
        let release = match self.state() {
            UpdateState::Available(release)
                if release.can_self_update && release.download.is_some() =>
            {
                release
            }
            _ => return,
        };
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Some(asset) = release.download else {
            self.busy.store(false, Ordering::Release);
            return;
        };
        *self.state.lock().unwrap() = UpdateState::Downloading {
            version: release.version.clone(),
            downloaded: 0,
            total: Some(asset.size),
        };
        ctx.request_repaint();

        let state = Arc::clone(&self.state);
        let busy = Arc::clone(&self.busy);
        let updates_dir = self.updates_dir.clone();
        let allow_local_http = self.allow_local_http;

        std::thread::spawn(move || {
            let target = apply::detect_install_target();
            let next = Self::download_blocking(
                &updates_dir,
                &release.version,
                &asset,
                &target,
                allow_local_http,
                |downloaded, total| {
                    *state.lock().unwrap() = UpdateState::Downloading {
                        version: release.version.clone(),
                        downloaded,
                        total,
                    };
                    ctx.request_repaint();
                },
            );
            *state.lock().unwrap() = next;
            busy.store(false, Ordering::Release);
            ctx.request_repaint();
        });
    }

    pub(crate) fn download_blocking(
        updates_dir: &Path,
        version: &str,
        asset: &UpdateAsset,
        target: &InstallTarget,
        allow_local_http: bool,
        on_progress: impl FnMut(u64, Option<u64>),
    ) -> UpdateState {
        match apply::download_and_stage(
            updates_dir,
            version,
            asset,
            target,
            allow_local_http,
            on_progress,
        ) {
            Ok(pending) => UpdateState::Ready {
                version: pending.version,
            },
            Err(msg) => UpdateState::Failed(msg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn loopback_check_and_download_succeeds_and_rejects_bad_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let updates_dir = dir.path().join("updates");
        let target_path = dir.path().join("Limi.AppImage");
        std::fs::write(&target_path, b"old-binary").unwrap();

        let Some(platform_key) = manifest::current_platform_key() else {
            return;
        };
        let (target, format) = if cfg!(target_os = "linux") {
            (
                InstallTarget::AppImage(target_path.clone()),
                UpdateFormat::Appimage,
            )
        } else if cfg!(target_os = "windows") {
            (
                InstallTarget::WindowsExe(target_path.clone()),
                UpdateFormat::Exe,
            )
        } else {
            return;
        };

        let payload = b"limi-release-binary-contents".to_vec();
        let good_sha = apply::hex_lower(&<sha2::Sha256 as sha2::Digest>::digest(&payload));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let manifest_url = format!("http://127.0.0.1:{port}/latest.json");
        let download_url = format!("http://127.0.0.1:{port}/asset.bin");
        let fmt_str = match format {
            UpdateFormat::Exe => "exe",
            UpdateFormat::Appimage => "appimage",
            UpdateFormat::AppTarGz => "app-tar-gz",
        };
        let manifest_json = format!(
            r#"{{
                "schema": 1,
                "version": "99.0.0",
                "release_url": "https://github.com/H1gor1/Limi/releases/tag/v99.0.0",
                "notes": "Test release",
                "updates": {{
                    "{platform_key}": {{
                        "url": "{download_url}",
                        "sha256": "{good_sha}",
                        "size": {},
                        "format": "{fmt_str}"
                    }}
                }}
            }}"#,
            payload.len()
        )
        .into_bytes();

        let bad_payload = b"tampered-binary-contents-123".to_vec();
        assert_eq!(bad_payload.len(), payload.len());
        let server = std::thread::spawn(move || {
            for (ctype, body) in [
                ("application/json", manifest_json),
                ("application/octet-stream", payload),
                ("application/octet-stream", bad_payload),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
        });

        let updater = Updater::with_config(manifest_url, updates_dir.clone(), true);
        let state = updater.check_blocking(&target, "0.1.0").unwrap();
        let UpdateState::Available(avail) = state else {
            panic!("expected Available, got {state:?}");
        };
        assert!(avail.can_self_update);
        let asset = avail.download.clone().unwrap();

        let ready = Updater::download_blocking(
            &updates_dir,
            &avail.version,
            &asset,
            &target,
            true,
            |_, _| {},
        );
        assert_eq!(
            ready,
            UpdateState::Ready {
                version: "99.0.0".into()
            }
        );
        let pending = apply::read_pending(&updates_dir).expect("pending.json written");
        assert!(pending.staged_path.is_file());

        // Tampered download must fail and clean .part
        let failed = Updater::download_blocking(
            &updates_dir,
            &avail.version,
            &asset,
            &target,
            true,
            |_, _| {},
        );
        assert!(matches!(failed, UpdateState::Failed(_)), "{failed:?}");
        let leftover_parts: Vec<_> = std::fs::read_dir(updates_dir.join("staged"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftover_parts.is_empty());

        server.join().unwrap();
    }
}

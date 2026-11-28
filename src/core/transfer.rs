use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

/// Clipboard file limits. Use Send file for transfers above these limits.
pub const CLIP_FILES_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const CLIP_FILES_MAX_COUNT: usize = 5000;

const SENDING: &str = "Sending";
const RECEIVING: &str = "Receiving";
const WAITING_FOR_CONFIRMATION: &str = "Waiting for confirmation";

struct ClipBatch {
    dir: PathBuf,
    roots: Vec<String>,
    count: u32,
    batch: u64,
    received: u32,
    total: u64,
    bytes: u64,
    keep: bool,
}

impl Drop for ClipBatch {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Validate that a clipboard path is relative and stays inside the staging directory.
fn safe_rel(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in std::path::Path::new(name).components() {
        match c {
            std::path::Component::Normal(p) => out.push(p),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

struct IncomingFile {
    name: String,
    /// Final destination. None uses the downloads directory.
    dest: Option<PathBuf>,
    clip: bool,
    part: PathBuf,
    file: std::fs::File,
    size: u64,
    got: u64,
    hasher: Sha256,
}

fn open_source(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("Select a regular file"));
    }
    Ok(file)
}

fn ensure_sharing(core: &Core, clipboard_peer: Option<&str>) -> std::io::Result<()> {
    if core.active() && clipboard_peer.is_none_or(|id| core.peer_clipboard(id)) {
        Ok(())
    } else {
        Err(std::io::Error::other("Sharing is paused or disabled"))
    }
}

impl Core {
    pub fn send_file(self: &Arc<Self>, id: String, path: PathBuf) {
        let core = self.clone();
        std::thread::spawn(move || {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let peer = core.peer_name(&id);
            let session = core.sessions.lock().unwrap().get(&id).cloned();
            let Some(session) = session else {
                core.toast(format!("Could not send the file. {peer} is disconnected."));
                return;
            };
            let _transfer = session.transfer.lock().unwrap();
            let result = (|| -> std::io::Result<()> {
                ensure_sharing(&core, None)?;
                let mut f = open_source(&path)?;
                let size = f.metadata()?.len();
                *session.transfer_status.lock().unwrap() = Some(TransferStatus {
                    name: name.clone(),
                    ratio: 0.0,
                    description: SENDING.into(),
                });
                session.writer.send_bulk(&Msg::FileStart {
                    name: name.clone(),
                    size,
                    clip: false,
                })?;
                let mut sent = 0u64;
                let mut hasher = Sha256::new();
                let mut buf = vec![0u8; 60 * 1024];
                loop {
                    ensure_sharing(&core, None)?;
                    let n = std::io::Read::read(&mut f, &mut buf)?;
                    if n == 0 {
                        break;
                    }
                    if n as u64 > size.saturating_sub(sent) {
                        return Err(std::io::Error::other("The file changed during transfer"));
                    }
                    hasher.update(&buf[..n]);
                    session.writer.send_raw(&buf[..n])?;
                    sent += n as u64;
                    *session.transfer_status.lock().unwrap() = Some(TransferStatus {
                        name: name.clone(),
                        ratio: if size == 0 {
                            1.0
                        } else {
                            sent as f32 / size as f32
                        },
                        description: SENDING.into(),
                    });
                }
                if sent != size {
                    return Err(std::io::Error::other("The file changed during transfer"));
                }
                let sha: String = hasher
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                *session.transfer_status.lock().unwrap() = Some(TransferStatus {
                    name: name.clone(),
                    ratio: 1.0,
                    description: WAITING_FOR_CONFIRMATION.into(),
                });
                session.writer.send_bulk(&Msg::FileEnd { sha256: sha })?;
                Ok(())
            })();
            match result {
                Ok(()) => {
                    core.note(format!("Sent {name} to {peer}. Waiting for confirmation."));
                }
                Err(e) => {
                    *session.transfer_status.lock().unwrap() = None;
                    let _ = session.writer.send_bulk(&Msg::TransferCancel);
                    core.toast(format!("Could not send the file: {e}"));
                }
            }
        });
    }

    /// Send locally copied files so other computers can paste them into a folder.
    pub fn send_clip_files(self: &Arc<Self>, roots: Vec<PathBuf>) {
        let core = self.clone();
        std::thread::spawn(move || {
            // Walk each directory recursively without following symlinks.
            let mut files: Vec<(PathBuf, String, u64)> = vec![];
            let mut dirs_rel: Vec<String> = vec![];
            let mut root_names: Vec<String> = vec![];
            let mut total: u64 = 0;
            fn walk(
                p: &std::path::Path,
                rel: String,
                files: &mut Vec<(PathBuf, String, u64)>,
                dirs: &mut Vec<String>,
                total: &mut u64,
            ) {
                let Ok(meta) = std::fs::symlink_metadata(p) else {
                    return;
                };
                if meta.is_dir() {
                    dirs.push(rel.clone());
                    if let Ok(rd) = std::fs::read_dir(p) {
                        for e in rd.flatten() {
                            let name = e.file_name().to_string_lossy().to_string();
                            walk(&e.path(), format!("{rel}/{name}"), files, dirs, total);
                        }
                    }
                } else if meta.is_file() {
                    *total += meta.len();
                    files.push((p.to_path_buf(), rel, meta.len()));
                }
            }
            for r in &roots {
                let Some(name) = r.file_name().map(|n| n.to_string_lossy().to_string()) else {
                    continue;
                };
                root_names.push(name.clone());
                walk(r, name, &mut files, &mut dirs_rel, &mut total);
            }
            if root_names.is_empty() {
                return;
            }
            if total > CLIP_FILES_MAX_BYTES || files.len() > CLIP_FILES_MAX_COUNT {
                core.toast("Copied files exceed the clipboard limit. Use Send file instead.");
                return;
            }
            let batch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let summary = if root_names.len() == 1 {
                root_names[0].clone()
            } else {
                format!("{} items", root_names.len())
            };
            let mut sent_to = vec![];
            for id in core
                .connected_ids()
                .into_iter()
                .filter(|id| core.peer_clipboard(id))
            {
                let Some(session) = core.sessions.lock().unwrap().get(&id).cloned() else {
                    continue;
                };
                let _transfer = session.transfer.lock().unwrap();
                let result = (|| -> std::io::Result<()> {
                    ensure_sharing(&core, Some(&id))?;
                    session.writer.send_bulk(&Msg::ClipFilesStart {
                        batch,
                        roots: root_names.clone(),
                        dirs: dirs_rel.clone(),
                        count: files.len() as u32,
                        total,
                    })?;
                    let mut buf = vec![0u8; 60 * 1024];
                    for (path, rel, size) in &files {
                        ensure_sharing(&core, Some(&id))?;
                        let mut f = open_source(path)?;
                        session.writer.send_bulk(&Msg::FileStart {
                            name: rel.clone(),
                            size: *size,
                            clip: true,
                        })?;
                        let mut hasher = Sha256::new();
                        let mut sent = 0u64;
                        loop {
                            ensure_sharing(&core, Some(&id))?;
                            let n = std::io::Read::read(&mut f, &mut buf)?;
                            if n == 0 {
                                break;
                            }
                            if n as u64 > size.saturating_sub(sent) {
                                return Err(std::io::Error::other(
                                    "The file changed during transfer",
                                ));
                            }
                            hasher.update(&buf[..n]);
                            session.writer.send_raw(&buf[..n])?;
                            sent += n as u64;
                            *session.transfer_status.lock().unwrap() = Some(TransferStatus {
                                name: rel.clone(),
                                ratio: if *size == 0 {
                                    1.0
                                } else {
                                    sent as f32 / *size as f32
                                },
                                description: SENDING.into(),
                            });
                        }
                        if sent != *size {
                            return Err(std::io::Error::other("The file changed during transfer"));
                        }
                        let sha: String = hasher
                            .finalize()
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect();
                        session.writer.send_bulk(&Msg::FileEnd { sha256: sha })?;
                    }
                    session.writer.send_bulk(&Msg::ClipFilesEnd { batch })
                })();
                {
                    let mut status = session.transfer_status.lock().unwrap();
                    if status.as_ref().is_some_and(|s| s.description == SENDING) {
                        *status = None;
                    }
                }
                match result {
                    Ok(()) => sent_to.push(session.name.clone()),
                    Err(e) => {
                        let _ = session.writer.send_bulk(&Msg::TransferCancel);
                        core.note(format!(
                            "Could not send copied files to {}: {e}",
                            session.name
                        ));
                    }
                }
            }
            if !sent_to.is_empty() {
                *core.last_clip.lock().unwrap() = Some(ClipInfo {
                    kind: "file",
                    summary: summary.clone(),
                    from: core.my_name(),
                    at: Instant::now(),
                });
                core.note(format!(
                    "Copied files ({summary}) are ready to paste on {}",
                    sent_to.join(", ")
                ));
            }
        });
    }
}

#[derive(Clone, Debug)]
pub struct TransferStatus {
    pub name: String,
    pub ratio: f32,
    pub description: String,
}

impl Core {
    pub fn transfer_status(&self, peer_id: &str) -> Option<TransferStatus> {
        let session = self.sessions.lock().unwrap().get(peer_id).cloned()?;
        let status = session.transfer_status.lock().unwrap().clone();
        status
    }
}

impl Drop for IncomingFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
    }
}

#[derive(Default)]
pub(super) struct TransferReceiver {
    incoming: Option<IncomingFile>,
    batch: Option<ClipBatch>,
    rejected_batch: bool,
    discard: Option<(String, bool, u64, u64)>,
}

fn temp_file(dir: &std::path::Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..1000 {
        let path = dir.join(format!(
            ".limi-{}-{}.part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "No temporary filename available",
    ))
}

fn publish(part: &std::path::Path, dir: &std::path::Path, name: &str) -> std::io::Result<PathBuf> {
    let path = std::path::Path::new(name);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 1..10000 {
        let candidate = dir.join(if i == 1 {
            name.to_owned()
        } else {
            format!("{stem} ({i}){ext}")
        });
        match std::fs::hard_link(part, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "No filename available",
    ))
}

fn set_receiving(session: &Session, incoming: TransferStatus) {
    let mut status = session.transfer_status.lock().unwrap();
    if status.as_ref().is_none_or(|s| s.description == RECEIVING) {
        *status = Some(incoming);
    }
}

fn clear_receiving(session: &Session) {
    let mut status = session.transfer_status.lock().unwrap();
    if status.as_ref().is_some_and(|s| s.description == RECEIVING) {
        *status = None;
    }
}

fn prune_cache(current: &std::path::Path) {
    // Only remove completed directories marked by this process; incomplete transfers
    // and the newly installed clipboard remain untouched.
    static CACHE: std::sync::OnceLock<Mutex<Vec<PathBuf>>> = std::sync::OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
    cache.push(current.to_path_buf());
    while cache.len() > 4 {
        let old = cache.remove(0);
        let _ = std::fs::remove_dir_all(old);
    }
}

impl TransferReceiver {
    pub(super) fn raw(
        &mut self,
        core: &Core,
        session: &Session,
        data: &[u8],
    ) -> std::io::Result<()> {
        if self
            .incoming
            .as_ref()
            .is_some_and(|f| !core.active() || (f.clip && !core.peer_clipboard(&session.id)))
        {
            let f = self.incoming.take().unwrap();
            if f.clip {
                self.batch = None;
                self.rejected_batch = true;
            }
            self.discard = Some((f.name.clone(), f.clip, f.size, f.got));
            clear_receiving(session);
        }
        if let Some((_, _, size, got)) = self.discard.as_mut() {
            if data.len() as u64 > size.saturating_sub(*got) {
                return Err(std::io::Error::other("File exceeded its declared size"));
            }
            *got += data.len() as u64;
            return Ok(());
        }
        let Some(f) = self.incoming.as_mut() else {
            return Err(std::io::Error::other("Unexpected file data"));
        };
        if data.len() as u64 > f.size.saturating_sub(f.got) {
            self.incoming = None;
            return Err(std::io::Error::other("File exceeded its declared size"));
        }
        f.file.write_all(data)?;
        f.hasher.update(data);
        f.got += data.len() as u64;
        set_receiving(
            session,
            TransferStatus {
                name: f.name.clone(),
                ratio: if f.size == 0 {
                    1.0
                } else {
                    f.got as f32 / f.size as f32
                },
                description: RECEIVING.into(),
            },
        );
        Ok(())
    }

    pub(super) fn message(
        &mut self,
        core: &Core,
        session: &Session,
        msg: Msg,
        active: bool,
    ) -> std::io::Result<()> {
        match msg {
            Msg::ClipFilesStart {
                batch,
                roots,
                dirs,
                count,
                total,
            } => {
                if self.incoming.is_some()
                    || self.discard.is_some()
                    || self.batch.is_some()
                    || self.rejected_batch
                {
                    return Err(std::io::Error::other("Overlapping transfers"));
                }
                if total > CLIP_FILES_MAX_BYTES || count as usize > CLIP_FILES_MAX_COUNT {
                    return Err(std::io::Error::other(
                        "Clipboard files exceed the transfer limit",
                    ));
                }
                if !active || !core.peer_clipboard(&session.id) {
                    self.rejected_batch = true;
                    return Ok(());
                }
                std::fs::create_dir_all(&core.clipboard_cache)?;
                let dir = core.clipboard_cache.join(format!(
                    "{}-{}-{}",
                    batch,
                    std::process::id(),
                    session.id
                ));
                std::fs::create_dir(&dir)?;
                self.batch = Some(ClipBatch {
                    dir: dir.clone(),
                    roots,
                    count,
                    batch,
                    received: 0,
                    total,
                    bytes: 0,
                    keep: false,
                });
                for d in &dirs {
                    let rel = safe_rel(d).ok_or_else(|| std::io::Error::other("Invalid path"))?;
                    std::fs::create_dir_all(dir.join(rel))?;
                }
                if self
                    .batch
                    .as_ref()
                    .unwrap()
                    .roots
                    .iter()
                    .any(|r| safe_rel(r).is_none())
                {
                    return Err(std::io::Error::other("Invalid path"));
                }
            }
            Msg::ClipFilesEnd { batch } => {
                if self.incoming.is_some() || self.discard.is_some() {
                    return Err(std::io::Error::other("Incomplete file"));
                }
                if self.rejected_batch {
                    self.rejected_batch = false;
                    return Ok(());
                }
                if !active || !core.peer_clipboard(&session.id) {
                    self.batch = None;
                    return Ok(());
                }
                if let Some(mut b) = self.batch.take() {
                    if b.batch != batch || b.received != b.count || b.bytes != b.total {
                        return Err(std::io::Error::other("Incomplete clipboard transfer"));
                    }
                    let paths: Vec<PathBuf> = b
                        .roots
                        .iter()
                        .map(|r| b.dir.join(r))
                        .filter(|p| p.exists())
                        .collect();
                    if !paths.is_empty() {
                        let summary = if b.roots.len() == 1 {
                            b.roots[0].clone()
                        } else {
                            format!("{} items", b.roots.len())
                        };
                        let accepted = core
                            .clip_tx
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|tx| tx.try_send(ClipCmd::Files(paths)).is_ok());
                        if !accepted {
                            return Ok(());
                        }
                        b.keep = true;
                        prune_cache(&b.dir);
                        *core.last_clip.lock().unwrap() = Some(ClipInfo {
                            kind: "file",
                            summary,
                            from: session.name.clone(),
                            at: Instant::now(),
                        });
                        core.toast(format!(
                            "Clipboard files from {} are ready to paste.",
                            session.name
                        ));
                    }
                }
            }
            Msg::FileStart { name, size, clip } => {
                if self.incoming.is_some()
                    || self.discard.is_some()
                    || (!clip && (self.batch.is_some() || self.rejected_batch))
                {
                    return Err(std::io::Error::other("Overlapping transfers"));
                }
                if !active || (clip && (!core.peer_clipboard(&session.id) || self.rejected_batch)) {
                    if clip {
                        self.batch = None;
                        self.rejected_batch = true;
                    }
                    self.discard = Some((name, clip, size, 0));
                    return Ok(());
                }
                if clip {
                    let b = self
                        .batch
                        .as_mut()
                        .ok_or_else(|| std::io::Error::other("Missing clipboard transfer"))?;
                    if b.received >= b.count || size > b.total.saturating_sub(b.bytes) {
                        return Err(std::io::Error::other(
                            "Clipboard transfer exceeded its declared size",
                        ));
                    }
                    b.received += 1;
                    b.bytes += size;
                }
                let (dir, shown, dest) = if clip {
                    let b = self
                        .batch
                        .as_ref()
                        .ok_or_else(|| std::io::Error::other("Missing clipboard transfer"))?;
                    let rel =
                        safe_rel(&name).ok_or_else(|| std::io::Error::other("Invalid path"))?;
                    let dest = b.dir.join(rel);
                    let dir = dest
                        .parent()
                        .ok_or_else(|| std::io::Error::other("Invalid path"))?
                        .to_path_buf();
                    (dir, name, Some(dest))
                } else {
                    let safe = std::path::Path::new(&name)
                        .file_name()
                        .filter(|n| !n.is_empty())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "file".into());
                    (PathBuf::from(core.settings().downloads), safe, None)
                };
                std::fs::create_dir_all(&dir)?;
                let (part, file) = temp_file(&dir)?;
                set_receiving(
                    session,
                    TransferStatus {
                        name: shown.clone(),
                        ratio: 0.0,
                        description: RECEIVING.into(),
                    },
                );
                self.incoming = Some(IncomingFile {
                    name: shown,
                    dest,
                    clip,
                    part,
                    file,
                    size,
                    got: 0,
                    hasher: Sha256::new(),
                });
            }
            Msg::FileEnd { sha256 } => {
                if self
                    .incoming
                    .as_ref()
                    .is_some_and(|f| !active || (f.clip && !core.peer_clipboard(&session.id)))
                {
                    let f = self.incoming.take().unwrap();
                    if f.clip {
                        self.batch = None;
                        self.rejected_batch = true;
                    }
                    self.discard = Some((f.name.clone(), f.clip, f.size, f.got));
                    clear_receiving(session);
                }
                if let Some((name, clip, size, got)) = self.discard.take() {
                    if size != got {
                        return Err(std::io::Error::other("Incomplete file"));
                    }
                    let _ = session.writer.send(&Msg::FileAck {
                        name,
                        ok: false,
                        detail: "File transfers are disabled".into(),
                        clip,
                    });
                    return Ok(());
                }
                let f = self
                    .incoming
                    .take()
                    .ok_or_else(|| std::io::Error::other("Unexpected end of file"))?;
                let got_sha: String = f
                    .hasher
                    .clone()
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                let result = if f.got != f.size || got_sha != sha256 {
                    Err(std::io::Error::other(
                        "File size or SHA-256 digest does not match",
                    ))
                } else if let Some(dest) = &f.dest {
                    std::fs::hard_link(&f.part, dest).map(|()| dest.clone())
                } else {
                    publish(&f.part, f.part.parent().unwrap(), &f.name)
                };
                let detail = result
                    .as_ref()
                    .err()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let _ = session.writer.send(&Msg::FileAck {
                    name: f.name.clone(),
                    ok: result.is_ok(),
                    detail,
                    clip: f.clip,
                });
                if f.clip && result.is_err() {
                    self.batch = None;
                    self.rejected_batch = true;
                }
                if let Ok(dest) = result {
                    if !f.clip {
                        *core.last_clip.lock().unwrap() = Some(ClipInfo {
                            kind: "file",
                            summary: f.name.clone(),
                            from: session.name.clone(),
                            at: Instant::now(),
                        });
                        core.toast(format!(
                            "Received a file from {}: {}",
                            session.name,
                            dest.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                }
                clear_receiving(session);
            }
            Msg::TransferCancel => {
                *self = Self::default();
                clear_receiving(session);
            }
            Msg::FileAck {
                name,
                ok,
                detail,
                clip,
            } => {
                if ok && !clip {
                    core.toast(format!("Sent {name} to {}", session.name));
                } else if !ok {
                    core.toast(format!(
                        "Could not deliver {name} to {}: {detail}",
                        session.name
                    ));
                }
                let mut status = session.transfer_status.lock().unwrap();
                if !clip
                    && status.as_ref().is_some_and(|s| {
                        s.name == name && s.description == WAITING_FOR_CONFIRMATION
                    })
                {
                    *status = None;
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_never_overwrites_existing_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join("report.txt"), b"original").unwrap();
        let (part, mut file) = temp_file(dir).unwrap();
        file.write_all(b"new").unwrap();
        drop(file);
        let dest = publish(&part, dir, "report.txt").unwrap();
        assert_eq!(dest.file_name().unwrap(), "report (2).txt");
        assert_eq!(std::fs::read(dir.join("report.txt")).unwrap(), b"original");
        assert_eq!(std::fs::read(dest).unwrap(), b"new");
    }

    #[test]
    fn paths_cannot_escape_clipboard_directory() {
        assert!(safe_rel("folder/file.txt").is_some());
        assert!(safe_rel("../file.txt").is_none());
        assert!(safe_rel("/file.txt").is_none());
    }
}

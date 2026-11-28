//! Copiar e colar: olha a área de transferência a cada 500 ms e manda o que mudou aos
//! dispositivos ligados; põe aqui o que chega deles.

use crate::config::b64;
use crate::core::{ClipCmd, ClipInfo, Core};
use crate::proto::{Msg, MESSAGE_MAX};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const POLL_MS: u64 = 500;

fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub fn start(core: Arc<Core>) {
    let (tx, rx) = crossbeam_channel::bounded::<ClipCmd>(8);
    *core.clip_tx.lock().unwrap() = Some(tx);
    std::thread::spawn(move || {
        let mut clip = match arboard::Clipboard::new() {
            Ok(c) => c,
            Err(e) => {
                core.note(format!("área de transferência indisponível: {e}"));
                return;
            }
        };
        let mut last_text: Option<[u8; 32]> = clip.get_text().ok().map(|t| digest(t.as_bytes()));
        let mut last_image: Option<[u8; 32]> = clip.get_image().ok().map(|i| digest(&i.bytes));
        let files_digest = |files: &[std::path::PathBuf]| {
            digest(
                files
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
                    .as_bytes(),
            )
        };
        let mut last_files: Option<[u8; 32]> = clip
            .get()
            .file_list()
            .ok()
            .filter(|f| !f.is_empty())
            .map(|f| files_digest(&f));
        loop {
            // O que chegou dos outros.
            while let Ok(cmd) = rx.recv_timeout(Duration::from_millis(POLL_MS)) {
                match cmd {
                    ClipCmd::SetFiles(paths) => {
                        last_files = Some(files_digest(&paths));
                        if let Err(e) = clip.set().file_list(&paths) {
                            core.note(format!(
                                "não consegui pôr os arquivos na área de transferência: {e}"
                            ));
                        }
                        // O texto que o sistema mostra junto (os caminhos) não volta para o outro.
                        last_text = clip.get_text().ok().map(|t| digest(t.as_bytes()));
                    }
                    ClipCmd::SetText(t) => {
                        last_text = Some(digest(t.as_bytes()));
                        if let Err(e) = clip.set_text(t) {
                            core.note(format!(
                                "não consegui pôr na área de transferência o que chegou: {e}"
                            ));
                        }
                    }
                    ClipCmd::SetImage(w, h, bytes) => {
                        last_image = Some(digest(&bytes));
                        let img = arboard::ImageData {
                            width: w as usize,
                            height: h as usize,
                            bytes: bytes.into(),
                        };
                        if let Err(e) = clip.set_image(img) {
                            core.note(format!(
                                "não consegui pôr a imagem na área de transferência: {e}"
                            ));
                        }
                    }
                }
            }
            let s = core.settings();
            if s.paused
                || !core
                    .connected_ids()
                    .iter()
                    .any(|id| core.peer_clipboard(id))
            {
                continue;
            }
            // Arquivos copiados no gerenciador de arquivos (vêm antes do texto, que traz só os caminhos).
            if let Ok(files) = clip.get().file_list() {
                if !files.is_empty() {
                    let d = files_digest(&files);
                    if Some(d) != last_files {
                        last_files = Some(d);
                        last_text = clip.get_text().ok().map(|t| digest(t.as_bytes()));
                        core.send_clip_files(files);
                    }
                    continue;
                }
            }
            if let Ok(text) = clip.get_text() {
                let d = digest(text.as_bytes());
                if Some(d) != last_text && !text.is_empty() {
                    last_text = Some(d);
                    if text.len() > MESSAGE_MAX - 1024 {
                        core.note("texto copiado grande demais para sincronizar; ignorado");
                    } else {
                        let summary: String = text.chars().take(80).collect();
                        let n = core.broadcast(&Msg::ClipText { text });
                        if n > 0 {
                            *core.last_clip.lock().unwrap() = Some(ClipInfo {
                                kind: "text",
                                summary,
                                from: core.my_name(),
                                at: Instant::now(),
                            });
                            core.note(format!(
                                "área de transferência enviada a {n} dispositivo(s)"
                            ));
                        }
                    }
                    continue;
                }
            }
            if let Ok(img) = clip.get_image() {
                let d = digest(&img.bytes);
                if Some(d) != last_image {
                    last_image = Some(d);
                    let (w, h) = (img.width as u32, img.height as u32);
                    if let Some(buf) = image::RgbaImage::from_raw(w, h, img.bytes.into_owned()) {
                        let mut png = Vec::new();
                        if image::DynamicImage::ImageRgba8(buf)
                            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                            .is_ok()
                        {
                            let encoded = b64(&png);
                            if encoded.len() > MESSAGE_MAX - 1024 {
                                core.note(
                                    "imagem copiada grande demais para sincronizar; ignorada",
                                );
                            } else if core.broadcast(&Msg::ClipImage { w, h, png: encoded }) > 0 {
                                *core.last_clip.lock().unwrap() = Some(ClipInfo {
                                    kind: "image",
                                    summary: format!("Imagem {w} × {h}"),
                                    from: core.my_name(),
                                    at: Instant::now(),
                                });
                            }
                        }
                    }
                }
            }
        }
    });
}

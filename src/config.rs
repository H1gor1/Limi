//! Identidade deste computador, ajustes e dispositivos pareados, guardados em
//! ~/.config/limi/config.json.

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// Um monitor: x, y, largura, altura (pixels da área de trabalho, origem no canto do conjunto).
pub type Mon = [i32; 4];

pub const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn opposite(self) -> Edge {
        match self {
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub edge: Edge,
    /// Posição ao longo da borda, 0..1.
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PassMode {
    Push,
    Touch,
    Ctrl,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub input: bool,
    pub clipboard: bool,
    pub paused: bool,
    pub mode: PassMode,
    pub corners: bool,
    pub mouse_speed: f32,
    /// Tamanho da área de tela deste computador (0 = detectar).
    pub screen_w: u32,
    pub screen_h: u32,
    pub downloads: String,
    /// Tocar aqui o som dos outros computadores.
    pub audio_listen: bool,
    pub audio_peer: Option<String>,
    pub clipboard_peers: std::collections::HashMap<String, bool>,
    pub audio_volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            input: true,
            clipboard: true,
            paused: false,
            mode: PassMode::Push,
            corners: true,
            mouse_speed: 1.0,
            screen_w: 0,
            screen_h: 0,
            downloads: String::new(),
            audio_listen: false,
            audio_peer: None,
            clipboard_peers: std::collections::HashMap::new(),
            audio_volume: 1.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerRecord {
    pub id: String,
    pub name: String,
    pub public_key: String,
    #[serde(default)]
    pub placement: Option<Placement>,
    #[serde(default)]
    pub placement_revision: u64,
    #[serde(default)]
    pub last_addr: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    pub private_key: String,
    pub public_key: String,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub peers: Vec<PeerRecord>,
    #[serde(skip)]
    path: PathBuf,
}

pub fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}
pub fn unb64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .unwrap_or_default()
}

/// Identificador curto de um dispositivo: os 8 primeiros bytes do SHA-256 da chave pública.
pub fn id_from_key(public_key: &[u8]) -> String {
    let h = Sha256::digest(public_key);
    h[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var("LIMI_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::config_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("limi")
        });
    let _ = std::fs::create_dir_all(&base);
    base
}

pub fn default_downloads() -> String {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
        .to_string_lossy()
        .to_string()
}

fn host_name() -> String {
    let n = gethostname::gethostname().to_string_lossy().to_string();
    let n = n.split('.').next().unwrap_or("").to_string();
    if n.is_empty() || n == "localhost" {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .map(|u| format!("Computador de {u}"))
            .unwrap_or_else(|_| "Este computador".into())
    } else {
        n
    }
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("config.json")
    }

    pub fn load_or_create() -> Config {
        Self::load_or_create_at(Self::path())
    }

    /// Each instance keeps its own destination, independent of later environment changes.
    pub fn load_or_create_at(path: PathBuf) -> Config {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut c: Config = serde_json::from_str(&text)
                    .unwrap_or_else(|e| panic!("configuração inválida em {}: {e}", path.display()));
                c.path = path;
                if c.settings.downloads.is_empty() {
                    c.settings.downloads = default_downloads();
                }
                c.settings.screen_w = c.settings.screen_w.min(32768);
                c.settings.screen_h = c.settings.screen_h.min(32768);
                return c;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("não foi possível ler {}: {e}", path.display()),
        }
        let builder = snow::Builder::new(NOISE_PARAMS.parse().unwrap());
        let kp = builder.generate_keypair().expect("gerar chave");
        let mut settings = Settings::default();
        settings.downloads = default_downloads();
        let c = Config {
            name: host_name(),
            private_key: b64(&kp.private),
            public_key: b64(&kp.public),
            settings,
            peers: vec![],
            path,
        };
        c.save();
        c
    }

    pub fn save(&self) {
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let result = (|| -> std::io::Result<()> {
            let parent = self
                .path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            std::fs::create_dir_all(parent)?;
            let text = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
            let (tmp, mut file) = loop {
                let tmp = parent.join(format!(".limi-config-{:016x}.tmp", rand::random::<u64>()));
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                options.mode(0o600);
                match options.open(&tmp) {
                    Ok(file) => break (tmp, file),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            };
            let result = file
                .write_all(&text)
                .and_then(|_| file.sync_all())
                .and_then(|_| std::fs::rename(&tmp, &self.path));
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            result
        })();
        if let Err(e) = result {
            eprintln!(
                "[limi] não foi possível salvar {}: {e}",
                self.path.display()
            );
        }
    }

    pub fn id(&self) -> String {
        id_from_key(&unb64(&self.public_key))
    }

    pub fn peer(&self, id: &str) -> Option<&PeerRecord> {
        self.peers.iter().find(|p| p.id == id)
    }
}

//! Mensagens trocadas entre os computadores e o canal criptografado (Noise XX) que as leva.
//!
//! Quadro decifrado: [tipo, continua, dados...]. tipo 1 = mensagem JSON, 2 = bytes crus
//! (pedaços de arquivo). Mensagens maiores que um quadro Noise (65535 bytes) vão em
//! fragmentos; a mensagem remontada tem no máximo 8 MiB.

use crate::config::Edge;
use crossbeam_channel::{bounded, select_biased, Receiver, Sender};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

pub const PROLOGUE: &[u8] = b"limi/1";
pub const NOISE_MAX: usize = 65535;
pub const TAG_LEN: usize = 16;
pub const FRAGMENT_DATA: usize = NOISE_MAX - TAG_LEN - 2;
pub const MESSAGE_MAX: usize = 0x80_0000; // 8 MiB
pub const KIND_MSG: u8 = 1;
pub const KIND_RAW: u8 = 2;
/// Som: PCM s16le, 48 kHz, estéreo, em pedaços de 20 ms.
pub const KIND_AUDIO: u8 = 3;
const KIND_BULK_MSG: u8 = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Msg {
    Hello {
        id: String,
        name: String,
        purpose: String,
        port: u16,
    },
    PairConfirm {
        ok: bool,
    },
    Screen {
        w: u32,
        h: u32,
        #[serde(default)]
        monitors: Vec<crate::config::Mon>,
    },
    Ping,
    InputReady {
        ready: bool,
    },
    InputRejected,
    /// O ponteiro entrou nesta tela (x, y em fração 0..1 da tela de quem recebe).
    Enter {
        x: f32,
        y: f32,
    },
    Move {
        x: f32,
        y: f32,
    },
    Leave,
    Button {
        button: u16,
        down: bool,
    },
    Scroll {
        dx: i32,
        dy: i32,
    },
    Key {
        code: u16,
        down: bool,
    },
    ClipText {
        text: String,
    },
    ClipImage {
        w: u32,
        h: u32,
        png: String,
    },
    /// `name` pode ter pastas ("fotos/a.jpg") quando vem da área de transferência (`clip`).
    FileStart {
        name: String,
        size: u64,
        #[serde(default)]
        clip: bool,
    },
    FileEnd {
        sha256: String,
    },
    TransferCancel,
    FileAck {
        name: String,
        ok: bool,
        detail: String,
        #[serde(default)]
        clip: bool,
    },
    /// Arquivos copiados: chegam numa pasta temporária e ficam prontos para colar.
    ClipFilesStart {
        batch: u64,
        roots: Vec<String>,
        dirs: Vec<String>,
        count: u32,
        total: u64,
    },
    ClipFilesEnd {
        batch: u64,
    },
    /// Quem mandou ficou deste lado da tela de quem recebe.
    Arrange {
        side: Edge,
        offset: f32,
        revision: u64,
    },
    /// Quem manda quer (ou não quer mais) tocar o som dos outros.
    AudioListen {
        on: bool,
    },
    AudioStart {
        rate: u32,
        channels: u16,
    },
    AudioBye,
    Bye,
}

pub enum Incoming {
    Msg(Msg),
    Raw(Vec<u8>),
    Audio(Vec<u8>),
}

fn read_exact_frame(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    stream.read_exact(&mut len)?;
    let n = u16::from_be_bytes(len) as usize;
    let mut buf = vec![0u8; n];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

fn write_frame(stream: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    let mut out = Vec::with_capacity(data.len() + 2);
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
    stream.write_all(&out)
}

fn err<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

pub struct Handshaken {
    pub stream: TcpStream,
    pub transport: snow::StatelessTransportState,
    pub remote_key: Vec<u8>,
    pub hash: Vec<u8>,
}

/// Faz o handshake Noise XX. Quem liga é o iniciador.
pub fn handshake(
    mut stream: TcpStream,
    private_key: &[u8],
    initiator: bool,
) -> io::Result<Handshaken> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let builder = snow::Builder::new(crate::config::NOISE_PARAMS.parse().map_err(err)?)
        .local_private_key(private_key)
        .map_err(err)?
        .prologue(PROLOGUE)
        .map_err(err)?;
    let mut hs = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(err)?;
    let mut buf = vec![0u8; NOISE_MAX];
    let mut payload = vec![0u8; NOISE_MAX];
    if initiator {
        let n = hs.write_message(&[], &mut buf).map_err(err)?; // -> e
        write_frame(&mut stream, &buf[..n])?;
        let m = read_exact_frame(&mut stream)?; // <- e, ee, s, es
        hs.read_message(&m, &mut payload).map_err(err)?;
        let n = hs.write_message(&[], &mut buf).map_err(err)?; // -> s, se
        write_frame(&mut stream, &buf[..n])?;
    } else {
        let m = read_exact_frame(&mut stream)?;
        hs.read_message(&m, &mut payload).map_err(err)?;
        let n = hs.write_message(&[], &mut buf).map_err(err)?;
        write_frame(&mut stream, &buf[..n])?;
        let m = read_exact_frame(&mut stream)?;
        hs.read_message(&m, &mut payload).map_err(err)?;
    }
    let remote_key = hs
        .get_remote_static()
        .map(|k| k.to_vec())
        .ok_or_else(|| err("handshake sem chave remota"))?;
    let hash = hs.get_handshake_hash().to_vec();
    let transport = hs.into_stateless_transport_mode().map_err(err)?;
    stream.set_read_timeout(None)?;
    Ok(Handshaken {
        stream,
        transport,
        remote_key,
        hash,
    })
}

/// Código de 6 dígitos que os dois lados mostram no pareamento (do hash do handshake).
pub fn pair_code(hash: &[u8]) -> String {
    let v = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]) % 1_000_000;
    format!("{v:06}")
}

/// Cada conexão tem um leitor e um ator de escrita, com contadores Noise por direção.
pub struct Writer {
    socket: TcpStream,
    commands: Sender<Packet>,
    bulk: Sender<Packet>,
    #[cfg(target_os = "linux")]
    audio: Sender<Packet>,
}

struct Packet {
    kind: u8,
    bytes: Vec<u8>,
    written: Option<Sender<io::Result<()>>>,
}

pub struct Reader {
    stream: TcpStream,
    transport: Arc<snow::StatelessTransportState>,
    nonce: u64,
    encrypted: Vec<u8>,
    plain: Vec<u8>,
    bulk: Vec<u8>,
}

pub fn split(h: Handshaken) -> io::Result<(Writer, Reader)> {
    let transport = Arc::new(h.transport);
    let reader = Reader {
        stream: h.stream.try_clone()?,
        transport: Arc::clone(&transport),
        nonce: 0,
        encrypted: vec![0; NOISE_MAX],
        plain: vec![0; NOISE_MAX],
        bulk: Vec::new(),
    };
    let (commands, command_rx) = bounded(128);
    let (bulk, bulk_rx) = bounded(2);
    #[cfg(target_os = "linux")]
    let (audio, audio_rx) = bounded(3);
    #[cfg(not(target_os = "linux"))]
    let audio_rx = crossbeam_channel::never();
    let writer = Writer {
        socket: h.stream.try_clone()?,
        commands,
        bulk,
        #[cfg(target_os = "linux")]
        audio,
    };
    std::thread::Builder::new()
        .name("limi-rede".into())
        .spawn(move || {
            write_loop(h.stream, &transport, &command_rx, &bulk_rx, &audio_rx);
        })?;
    Ok((writer, reader))
}

fn write_loop(
    mut stream: TcpStream,
    transport: &snow::StatelessTransportState,
    commands: &Receiver<Packet>,
    bulk: &Receiver<Packet>,
    audio: &Receiver<Packet>,
) {
    let mut plain = Vec::with_capacity(NOISE_MAX);
    let mut wire = vec![0; NOISE_MAX + 2];
    let mut nonce = 0;
    let mut bulk_pending = None;
    loop {
        let priority = commands.try_recv().or_else(|_| audio.try_recv()).ok();
        let next = priority
            .map(|packet| (packet, 0))
            .or_else(|| bulk_pending.take())
            .or_else(|| {
                let packet = select_biased! {
                    recv(commands) -> item => item,
                    recv(audio) -> item => item,
                    recv(bulk) -> item => item,
                };
                packet.ok().map(|packet| (packet, 0))
            });
        let Some((packet, start)) = next else { break };
        let end = (start + FRAGMENT_DATA).min(packet.bytes.len());
        let more = end < packet.bytes.len();
        let result = (|| {
            plain.clear();
            plain.extend_from_slice(&[packet.kind, u8::from(more)]);
            plain.extend_from_slice(&packet.bytes[start..end]);
            let n = transport
                .write_message(nonce, &plain, &mut wire[2..])
                .map_err(err)?;
            nonce += 1;
            wire[..2].copy_from_slice(&(n as u16).to_be_bytes());
            stream.write_all(&wire[..n + 2])
        })();
        if more && result.is_ok() {
            bulk_pending = Some((packet, end));
            continue;
        }
        let failed = result.is_err();
        if let Some(tx) = packet.written {
            let _ = tx.send(result);
        }
        if failed {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

impl Writer {
    fn message(msg: &Msg) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(msg).map_err(err)?;
        if bytes.len() > MESSAGE_MAX {
            return Err(err("mensagem grande demais"));
        }
        Ok(bytes)
    }

    pub fn send(&self, msg: &Msg) -> io::Result<()> {
        if matches!(msg, Msg::ClipText { .. } | Msg::ClipImage { .. }) {
            return self.send_bulk(msg);
        }
        let bytes = Self::message(msg)?;
        if bytes.len() > FRAGMENT_DATA {
            return Err(err("comando grande demais"));
        }
        let packet = Packet {
            kind: KIND_MSG,
            bytes,
            written: None,
        };
        match self.commands.try_send(packet) {
            Ok(()) => Ok(()),
            Err(crossbeam_channel::TrySendError::Full(_)) if matches!(msg, Msg::Move { .. }) => {
                Ok(())
            }
            Err(_) => {
                self.shutdown();
                Err(err("fila de comandos da conexão indisponível"))
            }
        }
    }

    fn flush(&self, queue: &Sender<Packet>, kind: u8, bytes: Vec<u8>) -> io::Result<()> {
        let (tx, rx) = bounded(1);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let result = queue
            .send_deadline(
                Packet {
                    kind,
                    bytes,
                    written: Some(tx),
                },
                deadline,
            )
            .map_err(err)
            .and_then(|()| rx.recv_deadline(deadline).map_err(err)?);
        if result.is_err() {
            self.shutdown();
        }
        result
    }

    pub fn send_confirm(&self, msg: &Msg) -> io::Result<()> {
        let bytes = Self::message(msg)?;
        if bytes.len() > FRAGMENT_DATA {
            return Err(err("comando grande demais"));
        }
        self.flush(&self.commands, KIND_MSG, bytes)
    }

    pub fn send_bulk(&self, msg: &Msg) -> io::Result<()> {
        self.flush(&self.bulk, KIND_BULK_MSG, Self::message(msg)?)
    }

    #[cfg(target_os = "linux")]
    pub fn send_audio(&self, data: &[u8]) -> io::Result<()> {
        self.audio
            .try_send(Packet {
                kind: KIND_AUDIO,
                bytes: data.to_vec(),
                written: None,
            })
            .map_err(err)
    }

    pub fn send_raw(&self, data: &[u8]) -> io::Result<()> {
        self.flush(&self.bulk, KIND_RAW, data.to_vec())
    }

    pub fn shutdown(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

impl Reader {
    pub fn set_timeout(&self, duration: Option<Duration>) {
        let _ = self.stream.set_read_timeout(duration);
    }

    pub fn recv(&mut self) -> io::Result<Incoming> {
        loop {
            let mut length = [0; 2];
            self.stream.read_exact(&mut length)?;
            let length = u16::from_be_bytes(length) as usize;
            if length < TAG_LEN + 2 {
                return Err(err("quadro curto demais"));
            }
            self.stream.read_exact(&mut self.encrypted[..length])?;
            let n = self
                .transport
                .read_message(self.nonce, &self.encrypted[..length], &mut self.plain)
                .map_err(err)?;
            self.nonce += 1;
            let (kind, more) = (self.plain[0], self.plain[1]);
            let data = &self.plain[2..n];
            if kind == KIND_BULK_MSG {
                if more > 1
                    || (more == 1 && data.len() != FRAGMENT_DATA)
                    || self.bulk.len() + data.len() > MESSAGE_MAX
                {
                    return Err(err("fragmento inválido"));
                }
                self.bulk.extend_from_slice(data);
                if more == 1 {
                    continue;
                }
                let message = serde_json::from_slice(&self.bulk)
                    .map(Incoming::Msg)
                    .map_err(err);
                self.bulk.clear();
                return message;
            }
            if more != 0 {
                return Err(err("fragmento inesperado"));
            }
            return match kind {
                KIND_MSG => serde_json::from_slice(data).map(Incoming::Msg).map_err(err),
                KIND_RAW => Ok(Incoming::Raw(data.to_vec())),
                KIND_AUDIO if data.len() == crate::audio::CHUNK_BYTES => {
                    Ok(Incoming::Audio(data.to_vec()))
                }
                _ => Err(err("tipo ou tamanho do quadro inválido")),
            };
        }
    }
}

//! Som: o computador que tem o fone ou as caixas liga "Tocar aqui o som dos outros"; os outros
//! gravam o que estão tocando (o "monitor" da saída de som, pelo PulseAudio ou PipeWire) e mandam
//! em pedaços de 20 ms pelo canal criptografado. Quem recebe toca com pouco atraso: se a rede
//! juntou pedaços, os mais velhos são descartados para o som não ficar para trás.

use crate::core::Core;
use crate::proto::Msg;
use crossbeam_channel::Receiver;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;
pub const CHUNK_MS: u32 = 20;
pub const CHUNK_BYTES: usize =
    (RATE as usize) * (CHANNELS as usize) * 2 * (CHUNK_MS as usize) / 1000;
/// Mais que isso esperando para tocar (6 pedaços = 120 ms) e os mais velhos são descartados.
pub const MAX_BACKLOG: usize = 6;
/// Atraso pedido ao servidor de som ao tocar.
pub const PLAY_LATENCY_MS: u32 = 60;

fn spawn_capture() -> Option<Child> {
    let tries: [(&str, Vec<String>); 2] = [
        (
            "parec",
            vec![
                "-d".into(),
                "@DEFAULT_MONITOR@".into(),
                "--format=s16le".into(),
                format!("--rate={RATE}"),
                format!("--channels={CHANNELS}"),
                "--latency-msec=20".into(),
                "--client-name=Limi".into(),
            ],
        ),
        (
            "pw-record",
            vec![
                "-P".into(),
                "stream.capture.sink=true".into(),
                "--format".into(),
                "s16".into(),
                "--rate".into(),
                RATE.to_string(),
                "--channels".into(),
                CHANNELS.to_string(),
                "-".into(),
            ],
        ),
    ];
    for (prog, args) in tries {
        if let Ok(c) = Command::new(prog)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            return Some(c);
        }
    }
    None
}

fn spawn_player() -> Option<(Child, ChildStdin)> {
    let tries: [(&str, Vec<String>); 2] = [
        (
            "pacat",
            vec![
                "--playback".into(),
                "--format=s16le".into(),
                format!("--rate={RATE}"),
                format!("--channels={CHANNELS}"),
                format!("--latency-msec={PLAY_LATENCY_MS}"),
                "--client-name=Limi".into(),
                "--stream-name=Som do outro computador".into(),
            ],
        ),
        (
            "pw-play",
            vec![
                "--format".into(),
                "s16".into(),
                "--rate".into(),
                RATE.to_string(),
                "--channels".into(),
                CHANNELS.to_string(),
                "--latency".into(),
                format!("{PLAY_LATENCY_MS}ms"),
                "-".into(),
            ],
        ),
    ];
    for (prog, args) in tries {
        if let Ok(mut c) = Command::new(prog)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(stdin) = c.stdin.take() {
                let fd = stdin.as_raw_fd();
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                if flags >= 0
                    && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0
                {
                    return Some((c, stdin));
                }
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    None
}

fn stop(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

pub fn start(core: Arc<Core>) -> Vec<std::thread::JoinHandle<()>> {
    let (tx, rx) = crossbeam_channel::bounded::<Vec<u8>>(MAX_BACKLOG);
    *core.audio_tx.lock().unwrap() = Some(tx);
    let playback = {
        let core = core.clone();
        std::thread::spawn(move || player_loop(core, rx))
    };
    let capture = std::thread::spawn(move || capture_loop(core));
    vec![playback, capture]
}

fn player_loop(core: Arc<Core>, rx: Receiver<Vec<u8>>) {
    let mut player: Option<(Child, ChildStdin)> = None;
    let mut last_fail = Instant::now() - Duration::from_secs(10);
    while !core.stopping() {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(mut chunk) => {
                // Atrasou? Pula para o mais recente.
                while rx.len() >= MAX_BACKLOG / 2 {
                    if let Ok(c) = rx.try_recv() {
                        chunk = c;
                    }
                }
                let s = core.settings();
                if !s.audio_listen || s.paused {
                    if let Some((mut c, _)) = player.take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                    continue;
                }
                if player.is_none() && last_fail.elapsed() > Duration::from_secs(3) {
                    player = spawn_player();
                    if player.is_none() {
                        last_fail = Instant::now();
                        core.note("som: não encontrei pacat nem pw-play para tocar o som");
                    }
                }
                let Some((_, stdin)) = player.as_mut() else {
                    continue;
                };
                let vol = s.audio_volume.clamp(0.0, 1.5);
                if (vol - 1.0).abs() > 0.001 {
                    for frame in chunk.chunks_exact_mut(2) {
                        let v = i16::from_le_bytes([frame[0], frame[1]]) as f32 * vol;
                        let v = v.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                        frame.copy_from_slice(&v.to_le_bytes());
                    }
                }
                if let Err(error) = stdin.write_all(&chunk) {
                    if error.kind() != std::io::ErrorKind::WouldBlock {
                        if let Some((mut child, _)) = player.take() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                // Sem som chegando: fecha o tocador (abre de novo quando voltar).
                if let Some((mut c, _)) = player.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            Err(_) => break,
        }
    }
    if let Some((mut child, _)) = player {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn capture_loop(core: Arc<Core>) {
    let mut cap: Option<Child> = None;
    let mut last_fail = Instant::now() - Duration::from_secs(10);
    let mut sending_to: Vec<String> = vec![];
    while !core.stopping() {
        std::thread::sleep(Duration::from_millis(250));
        let paused = core.settings().paused;
        let targets = if paused { vec![] } else { core.audio_targets() };
        // A gravação terminou sozinha?
        if let Some(c) = cap.as_mut() {
            if let Ok(Some(_)) = c.try_wait() {
                cap = None;
                last_fail = Instant::now();
            }
        }
        if !targets.is_empty() && cap.is_none() && last_fail.elapsed() > Duration::from_secs(3) {
            match spawn_capture() {
                Some(mut c) => {
                    let mut out = c.stdout.take().unwrap();
                    cap = Some(c);
                    for t in &targets {
                        core.send(
                            t,
                            &Msg::AudioStart {
                                rate: RATE,
                                channels: CHANNELS,
                            },
                        );
                    }
                    let core2 = core.clone();
                    std::thread::spawn(move || {
                        let mut buf = vec![0u8; CHUNK_BYTES];
                        while out.read_exact(&mut buf).is_ok() {
                            let targets = core2.audio_targets();
                            if targets.is_empty() {
                                break;
                            }
                            for t in targets {
                                core2.send_audio(&t, &buf);
                            }
                        }
                    });
                    core.note("som: mandando o som deste computador");
                }
                None => {
                    last_fail = Instant::now();
                    core.note(
                        "som: não encontrei parec nem pw-record para gravar o som deste computador",
                    );
                }
            }
        }
        if targets.is_empty() && cap.is_some() {
            stop(&mut cap);
            for t in &sending_to {
                core.send(t, &Msg::AudioBye);
            }
        }
        sending_to = if cap.is_some() { targets } else { vec![] };
        *core.audio_to.lock().unwrap() = sending_to.iter().map(|t| core.peer_name(t)).collect();
    }
    stop(&mut cap);
}

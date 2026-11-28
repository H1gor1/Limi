use super::platform::{Capture, Player};
use super::{Chunk, CHANNELS, CHUNK_BYTES, MAX_BACKLOG, RATE};
use crate::core::Core;
use crate::proto::Msg;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(3);
const PLAYBACK_IDLE: Duration = Duration::from_millis(500);
const CHECK_TARGETS: Duration = Duration::from_millis(100);
const POLL_CAPTURE: Duration = Duration::from_millis(5);

pub fn start(core: Arc<Core>) -> Vec<JoinHandle<()>> {
    let (tx, rx) = crossbeam_channel::bounded(MAX_BACKLOG);
    *core.audio_tx.lock().unwrap() = Some(tx);
    let playback_core = core.clone();
    let playback = thread::spawn(move || player_loop(playback_core, rx));
    let capture = thread::spawn(move || capture_loop(core));
    vec![playback, capture]
}

fn player_loop(core: Arc<Core>, rx: Receiver<Vec<u8>>) {
    let mut player = None;
    let mut retry_at = Instant::now();
    let mut last_chunk = Instant::now();
    while !core.stopping() {
        let timeout = if player.is_some() {
            Duration::from_millis(50)
        } else {
            PLAYBACK_IDLE
        };
        let received = rx.recv_timeout(timeout);
        let settings = core.settings();
        if settings.paused || !settings.audio_listen || last_chunk.elapsed() >= PLAYBACK_IDLE {
            player = None;
        }
        let mut data = match received {
            Ok(data) if !settings.paused && settings.audio_listen => data,
            Ok(_) | Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Skip older chunks when playback falls behind.
        while rx.len() >= MAX_BACKLOG / 2 {
            match rx.try_recv() {
                Ok(next) => data = next,
                Err(_) => break,
            }
        }
        let Ok(chunk) = <&mut Chunk>::try_from(data.as_mut_slice()) else {
            continue;
        };
        last_chunk = Instant::now();
        if player.is_none() && last_chunk >= retry_at {
            match Player::open() {
                Ok(opened) => player = Some(opened),
                Err(error) => {
                    core.note(format!("audio: {error}"));
                    retry_at = Instant::now() + RETRY;
                }
            }
        }
        if let Some(opened) = player.as_mut() {
            apply_volume(chunk, settings.audio_volume);
            if let Err(error) = opened.write(chunk) {
                player = None;
                core.note(format!("audio: {error}"));
                retry_at = Instant::now() + RETRY;
            }
        }
    }
}

fn apply_volume(chunk: &mut Chunk, volume: f32) {
    let volume = volume.clamp(0.0, 1.5);
    if (volume - 1.0).abs() > 0.001 {
        for sample in chunk.chunks_exact_mut(2) {
            let scaled = i16::from_le_bytes([sample[0], sample[1]]) as f32 * volume;
            let scaled = scaled.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            sample.copy_from_slice(&scaled.to_le_bytes());
        }
    }
}

fn capture_loop(core: Arc<Core>) {
    let mut capture = None;
    let mut retry_at = Instant::now();
    let mut check_at = Instant::now();
    let mut sending_to = Vec::new();
    let mut chunk = [0; CHUNK_BYTES];
    while !core.stopping() {
        if Instant::now() >= check_at {
            let targets = if core.settings().paused {
                Vec::new()
            } else {
                core.audio_targets()
            };
            if targets.is_empty() {
                capture = None;
            } else if capture.is_none() && Instant::now() >= retry_at {
                match Capture::open() {
                    Ok(opened) => {
                        capture = Some(opened);
                        core.note("audio: streaming this computer's audio");
                    }
                    Err(error) => {
                        core.note(format!("audio: {error}"));
                        retry_at = Instant::now() + RETRY;
                    }
                }
            }
            update_targets(
                &core,
                &mut sending_to,
                if capture.is_some() {
                    targets
                } else {
                    Vec::new()
                },
            );
            check_at = Instant::now() + CHECK_TARGETS;
        }
        let Some(opened) = capture.as_mut() else {
            thread::sleep(CHECK_TARGETS);
            continue;
        };
        match opened.read(&mut chunk) {
            Ok(true) => {
                for id in &sending_to {
                    core.send_audio(id, &chunk);
                }
            }
            Ok(false) => thread::sleep(POLL_CAPTURE),
            Err(error) => {
                capture = None;
                update_targets(&core, &mut sending_to, Vec::new());
                core.note(format!("audio: {error}"));
                retry_at = Instant::now() + RETRY;
            }
        }
    }
    update_targets(&core, &mut sending_to, Vec::new());
}

fn update_targets(core: &Core, sending_to: &mut Vec<String>, mut targets: Vec<String>) {
    targets.sort_unstable();
    if *sending_to == targets {
        return;
    }
    for id in sending_to.iter().filter(|id| !targets.contains(id)) {
        core.send(id, &Msg::AudioBye);
    }
    for id in targets.iter().filter(|id| !sending_to.contains(id)) {
        core.send(
            id,
            &Msg::AudioStart {
                rate: RATE,
                channels: CHANNELS,
            },
        );
    }
    *core.audio_to.lock().unwrap() = targets.iter().map(|id| core.peer_name(id)).collect();
    *sending_to = targets;
}

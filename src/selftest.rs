//! Headless smoke test for encrypted pairing, input focus, screen layout, and transfers
//! between two cores running in one process over loopback.

use crate::config::{Config, Edge, Placement};
use crate::core::{ClipCmd, Core, PairStep};
use crate::proto::Msg;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() {
            println!("ok: {what} ({} ms)", t.elapsed().as_millis());
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("FAILED: {what}");
    false
}

fn make(dir: &std::path::Path, name: &str) -> Arc<Core> {
    let home = dir.join(name);
    let mut cfg = Config::load_or_create_at(home.join("config.json"));
    cfg.name = name.into();
    cfg.settings.downloads = dir
        .join(format!("{name}-downloads"))
        .to_string_lossy()
        .to_string();
    cfg.save();
    let c = Core::with_clipboard_cache(cfg, home.join("clipboard-cache"));
    c.start_local();
    c
}

pub fn run(dir: std::path::PathBuf) -> i32 {
    std::fs::create_dir_all(&dir).expect("create self-test directory");
    let dir = loop {
        let candidate = dir.join(format!("limi-selftest-{:016x}", rand::random::<u64>()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("Could not create self-test directory: {e}"),
        }
    };
    println!("Self-test files: {}", dir.display());
    let a = make(&dir, "alpha");
    let b = make(&dir, "beta");
    let pb = *b.port.lock().unwrap();
    println!("Ports: alpha {} beta {pb}", *a.port.lock().unwrap());
    b.pair_start();
    a.dial_address(&format!("127.0.0.1:{pb}"));
    let mut ok = true;
    ok &= wait("Both computers show the same pairing code", 10, || {
        let (pa, pb) = (
            a.pair.lock().unwrap().clone(),
            b.pair.lock().unwrap().clone(),
        );
        match (pa, pb) {
            (PairStep::Found { code: ca, .. }, PairStep::Found { code: cb, .. }) => {
                println!("   Code {ca} / {cb}");
                ca == cb && ca.len() == 6
            }
            _ => false,
        }
    });
    a.pair_answer(true);
    b.pair_answer(true);
    ok &= wait("Pairing confirmed on both computers", 10, || {
        matches!(*a.pair.lock().unwrap(), PairStep::Done { .. })
            && matches!(*b.pair.lock().unwrap(), PairStep::Done { .. })
    });
    ok &= wait("Encrypted session connected", 15, || {
        a.peers().iter().any(|p| p.connected) && b.peers().iter().any(|p| p.connected)
    });
    ok &= wait("Screen dimensions exchanged", 5, || {
        a.peers().iter().all(|p| p.screen.is_some()) && b.peers().iter().all(|p| p.screen.is_some())
    });
    let bid = b.my_id.clone();
    let aid = a.my_id.clone();
    let (inject, injected) = crossbeam_channel::bounded(16);
    *b.inject_tx.lock().unwrap() = Some(inject);
    b.report_capture(true);
    b.report_injector(true);
    ok &= wait("Input readiness reaches the other computer", 5, || {
        a.peers().iter().any(|p| p.input_ready)
    });
    a.send(
        &bid,
        &Msg::Key {
            code: 30,
            down: true,
        },
    );
    a.send(&bid, &Msg::Enter { x: 0.5, y: 0.5 });
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Enter { .. })
    );
    a.send(
        &bid,
        &Msg::Key {
            code: 30,
            down: true,
        },
    );
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Key {
            code: 30,
            down: true
        })
    );
    ok &= b.input_focus() == Some((aid.clone(), false));
    b.update_settings(|s| s.paused = true);
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Leave)
    );
    ok &= b.input_focus().is_none();
    b.update_settings(|s| s.paused = false);
    println!("Simulated input checks keyboard focus and releases control on pause.");

    a.send(&bid, &Msg::Enter { x: 0.5, y: 0.5 });
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Enter { .. })
    );
    for code in 30..47 {
        ok &= a.send(&bid, &Msg::Key { code, down: true });
    }
    ok &= wait("A full input queue still releases control", 3, || {
        b.input_focus().is_none()
    });
    ok &= matches!(injected.try_iter().last(), Some(Msg::Leave));

    a.set_placement(
        &bid,
        Placement {
            edge: Edge::Right,
            offset: 0.5,
        },
    );
    ok &= wait(
        "Screen arrangement mirrored (alpha is left of beta)",
        5,
        || {
            b.peers()
                .iter()
                .any(|p| p.placement.map(|x| x.edge) == Some(Edge::Left))
        },
    );
    a.send(
        &bid,
        &Msg::Arrange {
            side: Edge::Top,
            offset: 0.5,
            revision: 0,
        },
    );
    a.send(&bid, &Msg::Enter { x: 0.5, y: 0.5 });
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Enter { .. })
    );
    ok &= b
        .peers()
        .iter()
        .any(|p| p.placement.is_some_and(|p| p.edge == Edge::Left));
    a.send(&bid, &Msg::Leave);
    ok &= matches!(
        injected.recv_timeout(Duration::from_secs(2)),
        Ok(Msg::Leave)
    );
    let src = dir.join("test.bin");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    a.send_file(bid.clone(), src);
    let dest = dir.join("beta-downloads").join("test.bin");
    ok &= wait("Received an exact copy of the 300 KB file", 10, || {
        std::fs::read(&dest).map(|d| d == data).unwrap_or(false)
    });
    // A copied folder should arrive with its contents and be ready to paste.
    let folder = dir.join("Project");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("sub").join("note.txt"), b"hello from alpha").unwrap();
    std::fs::write(folder.join("cover.bin"), &data[..5000]).unwrap();
    let (clipboard, clipboard_rx) = crossbeam_channel::bounded(2);
    *b.clip_tx.lock().unwrap() = Some(clipboard);
    let long_text = "Clipboard text • ".repeat(18_000);
    ok &= a.send(
        &bid,
        &Msg::ClipText {
            text: long_text.clone(),
        },
    );
    ok &= matches!(clipboard_rx.recv_timeout(Duration::from_secs(5)), Ok(ClipCmd::Text(text)) if text == long_text);
    a.send_clip_files(vec![folder]);
    ok &= wait("Clipboard folder received with its subfolder", 10, || {
        let Ok(ClipCmd::Files(paths)) = clipboard_rx.try_recv() else {
            return false;
        };
        let [folder] = paths.as_slice() else {
            return false;
        };
        std::fs::read(folder.join("sub").join("note.txt")).is_ok_and(|d| d == b"hello from alpha")
            && std::fs::read(folder.join("cover.bin")).is_ok_and(|d| d == data[..5000])
    });
    let mut audio_workers = Vec::new();
    if crate::audio::supported() {
        // Mute playback on alpha to avoid echo on the host running this test.
        a.update_settings(|s| s.audio_volume = 0.0);
        a.set_audio_listen(true);
        ok &= wait("Beta sees alpha's audio request", 5, || {
            b.audio_targets().contains(&aid)
        });
        let (samples, received) = crossbeam_channel::bounded(1);
        *a.audio_tx.lock().unwrap() = Some(samples);
        let frame = vec![0x3a; crate::audio::CHUNK_BYTES];
        ok &= b.send_audio(&aid, &frame);
        ok &= matches!(
            received.recv_timeout(Duration::from_secs(2)),
            Ok(data) if data == frame
        );
        *a.audio_tx.lock().unwrap() = None;
        *a.audio_from.lock().unwrap() = None;
        if std::env::var("LIMI_SELFTEST_AUDIO").is_ok() {
            audio_workers.extend(crate::audio::start(a.clone()));
            audio_workers.extend(crate::audio::start(b.clone()));
            ok &= wait("Alpha is receiving beta's audio", 10, || {
                a.audio_from.lock().unwrap().is_some()
            });
            b.set_audio_listen(true);
            ok &= wait(
                "Enabling playback on beta disables playback on alpha",
                5,
                || !a.settings().audio_listen,
            );
        }
    } else {
        println!("Skipping audio checks because audio sharing is unavailable.");
    }
    println!(
        "Alpha log: {:?}",
        a.log
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
    );
    a.shutdown();
    b.shutdown();
    for worker in audio_workers {
        let _ = worker.join();
    }
    if ok {
        println!("SELF-TEST PASSED");
        0
    } else {
        println!("SELF-TEST FAILED");
        1
    }
}

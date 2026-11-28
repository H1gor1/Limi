//! `--selftest <pasta>`: dois núcleos no mesmo processo pareiam pelo endereço local, conectam,
//! trocam tela, arranjo e um arquivo. Prova o canal Noise, o pareamento e a transferência.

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
    println!("FALHOU: {what}");
    false
}

fn make(dir: &std::path::Path, name: &str) -> Arc<Core> {
    let mut cfg = Config::load_or_create_at(dir.join(name).join("config.json"));
    cfg.name = name.into();
    cfg.settings.downloads = dir
        .join(format!("{name}-downloads"))
        .to_string_lossy()
        .to_string();
    cfg.save();
    let c = Core::new(cfg);
    c.start_local();
    c
}

pub fn run(dir: std::path::PathBuf) -> i32 {
    std::fs::create_dir_all(&dir).expect("criar pasta de autoteste");
    let dir = loop {
        let candidate = dir.join(format!("limi-selftest-{:016x}", rand::random::<u64>()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("criar pasta de autoteste: {e}"),
        }
    };
    println!("Arquivos do autoteste: {}", dir.display());
    // Set before starting any threads, including the network cores.
    std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
    let a = make(&dir, "alfa");
    let b = make(&dir, "beta");
    let pb = *b.port.lock().unwrap();
    println!("portas: alfa {} beta {pb}", *a.port.lock().unwrap());
    b.pair_start();
    a.dial_address(&format!("127.0.0.1:{pb}"));
    let mut ok = true;
    ok &= wait("os dois mostram o mesmo código", 10, || {
        let (pa, pb) = (
            a.pair.lock().unwrap().clone(),
            b.pair.lock().unwrap().clone(),
        );
        match (pa, pb) {
            (PairStep::Found { code: ca, .. }, PairStep::Found { code: cb, .. }) => {
                println!("   código {ca} / {cb}");
                ca == cb && ca.len() == 6
            }
            _ => false,
        }
    });
    a.pair_answer(true);
    b.pair_answer(true);
    ok &= wait("pareados nos dois lados", 10, || {
        matches!(*a.pair.lock().unwrap(), PairStep::Done { .. })
            && matches!(*b.pair.lock().unwrap(), PairStep::Done { .. })
    });
    ok &= wait("sessão criptografada ligada", 15, || {
        a.peers().iter().any(|p| p.connected) && b.peers().iter().any(|p| p.connected)
    });
    ok &= wait("tamanho da tela trocado", 5, || {
        a.peers().iter().all(|p| p.screen.is_some()) && b.peers().iter().all(|p| p.screen.is_some())
    });
    let bid = b.my_id.clone();
    let aid = a.my_id.clone();
    let (inject, injected) = crossbeam_channel::bounded(16);
    *b.inject_tx.lock().unwrap() = Some(inject);
    b.report_capture(true);
    b.report_injector(true);
    ok &= wait(
        "disponibilidade de entrada chega ao outro computador",
        5,
        || a.peers().iter().any(|p| p.input_ready),
    );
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
    println!("Entrada simulada: ignora teclas sem foco e libera a sessão ao pausar.");

    a.set_placement(
        &bid,
        Placement {
            edge: Edge::Right,
            offset: 0.5,
        },
    );
    ok &= wait("arranjo espelhado (alfa à esquerda de beta)", 5, || {
        b.peers()
            .iter()
            .any(|p| p.placement.map(|x| x.edge) == Some(Edge::Left))
    });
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
    let src = dir.join("teste.bin");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    a.send_file(bid.clone(), src);
    let dest = dir.join("beta-downloads").join("teste.bin");
    ok &= wait("arquivo de 300 KB chegou igual", 10, || {
        std::fs::read(&dest).map(|d| d == data).unwrap_or(false)
    });
    // Arquivos pela área de transferência: uma pasta com subpasta chega inteira, pronta para colar.
    let pasta = dir.join("Projeto");
    std::fs::create_dir_all(pasta.join("sub")).unwrap();
    std::fs::write(pasta.join("sub").join("nota.txt"), b"ola do alfa").unwrap();
    std::fs::write(pasta.join("capa.bin"), &data[..5000]).unwrap();
    let (clipboard, clipboard_rx) = crossbeam_channel::bounded(2);
    *b.clip_tx.lock().unwrap() = Some(clipboard);
    let long_text = "área de transferência ".repeat(18_000);
    ok &= a.send(
        &bid,
        &Msg::ClipText {
            text: long_text.clone(),
        },
    );
    ok &= matches!(clipboard_rx.recv_timeout(Duration::from_secs(5)), Ok(ClipCmd::SetText(text)) if text == long_text);
    a.send_clip_files(vec![pasta]);
    ok &= matches!(clipboard_rx.recv_timeout(Duration::from_secs(5)), Ok(ClipCmd::SetFiles(paths)) if paths.len() == 1);
    let base = dir.join("cache").join("limi").join("area-de-transferencia");
    ok &= wait("pasta copiada chegou inteira (com subpasta)", 10, || {
        std::fs::read_dir(&base)
            .ok()
            .and_then(|rd| rd.flatten().next())
            .map(|e| {
                let p = e.path().join("Projeto");
                std::fs::read(p.join("sub").join("nota.txt"))
                    .map(|d| d == b"ola do alfa")
                    .unwrap_or(false)
                    && std::fs::read(p.join("capa.bin"))
                        .map(|d| d == data[..5000])
                        .unwrap_or(false)
            })
            .unwrap_or(false)
    });
    // Som: alfa quer tocar o som dos outros (em volume zero, para não ecoar neste computador).
    a.update_settings(|s| s.audio_volume = 0.0);
    a.set_audio_listen(true);
    ok &= wait("beta sabe que alfa quer o som", 5, || {
        b.audio_targets().contains(&aid)
    });
    let mut audio_workers = Vec::new();
    if std::env::var("LIMI_SELFTEST_AUDIO").is_ok() {
        audio_workers.extend(crate::audio::start(a.clone()));
        audio_workers.extend(crate::audio::start(b.clone()));
        ok &= wait("som de beta chegando em alfa", 10, || {
            a.audio_from.lock().unwrap().is_some()
        });
        b.set_audio_listen(true);
        ok &= wait("ligar em beta desliga em alfa", 5, || {
            !a.settings().audio_listen
        });
    }
    println!(
        "log alfa: {:?}",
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
        println!("AUTOTESTE PASSOU");
        0
    } else {
        println!("AUTOTESTE FALHOU");
        1
    }
}

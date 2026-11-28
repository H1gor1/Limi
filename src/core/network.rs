use super::transfer::TransferReceiver;
use super::{
    normalize, ClipCmd, ClipInfo, Core, Discovered, PairStep, Session, DEFAULT_PORT, PAIR_TIMEOUT,
    SERVICE,
};
use crate::config::{b64, id_from_key, unb64, Edge, PeerRecord, Placement};
use crate::proto::{self, Incoming, Msg};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

impl Core {
    pub fn start(self: &Arc<Self>) {
        self.start_listener(
            TcpListener::bind(("0.0.0.0", DEFAULT_PORT))
                .or_else(|_| TcpListener::bind(("0.0.0.0", 0))),
            true,
        );
    }

    pub fn start_local(self: &Arc<Self>) {
        self.start_listener(TcpListener::bind(("127.0.0.1", 0)), false);
    }

    fn start_listener(self: &Arc<Self>, listener: std::io::Result<TcpListener>, discovery: bool) {
        let listener = match listener {
            Ok(l) => l,
            Err(e) => {
                self.note(format!("não consegui abrir a porta: {e}"));
                return;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        *self.port.lock().unwrap() = port;
        self.note(format!(
            "rodando como \"{}\" na porta {port}",
            self.my_name()
        ));
        let core = self.clone();
        std::thread::spawn(move || {
            let (permits, active) = crossbeam_channel::bounded(24);
            for stream in listener.incoming().flatten() {
                if core.stopping() {
                    break;
                }
                if permits.try_send(()).is_err() {
                    continue;
                }
                let active = active.clone();
                let core = core.clone();
                std::thread::spawn(move || {
                    let addr = stream.peer_addr().ok();
                    if let Err(e) = core.clone().accept(stream) {
                        if !matches!(
                            e.kind(),
                            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                        ) {
                            core.note(format!("conexão recebida descartada ({addr:?}): {e}"));
                        }
                    }
                    let _ = active.try_recv();
                });
            }
        });
        if discovery {
            self.start_mdns();
        }
        let core = self.clone();
        std::thread::spawn(move || core.maintenance_loop());
    }

    fn start_mdns(self: &Arc<Self>) {
        let daemon = match mdns_sd::ServiceDaemon::new() {
            Ok(d) => d,
            Err(e) => {
                self.note(format!("descoberta na rede indisponível: {e}"));
                return;
            }
        };
        let rx = daemon.browse(SERVICE).ok();
        *self.mdns.lock().unwrap() = Some(daemon);
        self.advertise();
        if let Some(rx) = rx {
            let core = self.clone();
            std::thread::spawn(move || {
                while let Ok(ev) = rx.recv() {
                    if let mdns_sd::ServiceEvent::ServiceResolved(info) = ev {
                        let Some(id) = info.get_property_val_str("id").map(|s| s.to_string())
                        else {
                            continue;
                        };
                        if id == core.my_id {
                            continue;
                        }
                        let name = info.get_property_val_str("name").unwrap_or("?").to_string();
                        let pairing = info.get_property_val_str("pair") == Some("1");
                        let port = info.get_port();
                        let addrs: Vec<SocketAddr> = info
                            .get_addresses()
                            .iter()
                            .filter(|ip| ip.is_ipv4())
                            .map(|ip| SocketAddr::new(*ip, port))
                            .collect();
                        let first = !core.discovered.lock().unwrap().contains_key(&id);
                        if first {
                            core.note(format!("visto na rede: {name}"));
                        }
                        core.discovered.lock().unwrap().insert(
                            id.clone(),
                            Discovered {
                                id,
                                name,
                                addrs,
                                pairing,
                            },
                        );
                    }
                }
            });
        }
    }

    pub fn advertise(&self) {
        let guard = self.mdns.lock().unwrap();
        let Some(daemon) = guard.as_ref() else { return };
        let port = *self.port.lock().unwrap();
        let name = self.my_name();
        let pairing = if self.pairing_open() { "1" } else { "0" };
        let host = format!("limi-{}.local.", &self.my_id);
        let props = [
            ("id", self.my_id.as_str()),
            ("name", name.as_str()),
            ("pair", pairing),
        ];
        let ips: Vec<IpAddr> = if_addrs::get_if_addrs()
            .map(|l| {
                l.into_iter()
                    .filter(|i| !i.is_loopback())
                    .map(|i| i.ip())
                    .filter(|ip| ip.is_ipv4())
                    .collect()
            })
            .unwrap_or_default();
        match mdns_sd::ServiceInfo::new(SERVICE, &self.my_id, &host, &ips[..], port, &props[..]) {
            Ok(info) => {
                let info = info.enable_addr_auto();
                if let Err(e) = daemon.register(info) {
                    drop(guard);
                    self.note(format!("não consegui anunciar na rede: {e}"));
                }
            }
            Err(e) => {
                drop(guard);
                self.note(format!("não consegui anunciar na rede: {e}"));
            }
        }
    }

    fn maintenance_loop(self: Arc<Self>) {
        let mut tick: u64 = 0;
        while !self.stopping() {
            std::thread::sleep(Duration::from_millis(1000));
            tick += 1;
            // Ping a cada 3 s mantém as sessões vivas (o outro lado desiste depois de 10 s).
            if tick.is_multiple_of(3) {
                self.broadcast(&Msg::Ping);
            }
            // Tempo do pareamento.
            let expired = self
                .pair_since
                .lock()
                .unwrap()
                .map(|t| t.elapsed() > PAIR_TIMEOUT)
                .unwrap_or(false);
            if expired && *self.pair.lock().unwrap() == PairStep::Searching {
                *self.pair.lock().unwrap() = PairStep::Failed {
                    reason: "nenhum dispositivo em modo de pareamento apareceu a tempo".into(),
                };
                *self.pair_since.lock().unwrap() = None;
                self.advertise();
            }
            if tick.is_multiple_of(2) {
                self.connect_known();
            }
            if self.pairing_open() {
                self.connect_pairing();
            }
        }
    }

    fn connect_known(self: &Arc<Self>) {
        let peers: Vec<PeerRecord> = self.cfg.lock().unwrap().peers.clone();
        let connected: HashSet<String> = self.connected_ids().into_iter().collect();
        for p in peers {
            if connected.contains(&p.id) || self.connecting.lock().unwrap().contains(&p.id) {
                continue;
            }
            let mut addrs: Vec<SocketAddr> = self
                .discovered
                .lock()
                .unwrap()
                .get(&p.id)
                .map(|d| d.addrs.clone())
                .unwrap_or_default();
            if let Some(a) = p
                .last_addr
                .as_ref()
                .and_then(|a| a.parse::<SocketAddr>().ok())
            {
                if !addrs.contains(&a) {
                    addrs.push(a);
                }
            }
            if addrs.is_empty() {
                continue;
            }
            self.connecting.lock().unwrap().insert(p.id.clone());
            let core = self.clone();
            std::thread::spawn(move || {
                for a in addrs {
                    if core.clone().dial(a, Some(p.id.clone()), "run").is_ok() {
                        break;
                    }
                }
                core.connecting.lock().unwrap().remove(&p.id);
            });
        }
    }

    /// Liga para um endereço, faz o handshake e cuida da sessão (bloqueia até ela acabar).
    pub(super) fn dial(
        self: Arc<Self>,
        addr: SocketAddr,
        expect: Option<String>,
        purpose: &str,
    ) -> std::io::Result<()> {
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))?;
        let h = proto::handshake(stream, &self.private_key(), true)?;
        let remote_id = id_from_key(&h.remote_key);
        if let Some(exp) = &expect {
            if *exp != remote_id {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    "o dispositivo respondeu com outra chave; conexão descartada",
                ));
            }
        }
        let me = self.my_id.clone();
        self.run_connection(h, addr, purpose.to_string(), me)
    }

    fn accept(self: Arc<Self>, stream: TcpStream) -> std::io::Result<()> {
        let addr = stream.peer_addr()?;
        let h = proto::handshake(stream, &self.private_key(), false)?;
        let remote_id = id_from_key(&h.remote_key);
        self.run_connection(h, addr, String::new(), remote_id)
    }

    fn run_connection(
        self: Arc<Self>,
        h: proto::Handshaken,
        addr: SocketAddr,
        my_purpose: String,
        initiator: String,
    ) -> std::io::Result<()> {
        let remote_key = h.remote_key.clone();
        let remote_id = id_from_key(&remote_key);
        if remote_id == self.my_id {
            return Err(std::io::Error::other("o endereço é deste computador"));
        }
        let code = proto::pair_code(&h.hash);
        let (writer, mut reader) = proto::split(h)?;
        let writer = Arc::new(writer);
        let am_initiator = initiator == self.my_id;
        let port = *self.port.lock().unwrap();
        if am_initiator {
            writer.send(&Msg::Hello {
                id: self.my_id.clone(),
                name: self.my_name(),
                purpose: my_purpose.clone(),
                port,
            })?;
        }
        reader.set_timeout(Some(Duration::from_secs(10)));
        let Incoming::Msg(Msg::Hello {
            id,
            name,
            purpose,
            port: remote_port,
        }) = reader.recv()?
        else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "esperava Hello",
            ));
        };
        if id != remote_id || remote_port == 0 {
            return Err(std::io::Error::other("identidade anunciada inválida"));
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
        let name = if name.trim().is_empty() {
            "Outro computador".into()
        } else {
            name
        };
        let peer_address = if am_initiator {
            addr
        } else {
            SocketAddr::new(addr.ip(), remote_port)
        };
        let purpose = if am_initiator { my_purpose } else { purpose };
        if !am_initiator {
            writer.send(&Msg::Hello {
                id: self.my_id.clone(),
                name: self.my_name(),
                purpose: purpose.clone(),
                port,
            })?;
        }
        if purpose == "pair" {
            return self.run_pairing(
                writer,
                reader,
                PeerRecord {
                    id: remote_id,
                    name,
                    public_key: b64(&remote_key),
                    placement: None,
                    placement_revision: 0,
                    last_addr: Some(peer_address.to_string()),
                },
                code,
            );
        }
        // Sessão normal: só com dispositivos pareados, com a chave guardada.
        let known = self
            .cfg
            .lock()
            .unwrap()
            .peer(&remote_id)
            .map(|p| p.public_key == b64(&remote_key))
            .unwrap_or(false);
        if !known {
            let _ = writer.send(&Msg::Bye);
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "dispositivo não pareado",
            ));
        }
        // Atualiza nome e endereço.
        {
            let mut cfg = self.cfg.lock().unwrap();
            if let Some(p) = cfg.peers.iter_mut().find(|p| p.id == remote_id) {
                p.name = name.clone();
                p.last_addr = Some(peer_address.to_string());
            }
            self.storage.submit(&cfg);
        }
        let writer = Arc::try_unwrap(writer)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "canal em uso"))?;
        let session = Arc::new(Session {
            id: remote_id.clone(),
            name: name.clone(),
            writer,
            initiator: initiator.clone(),
            input_ready: AtomicBool::new(false),
            transfer: Mutex::new(()),
            transfer_status: Mutex::new(None),
        });
        {
            let mut sessions = self.sessions.lock().unwrap();
            if let Some(old) = sessions.get(&remote_id) {
                // Duas conexões ao mesmo tempo: fica a aberta por quem tem o id menor.
                let keep_new = initiator < old.initiator;
                if !keep_new {
                    session.writer.shutdown();
                    return Ok(());
                }
                self.listeners.lock().unwrap().remove(&remote_id);
                old.writer.shutdown();
            }
            sessions.insert(remote_id.clone(), session.clone());
        }
        self.note(format!("conectado a {name}"));
        let _ = session.writer.send(&self.screen_msg());
        let _ = session.writer.send(&Msg::InputReady {
            ready: self.input_ready(),
        });
        if self.peer_audio(&remote_id) {
            let _ = session.writer.send(&Msg::AudioListen { on: true });
        }
        // Diz ao outro onde ele está, se já houver arranjo.
        let placement = self.cfg.lock().unwrap().peer(&remote_id).and_then(|peer| {
            peer.placement
                .map(|placement| (placement, peer.placement_revision))
        });
        if let Some((pl, revision)) = placement {
            let _ = session.writer.send(&Msg::Arrange {
                side: pl.edge.opposite(),
                offset: pl.offset,
                revision,
            });
        }
        let result = self.session_loop(&session, &mut reader);
        session.writer.shutdown();
        let removed = {
            let mut sessions = self.sessions.lock().unwrap();
            if sessions
                .get(&remote_id)
                .map(|s| Arc::ptr_eq(s, &session))
                .unwrap_or(false)
            {
                sessions.remove(&remote_id);
                true
            } else {
                false
            }
        };
        if removed {
            self.screens.lock().unwrap().remove(&remote_id);
            self.monitors.lock().unwrap().remove(&remote_id);
            self.listeners.lock().unwrap().remove(&remote_id);
            self.note(format!("desconectado de {name}"));
            self.notify_peer_gone(&remote_id);
        }
        result
    }

    fn notify_peer_gone(&self, id: &str) {
        self.release_incoming(Some(id));
        #[cfg(target_os = "linux")]
        if let Some(tx) = self.input_tx.lock().unwrap().as_ref() {
            let _ = tx.send(super::InputCmd::PeerGone(id.to_owned()));
        }
    }

    fn session_loop(
        self: &Arc<Self>,
        session: &Arc<Session>,
        reader: &mut proto::Reader,
    ) -> std::io::Result<()> {
        let mut transfers = TransferReceiver::default();
        loop {
            let item = reader.recv()?;
            let active = self.active();
            match item {
                Incoming::Audio(data) => {
                    if active && self.peer_audio(&session.id) {
                        *self.audio_from.lock().unwrap() =
                            Some((session.name.clone(), Instant::now()));
                        if let Some(tx) = self.audio_tx.lock().unwrap().as_ref() {
                            let _ = tx.try_send(data);
                        }
                    }
                }
                Incoming::Raw(data) => transfers.raw(self, session, &data)?,
                Incoming::Msg(msg) => match msg {
                    Msg::Ping | Msg::Hello { .. } | Msg::PairConfirm { .. } => {}
                    Msg::AudioListen { on } => {
                        if on {
                            self.listeners.lock().unwrap().insert(session.id.clone());
                            // Só um toca o som dos outros: ligar lá desliga aqui.
                            if self.peer_audio(&session.id) {
                                self.set_peer_audio(&session.id, false);
                                self.toast(format!(
                                    "O som agora toca em {}; aqui ficou desligado",
                                    session.name
                                ));
                            }
                        } else {
                            self.listeners.lock().unwrap().remove(&session.id);
                        }
                    }
                    Msg::AudioStart { rate, channels } => self.note(format!(
                        "som: tocando o som de {} ({rate} Hz, {channels} canais)",
                        session.name
                    )),
                    Msg::AudioBye => {
                        self.note(format!("som: {} encerrou o envio do som", session.name))
                    }
                    Msg::Bye => return Ok(()),
                    Msg::Screen { w, h, monitors } => {
                        let (w, h) = (w.clamp(100, 32768), h.clamp(100, 32768));
                        let mons = normalize(
                            monitors
                                .into_iter()
                                .filter(|m| m.iter().all(|v| (-32768..=32768).contains(v)))
                                .collect(),
                        );
                        self.screens
                            .lock()
                            .unwrap()
                            .insert(session.id.clone(), (w, h));
                        self.monitors.lock().unwrap().insert(
                            session.id.clone(),
                            if mons.is_empty() {
                                vec![[0, 0, w as i32, h as i32]]
                            } else {
                                mons
                            },
                        );
                    }
                    Msg::Arrange {
                        side,
                        offset,
                        revision,
                    } => {
                        let mut cfg = self.cfg.lock().unwrap();
                        if let Some(p) = cfg.peers.iter_mut().find(|p| p.id == session.id) {
                            let new = Some(Placement {
                                edge: side,
                                offset: offset.clamp(0.0, 1.0),
                            });
                            let newer = revision > p.placement_revision
                                || (revision == p.placement_revision
                                    && (p.placement.is_none() || session.id < self.my_id));
                            if newer && (p.placement != new || p.placement_revision != revision) {
                                p.placement = new;
                                p.placement_revision = revision;
                                self.storage.submit(&cfg);
                                drop(cfg);
                                let lado = match side {
                                    Edge::Left => "à esquerda",
                                    Edge::Right => "à direita",
                                    Edge::Top => "acima",
                                    Edge::Bottom => "abaixo",
                                };
                                self.toast(format!(
                                    "arranjo atualizado por {}: ele fica {lado} daqui",
                                    session.name
                                ));
                            }
                        }
                    }
                    Msg::InputReady { ready } => {
                        session.input_ready.store(ready, Ordering::Relaxed);
                        if !ready {
                            self.notify_peer_gone(&session.id);
                        }
                    }
                    Msg::InputRejected => self.notify_peer_gone(&session.id),
                    msg @ (Msg::Enter { .. }
                    | Msg::Move { .. }
                    | Msg::Leave
                    | Msg::Button { .. }
                    | Msg::Scroll { .. }
                    | Msg::Key { .. }) => {
                        self.input_message(session, msg)?;
                    }
                    Msg::ClipText { text } => {
                        if active && self.peer_clipboard(&session.id) {
                            let summary: String = text.chars().take(80).collect();
                            *self.last_clip.lock().unwrap() = Some(ClipInfo {
                                kind: "text",
                                summary,
                                from: session.name.clone(),
                                at: Instant::now(),
                            });
                            if let Some(tx) = self.clip_tx.lock().unwrap().as_ref() {
                                let _ = tx.try_send(ClipCmd::SetText(text));
                            }
                        }
                    }
                    Msg::ClipImage { w, h, png } => {
                        if active && self.peer_clipboard(&session.id) {
                            if let Ok(img) = image::load_from_memory(&unb64(&png)) {
                                let rgba = img.to_rgba8();
                                *self.last_clip.lock().unwrap() = Some(ClipInfo {
                                    kind: "image",
                                    summary: format!("Imagem {w} × {h}"),
                                    from: session.name.clone(),
                                    at: Instant::now(),
                                });
                                if let Some(tx) = self.clip_tx.lock().unwrap().as_ref() {
                                    let _ = tx.try_send(ClipCmd::SetImage(
                                        rgba.width(),
                                        rgba.height(),
                                        rgba.into_raw(),
                                    ));
                                }
                            }
                        }
                    }
                    msg @ (Msg::ClipFilesStart { .. }
                    | Msg::ClipFilesEnd { .. }
                    | Msg::FileStart { .. }
                    | Msg::FileEnd { .. }
                    | Msg::TransferCancel
                    | Msg::FileAck { .. }) => transfers.message(self, session, msg, active)?,
                },
            }
        }
    }
    fn private_key(&self) -> Vec<u8> {
        unb64(&self.cfg.lock().unwrap().private_key)
    }
}

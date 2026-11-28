mod dashboard;
mod details;
mod map;
mod navigation;
mod pairing;
mod settings;
mod theme;

use crate::config::{Placement, Settings};
use crate::core::{Core, PeerView};
use crate::tray::{Action, Tray};
use crate::updater::{UpdateState, Updater};
use crossbeam_channel::{bounded, Receiver, Sender};
use details::Page;
use egui::{Align, ColorImage, Context, Frame, Layout, Margin, RichText, TextureHandle, Ui};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::*;

type Work = Box<dyn FnOnce(&Arc<Core>) + Send>;

pub struct App {
    core: Arc<Core>,
    updater: Arc<Updater>,
    relaunch: Arc<AtomicBool>,
    work: Sender<Work>,
    worker: Option<std::thread::JoinHandle<()>>,
    brand: TextureHandle,
    selected: Option<String>,
    page: Page,
    tray: Option<Tray>,
    tray_started: bool,
    pairing: Option<pairing::Pairing>,
    settings: Option<settings::Draft>,
    picked: Receiver<(String, Option<PathBuf>)>,
    picker: Sender<(String, Option<PathBuf>)>,
    choosing: bool,
    notice: Option<(String, Instant)>,
    screenshot: Option<PathBuf>,
    screenshot_requested: bool,
    screen_known: bool,
    update_banner_dismissed: bool,
    auto_check_started: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        core: Arc<Core>,
        screenshot: Option<PathBuf>,
        screen_known: bool,
        updater: Arc<Updater>,
        relaunch: Arc<AtomicBool>,
    ) -> Self {
        setup(&cc.egui_ctx);
        let brand = texture(
            &cc.egui_ctx,
            "limi-brand",
            include_bytes!("../../assets/limi-brand.png"),
        );
        let (picker, picked) = bounded(1);
        let (work, actions) = bounded::<Work>(32);
        let worker_core = Arc::clone(&core);
        let ctx = cc.egui_ctx.clone();
        let worker = std::thread::spawn(move || {
            while let Ok(action) = actions.recv() {
                action(&worker_core);
                ctx.request_repaint();
            }
        });
        Self {
            core,
            updater,
            relaunch,
            work,
            worker: Some(worker),
            brand,
            selected: None,
            page: Page::Home,
            tray: None,
            tray_started: false,
            pairing: None,
            settings: None,
            picker,
            picked,
            choosing: false,
            notice: None,
            screenshot,
            screenshot_requested: false,
            screen_known,
            update_banner_dismissed: false,
            auto_check_started: false,
        }
    }

    fn enqueue(&mut self, work: impl FnOnce(&Arc<Core>) + Send + 'static) {
        if self.work.try_send(Box::new(work)).is_err() {
            self.notify("Limi is busy. Try again.");
        }
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn add_computer(&mut self) {
        self.pairing = Some(pairing::Pairing::default());
        self.core.pair_start();
    }

    fn place(&mut self, id: String, placement: Placement) {
        self.enqueue(move |core| core.set_placement(&id, placement));
    }

    fn pick_file(&mut self, id: String, ctx: Context) {
        self.choosing = true;
        let tx = self.picker.clone();
        let core = self.core.clone();
        std::thread::spawn(move || {
            let path = crate::platform::pick_file();
            if let Err(error) = &path {
                core.toast(error.clone());
            }
            let _ = tx.send((id, path.ok().flatten()));
            ctx.request_repaint();
        });
    }

    fn open_downloads(&mut self, settings: &Settings) {
        let directory = PathBuf::from(&settings.downloads);
        self.enqueue(move |core| {
            if let Err(error) = directory
                .canonicalize()
                .and_then(|path| crate::platform::open_folder(&path))
            {
                core.toast(format!("Could not open the folder: {error}"));
            }
        });
    }

    fn tray_actions(&mut self, ctx: &Context) -> bool {
        if !self.tray_started && self.screenshot.is_none() {
            self.tray_started = true;
            match Tray::start(ctx, !self.core.active(), self.core.input_focus().is_some()) {
                Ok(tray) => self.tray = Some(tray),
                Err(error) => self.core.note(format!("System tray unavailable: {error}")),
            }
        }

        while let Some(action) = self.tray.as_ref().and_then(Tray::next) {
            match action {
                Action::Open => open_window(ctx),
                Action::TogglePause => {
                    self.enqueue(|core| core.update_settings(|s| s.paused = !s.paused))
                }
                Action::TakeBack => self.take_back(),
                Action::Pair => {
                    open_window(ctx);
                    if self.pairing.is_none() {
                        self.page = Page::Devices;
                        self.add_computer();
                    }
                }
                Action::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return true;
                }
            }
        }
        if let Some(tray) = self.tray.as_mut() {
            tray.sync(!self.core.active(), self.core.input_focus().is_some());
        }
        false
    }

    fn take_back(&self) {
        match self.core.input_focus() {
            Some((_, true)) => self.core.take_back(),
            Some((_, false)) => self.core.reclaim_incoming(),
            None => {}
        }
    }

    fn select_peer(&mut self, ui: &mut Ui, peers: &[PeerView]) {
        if peers.len() <= 1 || !self.page.uses_peer_selector() {
            return;
        }
        let Some(current) = selected(peers, self.selected.as_deref()) else {
            return;
        };
        let mut id = current.id.clone();
        ui.horizontal(|ui| {
            ui.label("Computer");
            egui::ComboBox::from_id_salt("other-computer")
                .selected_text(&current.name)
                .show_ui(ui, |ui| {
                    for peer in peers {
                        ui.selectable_value(&mut id, peer.id.clone(), &peer.name);
                    }
                });
        });
        self.selected = Some(id);
    }

    fn computers(&mut self, ui: &mut Ui, local: &str, peer: Option<&PeerView>) {
        match map::show(ui, local, peer) {
            map::MapAction::Add => self.add_computer(),
            map::MapAction::Place(placement) => {
                if let Some(peer) = peer {
                    self.place(peer.id.clone(), placement);
                }
            }
            map::MapAction::None => {}
        }
        if peer.is_some() && button(ui, "Add computer", false).clicked() {
            self.add_computer();
        }
    }

    fn activity(&mut self, ui: &mut Ui) {
        self.update_banner(ui);
        if let Some((id, sending)) = self.core.input_focus() {
            let name = self.core.peer_name(&id);
            ui.horizontal_wrapped(|ui| {
                caption(
                    ui,
                    if sending {
                        format!("Controlling {name}")
                    } else {
                        format!("Controlled by {name}")
                    },
                );
                if button(ui, "Regain control", false).clicked() {
                    self.take_back();
                }
            });
            ui.add_space(8.0);
        }
        if let Some((notice, time)) = &self.notice {
            if time.elapsed() < Duration::from_secs(8) {
                caption(ui, notice);
                ui.add_space(8.0);
            }
        }
    }

    fn restart_to_update(&self, ctx: &Context) {
        self.relaunch.store(true, Ordering::Release);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn open_release_page(&mut self, url: &str) {
        if let Err(error) = crate::platform::open_url(url) {
            self.notify(format!("Could not open the download page: {error}"));
        }
    }

    fn update_banner(&mut self, ui: &mut Ui) {
        if self.screenshot.is_some() {
            return;
        }
        match self.updater.state() {
            UpdateState::Available(release) if !self.update_banner_dismissed => {
                card(SELECTION).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("Limi {} is available.", release.version))
                                .font(semibold(15.0)),
                        );
                        if release.can_self_update {
                            if button(ui, "Download update", true).clicked() {
                                self.updater.download_in_background(ui.ctx().clone());
                            }
                        } else if button(ui, "Open download page", true).clicked() {
                            self.open_release_page(&release.release_url);
                        }
                        if button(ui, "Later", false).clicked() {
                            self.update_banner_dismissed = true;
                        }
                    });
                });
                ui.add_space(8.0);
            }
            UpdateState::Downloading {
                version,
                downloaded,
                total,
            } => {
                card(SOFT).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let ratio = total
                        .filter(|t| *t > 0)
                        .map_or(0.0, |t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                    ui.label(format!("Downloading Limi {version}…"));
                    ui.add(
                        egui::ProgressBar::new(ratio)
                            .text(format_bytes_progress(downloaded, total)),
                    );
                });
                ui.add_space(8.0);
            }
            UpdateState::Ready { version } => {
                card(SELECTION).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("Limi {version} is ready to install."))
                                .font(semibold(15.0)),
                        );
                        if button(ui, "Restart to update", true).clicked() {
                            self.restart_to_update(ui.ctx());
                        }
                    });
                    caption(
                        ui,
                        "Also applies automatically the next time you quit and reopen Limi.",
                    );
                });
                ui.add_space(8.0);
            }
            _ => {}
        }
    }

    fn capture_screenshot(&mut self, ctx: &Context) {
        let Some(path) = self.screenshot.as_ref() else {
            return;
        };
        if !self.screenshot_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            self.screenshot_requested = true;
        }
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let [w, h] = img.size;
            let bytes: Vec<_> = img
                .pixels
                .iter()
                .flat_map(|color| color.to_srgba_unmultiplied())
                .collect();
            if let Err(error) =
                image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8)
            {
                eprintln!("Could not save the screenshot: {error}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.work = bounded(0).0;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        CANVAS.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if self.tray_actions(ctx) {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(160));
        if !self.screen_known {
            if let Some(size) = ctx
                .input(|i| i.viewport().monitor_size)
                .filter(|size| size.x >= 320.0 && size.y >= 240.0)
            {
                self.screen_known = true;
                self.enqueue(move |core| core.set_my_screen(size.x as u32, size.y as u32));
            }
        }
        if let Some(last) = self.core.take_toasts().into_iter().last() {
            self.notify(last);
        }
        if let Ok((id, path)) = self.picked.try_recv() {
            self.choosing = false;
            if let Some(path) = path {
                self.core.send_file(id, path);
            }
        }

        let peers = self.core.peers();
        let settings = self.core.settings();
        if self.screenshot.is_none() && !self.auto_check_started {
            self.auto_check_started = true;
            if settings.auto_check_updates && matches!(self.updater.state(), UpdateState::Idle) {
                let updater = Arc::clone(&self.updater);
                let ctx_clone = ctx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(3));
                    updater.check_in_background(ctx_clone);
                });
            }
        }
        egui::TopBottomPanel::top("limi-header")
            .frame(
                Frame::new()
                    .fill(SURFACE)
                    .inner_margin(Margin::symmetric(24, 10)),
            )
            .show(ctx, |ui| self.top_bar(ui));
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(CANVAS)
                    .inner_margin(Margin::symmetric(26, 20)),
            )
            .show(ctx, |ui| {
                self.activity(ui);
                self.local_tabs(ui);
                egui::ScrollArea::vertical()
                    .id_salt(self.page.label())
                    .show(ui, |ui| {
                        self.select_peer(ui, &peers);
                        let peer = selected(&peers, self.selected.as_deref());
                        if self.page == Page::Home {
                            self.overview(ui, &settings, peer);
                        } else {
                            self.detail(ui, self.page, &settings, &peers, peer);
                        }
                    });
            });
        if let Some(pairing) = self.pairing.as_mut() {
            if pairing.show(ctx, &self.core) {
                self.pairing = None;
            }
        }
        if let Some(settings) = self.settings.as_mut() {
            if settings.show(ctx, &self.core, &self.work) {
                self.settings = None;
            }
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect::<Vec<_>>()
        });
        if !dropped.is_empty() {
            match selected(&peers, self.selected.as_deref()) {
                Some(peer) if peer.connected && !settings.paused => {
                    for path in dropped {
                        self.core.send_file(peer.id.clone(), path);
                    }
                }
                _ => self.notify("Connect a computer and resume sharing to send files."),
            }
        }
        self.capture_screenshot(ctx);
    }
}

fn texture(ctx: &Context, name: &str, png: &[u8]) -> TextureHandle {
    let image = image::load_from_memory(png)
        .expect("embedded PNG")
        .into_rgba8();
    ctx.load_texture(
        name,
        ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    )
}

fn selected<'a>(peers: &'a [PeerView], id: Option<&str>) -> Option<&'a PeerView> {
    peers
        .iter()
        .find(|p| Some(p.id.as_str()) == id)
        .or_else(|| peers.iter().find(|p| p.connected))
        .or_else(|| peers.first())
}

fn feature(ui: &mut Ui, title: &str, on: bool, enabled: bool) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).font(semibold(16.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut value = on;
            let state = if on { "Enabled" } else { "Disabled" };
            let label = if enabled {
                RichText::new(state)
            } else {
                RichText::new(state).color(MUTED)
            };
            let response = ui.add_enabled(enabled, egui::Checkbox::new(&mut value, label));
            focus(ui, &response);
            changed = response.changed();
        });
    });
    changed
}

pub(super) fn format_bytes_progress(downloaded: u64, total: Option<u64>) -> String {
    let mb = |b: u64| b as f64 / (1024.0 * 1024.0);
    match total {
        Some(total) if total > 0 => format!("{:.1} / {:.1} MB", mb(downloaded), mb(total)),
        _ => format!("{:.1} MB", mb(downloaded)),
    }
}

fn open_window(ctx: &Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

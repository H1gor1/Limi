//! Share a mouse, keyboard, clipboard, and files across computers on a local network.
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

mod audio;
mod clip;
mod config;
mod core;
mod input;
mod platform;
mod proto;
mod selftest;
mod tray;
mod ui;
mod updater;

use std::sync::Arc;

/// Parse xrandr geometry, with optional physical dimensions such as "1920/344x1080/194+0+0".
#[cfg(target_os = "linux")]
fn parse_geom(tok: &str) -> Option<config::Mon> {
    let first = tok.find(['+', '-'])?;
    let (size, coordinates) = tok.split_at(first);
    let second = coordinates[1..].find(['+', '-'])? + 1;
    let (x, y) = coordinates.split_at(second);
    let x: i32 = x.parse().ok()?;
    let y: i32 = y.parse().ok()?;
    let (w, h) = size.split_once('x')?;
    let w: i32 = w.split('/').next()?.parse().ok()?;
    let h: i32 = h.split('/').next()?.parse().ok()?;
    (w > 100 && h > 100).then_some([x, y, w, h])
}

/// Detect desktop monitors with xrandr, including via XWayland when available.
#[cfg(target_os = "linux")]
pub fn detect_monitors() -> Vec<config::Mon> {
    let run = |args: &[&str]| {
        std::process::Command::new("xrandr")
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    };
    let mut mons = vec![];
    if let Some(text) = run(&["--listmonitors"]) {
        for line in text.lines().skip(1) {
            if let Some(m) = line.split_whitespace().find_map(parse_geom) {
                mons.push(m);
            }
        }
    }
    if mons.is_empty() {
        if let Some(text) = run(&["--current"]) {
            for line in text.lines().filter(|l| l.contains(" connected")) {
                if let Some(m) = line.split_whitespace().find_map(parse_geom) {
                    mons.push(m);
                }
            }
        }
    }
    mons
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn detect_monitors() -> Vec<config::Mon> {
    input::monitors()
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let screenshot = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from);

    if let Some(i) = args.iter().position(|a| a == "--selftest") {
        let dir = args
            .get(i + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("limi-selftest"));
        std::process::exit(selftest::run(dir));
    }
    let cfg = config::Config::load_or_create();
    let core = core::Core::new(cfg);
    let s = core.settings();
    let detected = detect_monitors();
    if s.screen_w > 0 && s.screen_h > 0 {
        core.set_my_screen(s.screen_w, s.screen_h);
    } else if !detected.is_empty() {
        core.set_my_monitors(detected.clone());
    }

    let mut workers = Vec::new();
    if screenshot.is_none() {
        core.start();
        clip::start(core.clone());
        workers.extend(audio::start(core.clone()));
        workers.extend(input::start(core.clone()));
    } else {
        let (ok, msg) = input::permission_report();
        core.input_ok
            .store(ok, std::sync::atomic::Ordering::Relaxed);
        *core.input_status.lock().unwrap() = msg;
    }

    let icon = image::load_from_memory(include_bytes!("../assets/limi-brand.png"))
        .expect("embedded PNG icon")
        .thumbnail(128, 128)
        .into_rgba8();
    let icon = egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Limi")
        .with_app_id("limi")
        .with_icon(icon)
        .with_inner_size([1000.0, 680.0])
        .with_min_inner_size([470.0, 500.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let is_screenshot = screenshot.is_some();
    if !is_screenshot {
        updater::prepare_on_startup();
    }
    let updater = Arc::new(updater::Updater::new());
    let relaunch = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let detected_known = !detected.is_empty() || (s.screen_w > 0);
    let app_core = Arc::clone(&core);
    let app_updater = Arc::clone(&updater);
    let app_relaunch = Arc::clone(&relaunch);
    let result = eframe::run_native(
        "Limi",
        options,
        Box::new(move |cc| {
            Ok(Box::new(ui::App::new(
                cc,
                app_core,
                screenshot,
                detected_known,
                app_updater,
                app_relaunch,
            )))
        }),
    );
    core.shutdown();
    for worker in workers {
        let _ = worker.join();
    }
    if !is_screenshot {
        if let Err(error) =
            updater::apply_pending_on_exit(relaunch.load(std::sync::atomic::Ordering::Acquire))
        {
            eprintln!("[limi] Could not apply pending update: {error}");
        }
    }
    result
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::parse_geom;

    #[test]
    fn parses_xrandr_geometry_with_mm_sizes_and_negative_offsets() {
        assert_eq!(
            parse_geom("1920/344x1080/194-1920+20"),
            Some([-1920, 20, 1920, 1080])
        );
        assert_eq!(parse_geom("2560x1440+0-1440"), Some([0, -1440, 2560, 1440]));
    }

    #[test]
    fn skips_invalid_or_unusable_xrandr_geometry() {
        for token in ["connected", "1920x1080+0", "1920xbogus+0+0", "100x1080+0+0"] {
            assert_eq!(parse_geom(token), None, "{token}");
        }
    }
}

use crossbeam_channel::{bounded, Receiver};
use egui::Context;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
#[cfg(not(target_os = "macos"))]
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

#[derive(Clone, Copy)]
pub enum Action {
    Open,
    TogglePause,
    TakeBack,
    Pair,
    Quit,
}

impl Action {
    fn id(self) -> &'static str {
        match self {
            Self::Open => "limi.open",
            Self::TogglePause => "limi.pause",
            Self::TakeBack => "limi.take-back",
            Self::Pair => "limi.pair",
            Self::Quit => "limi.quit",
        }
    }

    fn item(self, title: &str, enabled: bool) -> MenuItem {
        MenuItem::with_id(self.id(), title, enabled, None)
    }
}

pub struct Tray {
    _icon: TrayIcon,
    pause: MenuItem,
    take_back: MenuItem,
    actions: Receiver<Action>,
    paused: bool,
    has_focus: bool,
}

impl Tray {
    // Creation runs inside the native GUI event loop, including on macOS.
    pub fn start(ctx: &Context, paused: bool, has_focus: bool) -> Result<Self, String> {
        let menu = Menu::new();
        let open = Action::Open.item("Abrir Limi", true);
        let pause = Action::TogglePause.item(pause_label(paused), true);
        let take_back = Action::TakeBack.item("Trazer mouse e teclado de volta", has_focus);
        let pair = Action::Pair.item("Adicionar computador…", true);
        let divider = PredefinedMenuItem::separator();
        let quit = Action::Quit.item("Sair do Limi", true);
        menu.append_items(&[&open, &pause, &take_back, &pair, &divider, &quit])
            .map_err(|e| e.to_string())?;

        // macOS template images use black and alpha; AppKit adapts them to the menu bar.
        #[cfg(target_os = "macos")]
        let icon_bytes = include_bytes!("../assets/limi-tray-template.png");
        #[cfg(not(target_os = "macos"))]
        let icon_bytes = include_bytes!("../assets/bandeja.png");
        let rgba = image::load_from_memory(icon_bytes)
            .map_err(|e| e.to_string())?
            .into_rgba8();
        let (w, h) = rgba.dimensions();
        let icon = Icon::from_rgba(rgba.into_raw(), w, h).map_err(|e| e.to_string())?;
        let builder = TrayIconBuilder::new()
            .with_id("limi")
            .with_menu(Box::new(menu))
            .with_tooltip("Limi");
        #[cfg(target_os = "linux")]
        let builder = builder.with_title("Limi");
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon).with_autosave_name("limi");
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon).with_menu_on_left_click(false);
        let icon = builder.build().map_err(|e| e.to_string())?;

        let (tx, actions) = bounded(16);
        let menu_tx = tx.clone();
        let menu_ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            for action in [
                Action::Open,
                Action::TogglePause,
                Action::TakeBack,
                Action::Pair,
                Action::Quit,
            ] {
                if event.id().as_ref() == action.id() {
                    if menu_tx.try_send(action).is_ok() {
                        menu_ctx.request_repaint();
                    }
                    break;
                }
            }
        }));

        #[cfg(not(target_os = "macos"))]
        {
            let ctx = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |event| {
                if matches!(event, TrayIconEvent::Click { id, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } if id.as_ref() == "limi")
                    && tx.try_send(Action::Open).is_ok()
                {
                    ctx.request_repaint();
                }
            }));
        }

        Ok(Self {
            _icon: icon,
            pause,
            take_back,
            actions,
            paused,
            has_focus,
        })
    }

    pub fn next(&self) -> Option<Action> {
        self.actions.try_recv().ok()
    }

    pub fn sync(&mut self, paused: bool, has_focus: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.pause.set_text(pause_label(paused));
        }
        if has_focus != self.has_focus {
            self.has_focus = has_focus;
            self.take_back.set_enabled(has_focus);
        }
    }
}

fn pause_label(paused: bool) -> &'static str {
    if paused {
        "Retomar compartilhamento"
    } else {
        "Pausar compartilhamento"
    }
}

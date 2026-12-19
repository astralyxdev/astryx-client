//! Windows: an icon in the notification area (a shield, filled when
//! connected) with the same menu as on macOS. A left click opens Astryx.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use super::{TrayCommand, TrayState, TrayStatus};

/// Which command each item of the current menu sends.
type Commands = Arc<Mutex<HashMap<MenuId, TrayCommand>>>;

pub struct Tray {
    icon: TrayIcon,
    commands: Commands,
    shown: Option<TrayState>,
}

impl Tray {
    /// Adds the icon (main thread: Windows ties it to this thread's
    /// message loop, which GPUI runs).
    pub fn new() -> Option<(Tray, UnboundedReceiver<TrayCommand>)> {
        let (sender, receiver) = unbounded();
        let commands: Commands = Arc::default();
        {
            let (sender, commands) = (sender.clone(), commands.clone());
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                let command = commands.lock().ok().and_then(|c| c.get(event.id()).cloned());
                if let Some(command) = command {
                    let _ = sender.unbounded_send(command);
                }
            }));
        }
        {
            let sender: UnboundedSender<TrayCommand> = sender;
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = sender.unbounded_send(TrayCommand::Open);
                }
            }));
        }
        let icon = TrayIconBuilder::new()
            .with_icon(shield(TrayStatus::Off, crate::theme::Tint::default()))
            .with_tooltip("Astryx")
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        Some((
            Tray {
                icon,
                commands,
                shown: None,
            },
            receiver,
        ))
    }

    /// Shows `state`, rebuilding the menu only when something changed.
    pub fn update(&mut self, state: TrayState) {
        if self.shown.as_ref() == Some(&state) {
            return;
        }
        if self.shown.as_ref().is_none_or(|s| s.status != state.status || s.tint != state.tint) {
            let _ = self.icon.set_icon(Some(shield(state.status, state.tint)));
        }
        let _ = self.icon.set_tooltip(Some(format!("Astryx · {}", state.summary)));
        let mut commands = HashMap::new();
        let menu = build_menu(&state, &mut commands);
        if let Ok(mut current) = self.commands.lock() {
            *current = commands;
        }
        self.icon.set_menu(Some(Box::new(menu)));
        self.shown = Some(state);
    }
}

fn build_menu(state: &TrayState, commands: &mut HashMap<MenuId, TrayCommand>) -> Menu {
    let menu = Menu::new();
    let mut item = |text: &str, command: Option<TrayCommand>, checked: Option<bool>| -> Box<dyn IsMenuItem> {
        match checked {
            Some(checked) => {
                let item = CheckMenuItem::new(text, command.is_some(), checked, None);
                if let Some(command) = command {
                    commands.insert(item.id().clone(), command);
                }
                Box::new(item)
            }
            None => {
                let item = MenuItem::new(text, command.is_some(), None);
                if let Some(command) = command {
                    commands.insert(item.id().clone(), command);
                }
                Box::new(item)
            }
        }
    };

    let _ = menu.append(item(&state.summary, None, None).as_ref());
    match state.status {
        TrayStatus::Off => {
            if let Some(server) = state.groups.iter().flat_map(|(_, s)| s).find(|s| s.current) {
                let label = format!("Connect to {}", server.name);
                let _ = menu.append(item(&label, Some(TrayCommand::Connect(server.id.clone())), None).as_ref());
            }
        }
        TrayStatus::Connecting | TrayStatus::ProxyOff | TrayStatus::Connected => {
            let label = if state.status == TrayStatus::Connecting { "Cancel" } else { "Disconnect" };
            let _ = menu.append(item(label, Some(TrayCommand::Disconnect), None).as_ref());
        }
    }
    let _ = menu.append(&PredefinedMenuItem::separator());

    let servers = Submenu::new("Servers", true);
    for (source, list) in &state.groups {
        if list.is_empty() {
            continue;
        }
        let section = Submenu::new(source, true);
        for server in list {
            let entry = item(&server.name, Some(TrayCommand::Connect(server.id.clone())), Some(server.current));
            let _ = section.append(entry.as_ref());
        }
        let _ = servers.append(&section);
    }
    let _ = menu.append(&servers);

    let rules = Submenu::new("Traffic rules", true);
    let none_active = !state.rule_sets.iter().any(|(_, _, active)| *active);
    let _ = rules.append(item("Everything through the server", Some(TrayCommand::UseRules(None)), Some(none_active)).as_ref());
    if !state.rule_sets.is_empty() {
        let _ = rules.append(&PredefinedMenuItem::separator());
    }
    for (id, name, active) in &state.rule_sets {
        let _ = rules.append(item(name, Some(TrayCommand::UseRules(Some(id.clone()))), Some(*active)).as_ref());
    }
    let _ = menu.append(&rules);

    let modes = Submenu::new("Mode", true);
    let _ = modes.append(item("TUN: every app", Some(TrayCommand::SetTun(true)), Some(state.tun)).as_ref());
    let _ = modes.append(item("System proxy", Some(TrayCommand::SetTun(false)), Some(!state.tun)).as_ref());
    let _ = menu.append(&modes);

    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(item("Open Astryx", Some(TrayCommand::Open), None).as_ref());
    let _ = menu.append(item("Quit Astryx", Some(TrayCommand::Quit), None).as_ref());
    menu
}

/// A 32 × 32 shield: filled when connected, an outline when off,
/// half-filled while connecting.
fn shield(status: TrayStatus, tint: crate::theme::Tint) -> Icon {
    const SIZE: usize = 32;
    let [_, r, g, b] = tint.rgb().to_be_bytes();
    let (fill, alpha) = match status {
        TrayStatus::ProxyOff => ([0xe8, 0xb0, 0x4a], 255),
        TrayStatus::Connected => ([r, g, b], 255),
        TrayStatus::Connecting => ([r, g, b], 150),
        TrayStatus::Off => ([0xec, 0xeb, 0xe6], 0),
    };
    let outline = [0xec, 0xeb, 0xe6];
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    // The shield's half-width at each row: straight sides, then a curve to
    // the point at the bottom.
    let half = |y: f32| -> f32 {
        let y = y / SIZE as f32;
        if y < 0.12 || y > 0.94 {
            -1.
        } else if y < 0.55 {
            12.
        } else {
            12. * (1. - ((y - 0.55) / 0.39).powf(1.6))
        }
    };
    for y in 0..SIZE {
        let w = half(y as f32 + 0.5);
        for x in 0..SIZE {
            let dx = (x as f32 + 0.5 - SIZE as f32 / 2.).abs();
            let i = (y * SIZE + x) * 4;
            if w < 0. || dx > w {
                continue;
            }
            let edge = w - dx < 2.2 || (y as f32) < 0.12 * SIZE as f32 + 2.2 || half(y as f32 + 2.7) < 0.;
            let (color, a) = if edge { (outline, 255) } else { (fill, alpha) };
            if a > 0 {
                rgba[i..i + 3].copy_from_slice(&color);
                rgba[i + 3] = a;
            }
        }
    }
    Icon::from_rgba(rgba, SIZE as u32, SIZE as u32).expect("valid icon size")
}

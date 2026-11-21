//! The menu bar item: the connection's state at a glance (a shield that
//! fills when connected) and a menu to pick a server or rule set, connect,
//! disconnect, open or quit. Its clicks come back to the app as commands.

use std::cell::RefCell;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{NSObject, NSString};

#[derive(Clone, Debug, PartialEq)]
pub enum TrayCommand {
    Connect(String),
    Disconnect,
    UseRules(Option<String>),
    SetTun(bool),
    Open,
    Quit,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TrayStatus {
    Off,
    Connecting,
    Connected,
}

#[derive(Clone, PartialEq)]
pub struct TrayServer {
    pub id: String,
    pub name: String,
    /// The server Astryx is (or would be) connected to.
    pub current: bool,
}

#[derive(Clone, PartialEq)]
pub struct TrayState {
    pub status: TrayStatus,
    /// "Connected to … · 1.2.3.4 NL", or "Not connected".
    pub summary: String,
    /// Servers by source: (source name, its servers).
    pub groups: Vec<(String, Vec<TrayServer>)>,
    /// Rule sets: (id, name, in use).
    pub rule_sets: Vec<(String, String, bool)>,
    /// Routing every app through TUN (else the system proxy).
    pub tun: bool,
}

pub struct TrayTargetIvars {
    sender: UnboundedSender<TrayCommand>,
    /// What each menu item does, by its tag.
    commands: RefCell<Vec<TrayCommand>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the ivars need no
    // special Drop handling.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AstryxTrayTarget"]
    #[ivars = TrayTargetIvars]
    struct TrayTarget;

    impl TrayTarget {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: Option<&AnyObject>) {
            let Some(sender) = sender else {
                return;
            };
            // SAFETY: only NSMenuItems use this action, and `tag` is theirs.
            let tag: isize = unsafe { msg_send![sender, tag] };
            let command = self.ivars().commands.borrow().get(tag as usize).cloned();
            if let Some(command) = command {
                self.ivars().sender.unbounded_send(command).ok();
            }
        }
    }
);

pub struct Tray {
    main_thread: MainThreadMarker,
    item: Retained<NSStatusItem>,
    target: Retained<TrayTarget>,
    shown: Option<TrayState>,
}

impl Tray {
    /// Adds the menu bar item. Main thread only (else none).
    pub fn new() -> Option<(Tray, UnboundedReceiver<TrayCommand>)> {
        let main_thread = MainThreadMarker::new()?;
        let (sender, receiver) = unbounded();
        let target = TrayTarget::alloc(main_thread).set_ivars(TrayTargetIvars {
            sender,
            commands: RefCell::new(Vec::new()),
        });
        // SAFETY: NSObject's init.
        let target: Retained<TrayTarget> = unsafe { msg_send![super(target), init] };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        Some((
            Tray {
                main_thread,
                item,
                target,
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
        let symbol = match state.status {
            TrayStatus::Off => "shield",
            TrayStatus::Connecting => "bolt.shield",
            TrayStatus::Connected => "bolt.shield.fill",
        };
        if let Some(button) = self.item.button(self.main_thread) {
            if let Some(image) = symbol_image(symbol, "Astryx") {
                button.setImage(Some(&image));
            }
            button.setToolTip(Some(&NSString::from_str(&format!("Astryx · {}", state.summary))));
        }
        let menu = self.build_menu(&state);
        self.item.setMenu(Some(&menu));
        self.shown = Some(state);
    }

    fn build_menu(&self, state: &TrayState) -> Retained<NSMenu> {
        let mtm = self.main_thread;
        let mut commands = Vec::new();
        let menu = NSMenu::new(mtm);

        let status = self.entry(&state.summary, status_symbol(state.status), None, &mut commands);
        menu.addItem(&status);
        match state.status {
            TrayStatus::Off => {
                let current = state.groups.iter().flat_map(|(_, s)| s).find(|s| s.current);
                if let Some(server) = current {
                    let connect = format!("Connect to {}", server.name);
                    menu.addItem(&self.entry(&connect, "bolt.fill", Some(TrayCommand::Connect(server.id.clone())), &mut commands));
                }
            }
            TrayStatus::Connecting | TrayStatus::Connected => {
                let label = if state.status == TrayStatus::Connecting { "Cancel" } else { "Disconnect" };
                menu.addItem(&self.entry(label, "bolt.slash", Some(TrayCommand::Disconnect), &mut commands));
            }
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        // Servers ▸ (a section per source ▸ its servers)
        let servers = NSMenu::new(mtm);
        for (source, list) in &state.groups {
            if list.is_empty() {
                continue;
            }
            let section = NSMenu::new(mtm);
            for server in list {
                let item = self.entry(&server.name, "globe", Some(TrayCommand::Connect(server.id.clone())), &mut commands);
                if server.current {
                    item.setState(NSControlStateValueOn);
                }
                section.addItem(&item);
            }
            let holder = self.entry(source, "cloud", None, &mut commands);
            holder.setEnabled(true);
            holder.setSubmenu(Some(&section));
            servers.addItem(&holder);
        }
        let servers_item = self.entry("Servers", "server.rack", None, &mut commands);
        servers_item.setEnabled(true);
        servers_item.setSubmenu(Some(&servers));
        menu.addItem(&servers_item);

        // Traffic rules ▸
        let rules = NSMenu::new(mtm);
        let everything = self.entry(
            "Everything through the server",
            "arrow.triangle.branch",
            Some(TrayCommand::UseRules(None)),
            &mut commands,
        );
        if !state.rule_sets.iter().any(|(_, _, active)| *active) {
            everything.setState(NSControlStateValueOn);
        }
        rules.addItem(&everything);
        if !state.rule_sets.is_empty() {
            rules.addItem(&NSMenuItem::separatorItem(mtm));
        }
        for (id, name, active) in &state.rule_sets {
            let item = self.entry(name, "slider.horizontal.3", Some(TrayCommand::UseRules(Some(id.clone()))), &mut commands);
            if *active {
                item.setState(NSControlStateValueOn);
            }
            rules.addItem(&item);
        }
        let rules_item = self.entry("Traffic rules", "slider.horizontal.3", None, &mut commands);
        rules_item.setEnabled(true);
        rules_item.setSubmenu(Some(&rules));
        menu.addItem(&rules_item);

        // Mode ▸
        let modes = NSMenu::new(mtm);
        let tun = self.entry("TUN: every app", "network", Some(TrayCommand::SetTun(true)), &mut commands);
        let proxy = self.entry("System proxy", "globe", Some(TrayCommand::SetTun(false)), &mut commands);
        if state.tun {
            tun.setState(NSControlStateValueOn);
        } else {
            proxy.setState(NSControlStateValueOn);
        }
        modes.addItem(&tun);
        modes.addItem(&proxy);
        let modes_item = self.entry("Mode", "point.3.connected.trianglepath.dotted", None, &mut commands);
        modes_item.setEnabled(true);
        modes_item.setSubmenu(Some(&modes));
        menu.addItem(&modes_item);

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&self.entry("Open Astryx", "macwindow", Some(TrayCommand::Open), &mut commands));
        menu.addItem(&self.entry("Quit Astryx", "power", Some(TrayCommand::Quit), &mut commands));

        *self.target.ivars().commands.borrow_mut() = commands;
        menu
    }

    /// A menu item with an SF Symbol; with a command it's clickable.
    fn entry(&self, title: &str, symbol: &str, command: Option<TrayCommand>, commands: &mut Vec<TrayCommand>) -> Retained<NSMenuItem> {
        let action: Option<Sel> = command.is_some().then(|| sel!(pick:));
        // SAFETY: a fresh item; its action is one TrayTarget answers.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.main_thread),
                &NSString::from_str(title),
                action,
                &NSString::from_str(""),
            )
        };
        match command {
            Some(command) => {
                item.setTag(commands.len() as isize);
                commands.push(command);
                // SAFETY: the target lives as long as the tray.
                unsafe { item.setTarget(Some(&self.target)) };
            }
            None => item.setEnabled(false),
        }
        if let Some(image) = symbol_image(symbol, title) {
            item.setImage(Some(&image));
        }
        item
    }
}

fn status_symbol(status: TrayStatus) -> &'static str {
    match status {
        TrayStatus::Off => "circle",
        TrayStatus::Connecting => "circle.dotted",
        TrayStatus::Connected => "checkmark.circle.fill",
    }
}

/// An SF Symbol as a template image (macOS tints it for the menu bar).
fn symbol_image(name: &str, description: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(description)),
    )?;
    image.setTemplate(true);
    Some(image)
}

impl Drop for Tray {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

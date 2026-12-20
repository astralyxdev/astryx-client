//! What right-clicking each part of the app offers.

use gpui::{ClipboardItem, Context, Entity, Pixels, Point};

use super::menu::{self, MenuEntry};
use super::{AstryxApp, Source};
use crate::log;
use crate::proxy::Connection;
use crate::proxy::store::Subscription;
use crate::ui::Icon;
use crate::ui::text_input::TextInput;

impl AstryxApp {
    /// The sidebar's and the server area's empty space.
    pub(super) fn general_menu(&self) -> Vec<MenuEntry> {
        let mut entries = vec![
            menu::item("Create server…", Icon::Server, |this, window, cx| this.open_admin(window, cx)),
            menu::item("Manage servers…", Icon::Terminal, |this, window, cx| this.manage_hosts(window, cx)),
            menu::item("Add existing server…", Icon::Plus, |this, window, cx| this.open_add(window, cx)),
            menu::item("New rule set", Icon::Rules, |this, _, cx| this.new_rule_set(cx)),
        ];
        if self.store.subscriptions.is_empty() || !self.updating.is_empty() {
            entries.push(menu::disabled("Update all subscriptions", Icon::Refresh));
        } else {
            entries.push(menu::item("Update all subscriptions", Icon::Refresh, |this, _, cx| {
                this.update_all(cx)
            }));
        }
        entries.push(MenuEntry::Separator);
        entries.push(menu::label("Route traffic with"));
        let tun = self.displayed_tun();
        entries.push(menu::item(
            if tun { "TUN, every app  ✓" } else { "TUN, every app" },
            Icon::Zap,
            |this, _, cx| this.set_tun_mode(true, cx),
        ));
        entries.push(menu::item(
            if tun { "System proxy" } else { "System proxy  ✓" },
            Icon::Globe,
            |this, _, cx| this.set_tun_mode(false, cx),
        ));
        entries.push(MenuEntry::Separator);
        entries.push(menu::item(
            if self.store.dev_mode { "Hide logs" } else { "Show logs" },
            Icon::Terminal,
            |this, _, cx| this.set_dev_mode(!this.store.dev_mode, cx),
        ));
        entries
    }

    pub(super) fn subscription_menu(&self, s: &Subscription) -> Vec<MenuEntry> {
        let (show, update, url, remove) = (s.id.clone(), s.id.clone(), s.url.clone(), s.id.clone());
        vec![
            menu::item("Show servers", Icon::Grid, move |this, _, cx| {
                this.source = Source::Subscription(show.clone());
                cx.notify();
            }),
            if self.updating.contains(&s.id) {
                menu::disabled("Updating…", Icon::Refresh)
            } else {
                menu::item("Update", Icon::Refresh, move |this, _, cx| this.update_subscription(update.clone(), cx))
            },
            {
                let rename = s.id.clone();
                menu::item("Rename", Icon::Mask, move |this, window, cx| {
                    this.start_rename(super::rename::Renaming::Subscription(rename.clone()), window, cx)
                })
            },
            menu::item("Copy URL", Icon::Copy, move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))
            }),
            MenuEntry::Separator,
            menu::danger("Remove", Icon::Trash, move |this, _, cx| this.remove_subscription(&remove, cx)),
        ]
    }

    pub(super) fn server_menu(&self, server: &Connection, removable: bool) -> Vec<MenuEntry> {
        let current = self.tunnel.server.as_ref().is_some_and(|s| s.id == server.id);
        let connected = current && self.is_connected();
        let id = server.id.clone();
        let link = server.uri.clone();
        let address = server.endpoint();
        let mut entries = vec![if current && self.tunnel.status == super::footer::Status::Connecting {
            menu::item("Cancel", Icon::X, |this, _, cx| this.disconnect(cx))
        } else if connected {
            menu::item("Disconnect", Icon::Unplug, |this, _, cx| this.disconnect(cx))
        } else {
            menu::item("Connect", Icon::Zap, move |this, _, cx| this.select_server(id.clone(), cx))
        }];
        let star = server.id.clone();
        entries.push(if self.is_favorite(&server.id) {
            menu::item("Remove from favourites", Icon::Star, move |this, _, cx| this.toggle_favorite(&star, cx))
        } else {
            menu::item("Add to favourites", Icon::StarFilled, move |this, _, cx| this.toggle_favorite(&star, cx))
        });
        entries.push(menu::item("Copy link", Icon::Link, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
        }));
        entries.push(menu::item("Copy address", Icon::Copy, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(address.clone()))
        }));
        if removable {
            let remove = server.id.clone();
            entries.push(MenuEntry::Separator);
            entries.push(menu::danger("Remove", Icon::Trash, move |this, _, cx| {
                this.edit_servers(|store| store.remove_manual(&remove), cx);
                this.save();
                cx.notify();
            }));
        }
        entries
    }

    /// Cut, copy and paste for a text field.
    pub(super) fn input_menu(&mut self, input: Entity<TextInput>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let has_selection = input.read(cx).can_copy();
        let (cut, copy, paste, all) = (input.clone(), input.clone(), input.clone(), input);
        let entries = vec![
            if has_selection {
                menu::item("Cut", Icon::Copy, move |_, window, cx| {
                    cut.update(cx, |input, cx| input.cut_selection(window, cx))
                })
            } else {
                menu::disabled("Cut", Icon::Copy)
            },
            if has_selection {
                menu::item("Copy", Icon::Copy, move |_, _, cx| copy.update(cx, |input, cx| input.copy_selection(cx)))
            } else {
                menu::disabled("Copy", Icon::Copy)
            },
            menu::item("Paste", Icon::Plus, move |_, window, cx| {
                paste.update(cx, |input, cx| input.paste_clipboard(window, cx))
            }),
            MenuEntry::Separator,
            menu::item("Select all", Icon::Check, move |_, _, cx| {
                all.update(cx, |input, cx| input.select_everything(cx))
            }),
        ];
        self.show_menu(position, entries, cx);
    }

    pub(super) fn logs_menu(&self) -> Vec<MenuEntry> {
        vec![
            menu::item("Copy all", Icon::Copy, |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(log::as_text()))
            }),
            menu::item("Clear", Icon::Trash, |this, _, cx| {
                log::clear();
                this.logs_seen = log::version();
                cx.notify();
            }),
            MenuEntry::Separator,
            menu::item("Hide logs", Icon::X, |this, _, cx| this.set_dev_mode(false, cx)),
        ]
    }

    pub(super) fn footer_menu(&self) -> Vec<MenuEntry> {
        let mut entries = vec![menu::item("Disconnect", Icon::Unplug, |this, _, cx| this.disconnect(cx))];
        if let Some(port) = self.proxy_port() {
            let address = format!("127.0.0.1:{port}");
            entries.push(menu::item(format!("Copy proxy address ({address})"), Icon::Copy, move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(address.clone()))
            }));
        }
        if let Some(server) = self.tunnel.server.clone() {
            let id = server.id.clone();
            entries.push(menu::item("Show server", Icon::Grid, move |this, _, cx| {
                this.server_search.update(cx, |input, cx| input.clear(cx));
                this.source = this.source_of(&id);
                cx.notify();
            }));
        }
        entries
    }

    /// The sidebar entry a server belongs to.
    fn source_of(&self, server_id: &str) -> Source {
        if self.store.manual.iter().any(|c| c.id == server_id) {
            return Source::Manual;
        }
        self.store
            .subscriptions
            .iter()
            .find(|s| s.connections.iter().any(|c| c.id == server_id))
            .map(|s| Source::Subscription(s.id.clone()))
            .unwrap_or(Source::All)
    }
}

//! Right-click menus, from gpui-kit, typed for this app.

use gpui::{AnyElement, Context, Pixels, Point, SharedString, Window};
use gpui_kit::menu::{self as kit, HasMenu};

use super::AstryxApp;
use crate::ui::Icon;

pub type MenuEntry = kit::MenuEntry<AstryxApp>;
pub type ContextMenu = kit::ContextMenu<AstryxApp>;

pub fn item(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut AstryxApp, &mut Window, &mut Context<AstryxApp>) + 'static,
) -> MenuEntry {
    kit::item(label, glyph, action)
}

pub fn danger(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut AstryxApp, &mut Window, &mut Context<AstryxApp>) + 'static,
) -> MenuEntry {
    kit::danger(label, glyph, action)
}

pub fn disabled(label: impl Into<SharedString>, glyph: Icon) -> MenuEntry {
    kit::disabled(label, glyph)
}

pub fn label(text: impl Into<SharedString>) -> MenuEntry {
    kit::label(text)
}

impl HasMenu for AstryxApp {
    fn menu_slot(&mut self) -> &mut Option<ContextMenu> {
        &mut self.menu
    }
}

impl AstryxApp {
    pub(super) fn show_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        HasMenu::show_menu(self, position, entries, cx)
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        HasMenu::close_menu(self, cx)
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.menu.as_ref().map(|menu| kit::render(menu, cx))
    }
}

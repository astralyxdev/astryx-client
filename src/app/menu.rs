//! Right-click menus: one at a time, floating where the click was, closed
//! by choosing an item, clicking elsewhere, or Escape.

use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels, Point, SharedString,
    Window, anchored, deferred, div, prelude::*, px,
};

use super::AstryxApp;
use crate::theme::{self, color};
use crate::ui::{Icon, icon};

pub type MenuAction = Rc<dyn Fn(&mut AstryxApp, &mut Window, &mut Context<AstryxApp>)>;

pub enum MenuEntry {
    Item {
        label: SharedString,
        icon: Option<Icon>,
        danger: bool,
        /// None: shown but not clickable.
        action: Option<MenuAction>,
    },
    Label(SharedString),
    Separator,
}

pub fn item(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut AstryxApp, &mut Window, &mut Context<AstryxApp>) + 'static,
) -> MenuEntry {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: false,
        action: Some(Rc::new(action)),
    }
}

pub fn danger(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut AstryxApp, &mut Window, &mut Context<AstryxApp>) + 'static,
) -> MenuEntry {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: true,
        action: Some(Rc::new(action)),
    }
}

pub fn disabled(label: impl Into<SharedString>, glyph: Icon) -> MenuEntry {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: false,
        action: None,
    }
}

pub fn label(text: impl Into<SharedString>) -> MenuEntry {
    MenuEntry::Label(text.into())
}

pub struct ContextMenu {
    position: Point<Pixels>,
    entries: Vec<MenuEntry>,
}

impl AstryxApp {
    pub(super) fn show_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some(ContextMenu { position, entries });
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let entries = menu.entries.iter().enumerate().map(|(i, entry)| match entry {
            MenuEntry::Separator => div()
                .my(px(4.))
                .mx(px(6.))
                .h(px(1.))
                .bg(color(theme::BORDER))
                .into_any_element(),
            MenuEntry::Label(text) => div()
                .px(px(10.))
                .pt(px(6.))
                .pb(px(3.))
                .font_family(theme::MONO)
                .text_size(px(10.))
                .text_color(color(theme::SUBTLE))
                .child(text.to_uppercase())
                .into_any_element(),
            MenuEntry::Item { label, icon: glyph, danger, action } => {
                let enabled = action.is_some();
                let fg = if !enabled {
                    color(theme::SUBTLE)
                } else if *danger {
                    color(theme::DANGER)
                } else {
                    color(theme::TEXT)
                };
                let action = action.clone();
                div()
                    .id(("menu-item", i))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .h(px(28.))
                    .px(px(9.))
                    .rounded(px(5.))
                    .text_size(px(12.5))
                    .text_color(fg)
                    .when_some(*glyph, |row, glyph| {
                        row.child(icon(glyph, 13.).text_color(if *danger && enabled {
                            color(theme::DANGER)
                        } else {
                            color(theme::MUTED)
                        }))
                    })
                    .child(label.clone())
                    .when_some(action, |row, action| {
                        row.cursor_pointer()
                            .hover(move |s| {
                                s.bg(if *danger {
                                    color(theme::DANGER).opacity(0.12)
                                } else {
                                    color(theme::HOVER)
                                })
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.menu = None;
                                action(this, window, cx);
                                cx.notify();
                            }))
                    })
                    .into_any_element()
            }
        });

        let panel = div()
            .id("context-menu")
            .min_w(px(196.))
            .p(px(4.))
            .flex()
            .flex_col()
            .rounded(px(9.))
            .bg(color(theme::RAISED))
            .border_1()
            .border_color(color(theme::BORDER_STRONG))
            .shadow_lg()
            .occlude()
            .children(entries);

        Some(
            deferred(
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_menu(cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_menu(cx)),
                    )
                    .child(
                        anchored()
                            .position(menu.position)
                            .snap_to_window_with_margin(px(8.))
                            .child(panel),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

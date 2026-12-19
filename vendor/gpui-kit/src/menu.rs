//! Right-click menus for any view: one at a time, floating where the click
//! was, closed by choosing an item, clicking elsewhere, or Escape (the view
//! handles Escape by calling [`HasMenu::close_menu`]).
//!
//! ```ignore
//! struct MyView { menu: Option<ContextMenu<MyView>> }
//! impl HasMenu for MyView {
//!     fn menu_slot(&mut self) -> &mut Option<ContextMenu<Self>> { &mut self.menu }
//! }
//! // on right-click:
//! view.show_menu(event.position, vec![menu::item("Copy", Icon::Copy, |this, _, cx| …)], cx);
//! // in render:
//! .children(self.menu.as_ref().map(|m| menu::render(m, cx)))
//! ```

use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window, anchored,
    deferred, div, prelude::*, px,
};

use crate::icons::{Icon, icon};
use crate::theme::{self, color};

pub type MenuAction<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

pub enum MenuEntry<V> {
    Item {
        label: SharedString,
        icon: Option<Icon>,
        danger: bool,
        /// None: shown but not clickable.
        action: Option<MenuAction<V>>,
    },
    /// A small heading over the items after it.
    Label(SharedString),
    Separator,
}

pub fn item<V>(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> MenuEntry<V> {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: false,
        action: Some(Rc::new(action)),
    }
}

/// An item in the danger colour (delete, remove).
pub fn danger<V>(
    label: impl Into<SharedString>,
    glyph: Icon,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> MenuEntry<V> {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: true,
        action: Some(Rc::new(action)),
    }
}

pub fn disabled<V>(label: impl Into<SharedString>, glyph: Icon) -> MenuEntry<V> {
    MenuEntry::Item {
        label: label.into(),
        icon: Some(glyph),
        danger: false,
        action: None,
    }
}

pub fn label<V>(text: impl Into<SharedString>) -> MenuEntry<V> {
    MenuEntry::Label(text.into())
}

pub struct ContextMenu<V> {
    pub position: Point<Pixels>,
    pub entries: Vec<MenuEntry<V>>,
}

/// A view that shows context menus: it keeps the open one.
pub trait HasMenu: Sized + 'static {
    fn menu_slot(&mut self) -> &mut Option<ContextMenu<Self>>;

    fn show_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry<Self>>, cx: &mut Context<Self>) {
        *self.menu_slot() = Some(ContextMenu { position, entries });
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu_slot().take().is_some() {
            cx.notify();
        }
    }
}

/// The open menu, drawn above everything (put it last in the view's root).
pub fn render<V: HasMenu>(menu: &ContextMenu<V>, cx: &mut Context<V>) -> AnyElement {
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
        MenuEntry::Item {
            label,
            icon: glyph,
            danger,
            action,
        } => {
            let enabled = action.is_some();
            let fg = if !enabled {
                color(theme::SUBTLE)
            } else if *danger {
                color(theme::DANGER)
            } else {
                color(theme::TEXT)
            };
            let action = action.clone();
            let danger = *danger;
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
                    row.child(icon(glyph, 13.).text_color(if danger && enabled {
                        color(theme::DANGER)
                    } else {
                        color(theme::MUTED)
                    }))
                })
                .child(label.clone())
                .when_some(action, |row, action| {
                    row.cursor_pointer()
                        .hover(move |s| {
                            s.bg(if danger {
                                color(theme::DANGER).opacity(0.12)
                            } else {
                                color(theme::HOVER)
                            })
                        })
                        .on_click(cx.listener(move |this: &mut V, _: &ClickEvent, window, cx| {
                            *this.menu_slot() = None;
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

    deferred(
        div()
            .id("menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut V, _: &MouseDownEvent, _, cx| this.close_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this: &mut V, _: &MouseDownEvent, _, cx| this.close_menu(cx)),
            )
            .child(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            ),
    )
    .with_priority(1)
    .into_any_element()
}

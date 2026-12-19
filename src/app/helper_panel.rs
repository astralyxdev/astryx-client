//! The network helper's panel at the bottom of the sidebar: whether it's
//! installed and running, and buttons to install, start, restart, update or
//! remove it. Each asks macOS for an administrator's password.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, Hsla, div, prelude::*, px};

use super::AstryxApp;
use crate::log;
use crate::proxy::helper::{self, Status};
use crate::theme::{self, color};
use crate::ui::{ButtonKind, button};

#[derive(Clone, Copy)]
pub(super) enum HelperAction {
    Install,
    Start,
    Restart,
    Uninstall,
}

type Action = HelperAction;

impl Action {
    fn busy(self) -> &'static str {
        match self {
            Action::Install => "Installing…",
            Action::Start => "Starting…",
            Action::Restart => "Restarting…",
            Action::Uninstall => "Removing…",
        }
    }
}

pub(super) const WARNING: u32 = 0xe8b04a;

impl AstryxApp {
    pub(super) fn helper_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.tunnel.helper_busy.is_some() {
            return;
        }
        self.tunnel.helper_busy = Some(action.busy());
        self.tunnel.helper_error = None;
        // A TUN connection lives in the helper: it has to reconnect after.
        let reconnect = self.connected_via_tun() || (matches!(action, Action::Install | Action::Start) && self.is_connected());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = match action {
                Action::Install => helper::install(),
                Action::Start => helper::start(),
                Action::Restart => helper::restart(),
                Action::Uninstall => helper::uninstall(),
            };
            (result, helper::status())
        });
        cx.spawn(async move |this, cx| {
            let (result, status) = task.await;
            this.update(cx, |this, cx| {
                this.tunnel.helper_busy = None;
                this.tunnel.helper = Some(status);
                if let Err(e) = result {
                    log::error("helper", e.clone());
                    this.tunnel.helper_error = Some(e);
                }
                if reconnect && this.is_connected() {
                    this.restart_session(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The helper's state in a word, its colour, and a sentence about it.
    pub(super) fn helper_summary(&self) -> (&'static str, Hsla, &'static str) {
        match self.tunnel.helper {
            None => ("Checking…", color(theme::SUBTLE), "Looking for the network helper."),
            Some(Status::Ready) if self.store.tun_mode => (
                "Running",
                color(theme::accent()),
                "The network helper is running in TUN mode.",
            ),
            Some(Status::Ready) => (
                "Running",
                color(theme::accent()),
                "Ready for TUN. Astryx currently uses the system proxy.",
            ),
            Some(Status::UpdateAvailable) => (
                "Update available",
                color(theme::accent()),
                "A newer helper is available. The current version still works.",
            ),
            Some(Status::Stopped) => (
                "Stopped",
                color(WARNING),
                "Installed but not running. Astryx uses the system proxy until it's started.",
            ),
            Some(Status::Outdated) => (
                "Outdated",
                color(WARNING),
                "Installed from another build of Astryx. Update it to use TUN.",
            ),
            Some(Status::Missing) => (
                "Not installed",
                color(theme::SUBTLE),
                "Install it to route every app, not only those that follow the system proxy.",
            ),
        }
    }

    /// The helper's row on the Settings page.
    pub(super) fn render_helper_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.tunnel.helper;
        let (state, dot, detail) = self.helper_summary();
        let actions: Vec<(Action, &str, ButtonKind)> = match status {
            None => vec![],
            Some(Status::Missing) => vec![(Action::Install, "Install", ButtonKind::Primary)],
            Some(Status::Outdated) => vec![
                (Action::Install, "Update", ButtonKind::Primary),
                (Action::Uninstall, "Uninstall", ButtonKind::Danger),
            ],
            Some(Status::Stopped) => vec![
                (Action::Start, "Start", ButtonKind::Primary),
                (Action::Uninstall, "Uninstall", ButtonKind::Danger),
            ],
            Some(Status::Ready) => vec![
                (Action::Restart, "Restart", ButtonKind::Secondary),
                (Action::Uninstall, "Uninstall", ButtonKind::Danger),
            ],
            Some(Status::UpdateAvailable) => vec![
                (Action::Install, "Update", ButtonKind::Primary),
                (Action::Restart, "Restart", ButtonKind::Secondary),
                (Action::Uninstall, "Uninstall", ButtonKind::Danger),
            ],
        };
        let busy = self.tunnel.helper_busy;
        let buttons: Vec<AnyElement> = actions
            .into_iter()
            .enumerate()
            .map(|(i, (action, label, kind))| {
                let button = button(("helper-action", i), label, kind).h(px(30.)).px(px(12.));
                if busy.is_some() {
                    button.opacity(0.4).cursor_default().into_any_element()
                } else {
                    button
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.helper_action(action, cx)))
                        .into_any_element()
                }
            })
            .collect();

        // A row of the Settings section it sits in, not a card of its own.
        div()
            .flex_shrink_0()
            .px(px(16.))
            .py(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(7.)).rounded_full().bg(dot))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Network helper"),
                    )
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(10.5))
                            .text_color(dot)
                            .child(busy.unwrap_or(state)),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .text_color(color(theme::MUTED))
                    .child(detail),
            )
            .when_some(self.tunnel.helper_error.clone(), |panel, error| {
                panel.child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(color(theme::DANGER))
                        .child(error),
                )
            })
            .when(!buttons.is_empty(), |panel| {
                panel.child(div().flex().flex_wrap().gap(px(8.)).children(buttons))
            })
    }
}

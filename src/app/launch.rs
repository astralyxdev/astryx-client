//! Prompt for the TUN helper without waiting for subscription refreshes.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, div, prelude::*, px, relative};

use super::AstryxApp;
use super::helper_panel::HelperAction;
use crate::proxy::helper::Status;
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, button, icon};

impl AstryxApp {
    /// What the helper needs before TUN can work (`None`: nothing).
    fn helper_need(&self) -> Option<Status> {
        if !self.store.tun_mode {
            return None;
        }
        self.tunnel
            .helper
            .filter(|s| matches!(s, Status::Missing | Status::Stopped | Status::Outdated | Status::UpdateAvailable))
    }

    /// After launch, with TUN on and the helper not ready: what to do.
    pub(super) fn render_helper_prompt(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Let first-time users finish creating or importing a connection.
        if self.helper_prompt_dismissed || !self.has_sources() || self.adding
            || self.source == super::Source::Tool(super::Tool::Admin)
        {
            return None;
        }
        let need = self.helper_need()?;
        let busy = self.tunnel.helper_busy;
        let system = if cfg!(windows) { "Windows" } else { "macOS" };
        let (title, body, action, label): (&str, String, HelperAction, &str) = match need {
            Status::Missing => (
                "Install the network helper",
                format!(
                    "TUN routes all apps through Astryx, including UDP traffic. Installing the network helper requires administrator approval from {system}."
                ),
                HelperAction::Install,
                "Install",
            ),
            Status::Stopped => (
                "Start the network helper",
                "The helper is installed but not running, so Astryx would fall back to the system proxy.".into(),
                HelperAction::Start,
                "Start",
            ),
            Status::Outdated => (
                "Update the network helper",
                "The installed helper is from another version of Astryx and can't run TUN with this one.".into(),
                HelperAction::Install,
                "Update",
            ),
            _ => (
                "Update the network helper",
                "A newer helper comes with this version of Astryx. The current one still works.".into(),
                HelperAction::Install,
                "Update",
            ),
        };
        let primary = {
            let b = button("prompt-helper", busy.unwrap_or(label), ButtonKind::Primary).px_4();
            if busy.is_some() {
                b.opacity(0.6).cursor_default().into_any_element()
            } else {
                b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.helper_action(action, cx)))
                    .into_any_element()
            }
        };
        let secondary = button("prompt-proxy", "Use system proxy", ButtonKind::Secondary).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.helper_prompt_dismissed = true;
                this.set_tun_mode(false, cx);
            },
        ));
        let later = button("prompt-later", "Not now", ButtonKind::Ghost).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.helper_prompt_dismissed = true;
                cx.notify();
            },
        ));

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.6))
                .child(
                    div()
                        .w(px(440.))
                        .max_w(relative(0.92))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .p(px(22.))
                        .rounded(px(14.))
                        .bg(color(theme::SIDEBAR))
                        .border_1()
                        .border_color(color(theme::BORDER_STRONG))
                        .shadow_lg()
                        .child(icon(Icon::ShieldBolt, 30.).text_color(color(theme::accent())))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .line_height(px(18.))
                                        .text_color(color(theme::MUTED))
                                        .child(body),
                                ),
                        )
                        .when_some(self.tunnel.helper_error.clone(), |card, error| {
                            card.child(div().text_size(px(12.)).text_color(color(theme::DANGER)).child(error))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(later)
                                .child(div().flex_1())
                                .child(secondary)
                                .child(primary),
                        ),
                )
                .into_any_element(),
        )
    }
}

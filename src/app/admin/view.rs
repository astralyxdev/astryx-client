use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Div, Entity, FontWeight, SharedString, Stateful, div,
    ease_out_quint, prelude::*, px,
};
use gpui_kit::controls::spinner;

use super::{Action, AstryxApp, Source, Status, Target, TextInput, layout};
use crate::app::{NextField, PreviousField, banner};
use crate::proxy::xcore;
use crate::theme::{self, color};
use crate::ui::{ButtonKind, Icon, button, icon, icon_text_button};

impl AstryxApp {
    pub(in crate::app) fn render_admin(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = &self.admin.session;
        let (page, content) = if let Some((target, action)) = &session.busy {
            ("working", progress(target, action))
        } else if let Some(key) = &session.verifying {
            ("verify", column()
                .child(heading("Verify the SSH host key"))
                .child(detail("Destination", key.target.destination()))
                .child(detail("ED25519", key.fingerprint.clone()))
                .child(layout::hint("Compare this fingerprint with the one in your VPS provider’s console. Continue only if they match. Astryx saves the public host key on this device and retries the SSH check."))
                .child(actions().child(self.edit_button(cx))
                    .child(button("trust-host", "Fingerprints match", ButtonKind::Primary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.trust_host(cx))))))
        } else if let Some((target, action)) = &session.review {
            ("review", self.review_server(target, action, cx))
        } else if let Some((target, status)) = &session.checked {
            if *status == Status::Absent && session.setup {
                ("configure", self.configure_server(target, cx))
            } else {
                ("service", self.manage_server(target, *status, cx))
            }
        } else {
            ("access", self.ssh_fields(cx))
        };

        let (title, about) = if page == "review" {
            (
                "Review changes",
                "Confirm the destination and settings before continuing.",
            )
        } else if session.setup {
            ("Create server", "Set up Xray on a Linux VPS you control.")
        } else {
            ("Manage servers", "Check an existing Astryx service over SSH.")
        };
        let header = layout::header(
            title,
            about,
            div()
                .when(page == "service", |actions| actions.child(self.edit_button(cx)))
                .when(page == "access", |actions| {
                    if session.setup {
                        actions.child(
                            button("manage-instead", "Manage existing", ButtonKind::Secondary).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| this.manage_hosts(window, cx)),
                            ),
                        )
                    } else {
                        actions.child(self.create_button("admin-create", cx))
                    }
                }),
        );
        let body = div()
            .w_full()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .when(session.setup, |body| {
                let step = match page {
                    "configure" => 1,
                    "review" => 2,
                    "working" if matches!(&session.busy, Some((_, Action::Install { .. }))) => 2,
                    _ => 0,
                };
                body.child(steps(step))
            })
            .when(page == "access" && !self.store.ssh_targets.is_empty(), |body| {
                body.child(self.saved_hosts(cx))
            })
            .child(content)
            .when(page == "access" && !session.setup, |body| {
                body.child(
                    row()
                        .flex_wrap()
                        .child(layout::hint("Have a connection link or config file?"))
                        .child(
                            button("admin-add", "Add existing server", ButtonKind::Secondary)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx))),
                        ),
                )
            });
        div()
            .key_context("ServerSetup")
            .on_action(|_: &NextField, window, _| window.focus_next())
            .on_action(|_: &PreviousField, window, _| window.focus_prev())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                layout::scroll_body(SharedString::from(format!("admin-{}-{page}", session.setup))).child(
                    body.relative().with_animation(
                        page,
                        Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                        |body, t| body.opacity(0.65 + t * 0.35).top(px((1. - t) * 5.)),
                    ),
                ),
            )
            .into_any_element()
    }

    fn ssh_fields(&self, cx: &mut Context<Self>) -> Div {
        let form = &self.admin;
        let saved = self.store.ssh_targets.contains(&form.target(cx));
        column()
            .when(!form.session.setup, |s| s.child(heading("SSH access")))
            .when(form.session.setup, |form| form.child(layout::hint("Ubuntu 22.04+ or Debian 12+ with systemd and Python 3. Installation needs root or passwordless sudo.")))
            .child(row().items_end().gap(px(12.))
                .child(field("Hostname or IP", &form.host).flex_1())
                .child(field("SSH user", &form.username).w(px(116.)))
                .child(field("SSH port", &form.ssh_port).w(px(84.))))
            .child(div().flex().flex_col().gap(px(6.))
                .child(row().items_end()
                    .child(field("Private key file · Optional", &form.identity).flex_1())
                    .child(button("pick-key", "Choose file…", ButtonKind::Secondary).h(px(38.))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.pick_identity(window, cx)))))
                .child(layout::hint("Use a file or your SSH agent. Never paste a private key or password.")))
            .children(self.feedback())
            .child(actions()
                .child(layout::hint("Checking is read-only.").flex_1().min_w_0())
                .child(button("admin-save", if saved { "Saved" } else { "Save host" }, ButtonKind::Secondary)
                    .when(saved, |b| b.opacity(0.6).cursor_default())
                    .when(!saved, |b| b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_target(cx)))))
                .child(icon_text_button("admin-check", Icon::Terminal, "Check SSH", ButtonKind::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.request_admin(Action::Check, window, cx)))))
    }

    fn saved_hosts(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pb(px(16.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(heading("Saved SSH hosts"))
            .children(self.store.ssh_targets.iter().enumerate().map(|(i, target)| {
                let host = target.clone();
                let forget = target.clone();
                row()
                    .child(
                        row()
                            .id(("admin-load", i))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .hover(|s| s.text_color(color(theme::accent())))
                            .child(
                                icon(Icon::Server, 15.).text_color(color(if self.admin.target(cx) == *target {
                                    theme::accent()
                                } else {
                                    theme::MUTED
                                })),
                            )
                            .child(div().min_w_0().truncate().child(target.destination()))
                            .child(icon(Icon::ChevronRight, 13.))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.admin.load(&host, cx);
                                this.edit_host(window, cx);
                            })),
                    )
                    .child(
                        button(("admin-check-host", i), "Check SSH", ButtonKind::Secondary).on_click(cx.listener({
                            let host = target.clone();
                            move |this, _: &ClickEvent, window, cx| {
                                this.admin.load(&host, cx);
                                this.request_admin(Action::Check, window, cx);
                            }
                        })),
                    )
                    .child(
                        button(("admin-forget", i), "Forget", ButtonKind::Ghost).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.store.ssh_targets.retain(|host| host != &forget);
                                this.save();
                                this.admin.session.note = Some(
                                    "Removed saved SSH details from this device. The service is unchanged.".into(),
                                );
                                cx.notify();
                            },
                        )),
                    )
            }))
    }

    fn configure_server(&self, target: &Target, cx: &mut Context<Self>) -> Div {
        column()
            .child(heading("Configure Xray"))
            .child(detail("SSH verified", target.destination()))
            .child(layout::hint(
                "For VLESS / REALITY, choose a free port and a TLS 1.3 domain reachable from the VPS on port 443.",
            ))
            .child(
                row()
                    .items_end()
                    .gap(px(12.))
                    .child(field("Public TCP port", &self.admin.port).w(px(120.)))
                    .child(field("Target domain (SNI)", &self.admin.sni).flex_1()),
            )
            .children(self.feedback())
            .child(actions().child(self.edit_button(cx)).child(
                button("admin-setup", "Review setup", ButtonKind::Primary).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| this.request_admin(this.admin.install(cx), window, cx),
                )),
            ))
    }

    fn review_server(&self, target: &Target, action: &Action, cx: &mut Context<Self>) -> Div {
        let mut body = column()
            .gap(px(10.))
            .child(detail("SSH destination", target.destination()));
        let (label, change) = match action {
            Action::Install { port, sni } => {
                body = body
                    .child(detail("Service", format!("Xray {} · VLESS / REALITY", xcore::PINNED)))
                    .child(detail("Public port", format!("TCP {port}")))
                    .child(detail("TLS target", format!("{sni}:443")));
                (
                    "Install Xray",
                    "Astryx checks TLS 1.3, verifies the GitHub download, installs Xray in /opt/astryx-xray and enables astryx-xray.service at boot. The firewall stays unchanged.",
                )
            }
            Action::Stop => (
                "Stop service",
                "All clients will disconnect. The service remains enabled at boot.",
            ),
            Action::Restart => (
                "Restart service",
                "Restarting astryx-xray.service briefly disconnects all clients.",
            ),
            Action::Start => (
                "Start service",
                "Start astryx-xray.service with its current configuration.",
            ),
            Action::Import => (
                "Import client",
                "Retrieve this service’s existing client configuration without rotating credentials.",
            ),
            Action::Check => unreachable!(),
        };
        body.child(layout::hint(change).pt(px(4.)))
            .when(matches!(action, Action::Install { .. } | Action::Import), |b| {
                b.child(layout::hint(
                    "Client credentials are saved in plaintext in the local profiles.json file.",
                ))
            })
            .child(layout::hint(
                "Requires root or passwordless sudo on a server you administer.",
            ))
            .child(
                actions()
                    .pt(px(8.))
                    .child(
                        button("admin-back", "Back", ButtonKind::Secondary).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.admin.session.review = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button(
                            "admin-confirm",
                            label,
                            if *action == Action::Stop {
                                ButtonKind::Danger
                            } else {
                                ButtonKind::Primary
                            },
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_admin(cx))),
                    ),
            )
    }

    fn manage_server(&self, target: &Target, state: Status, cx: &mut Context<Self>) -> Div {
        let (title, info) = match state {
            Status::Running => (
                "Xray running",
                "The service is active on this VPS. Check SSH again to refresh its status.",
            ),
            Status::Stopped => ("Xray stopped", "Start the service to accept client connections."),
            Status::Failed => (
                "Check service status",
                "Xray failed or is changing state. Check SSH again or inspect the systemd journal.",
            ),
            Status::Conflict => (
                "Installation conflict",
                "Existing files or a different service use the Astryx name. No changes were made.",
            ),
            Status::Absent => (
                "No Astryx service found",
                "SSH works. To use a server installed by another app, add its client link or configuration file.",
            ),
        };
        let session = &self.admin.session;
        let mut body = column()
            .child(
                row()
                    .child(div().size(px(8.)).rounded_full().bg(color(match state {
                        Status::Running => theme::accent(),
                        Status::Stopped | Status::Absent => theme::MUTED,
                        _ => theme::DANGER,
                    })))
                    .child(heading(title)),
            )
            .child(detail("SSH destination", target.destination()))
            .child(layout::hint(info));
        let client = session
            .client_id
            .as_ref()
            .and_then(|id| self.store.manual.iter().find(|c| &c.id == id));
        let mut controls = row().flex_wrap();
        if matches!(state, Status::Absent | Status::Conflict) {
            controls = controls.child(
                icon_text_button("existing-link", Icon::Plus, "Add existing server", ButtonKind::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_add(window, cx))),
            );
            if state == Status::Absent {
                controls = controls.child(self.create_button("setup-host", cx));
            }
        }
        for (action, label) in [
            (Action::Start, "Start"),
            (Action::Stop, "Stop"),
            (Action::Restart, "Restart"),
            (Action::Import, "Import client"),
        ] {
            if session.can_review(target, &action) && !(client.is_some() && action == Action::Import) {
                controls = controls.child(
                    button(
                        label,
                        label,
                        if action == Action::Import {
                            ButtonKind::Primary
                        } else {
                            ButtonKind::Secondary
                        },
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.request_admin(action.clone(), window, cx)
                    })),
                );
            }
        }
        body = body.child(controls.child(
            icon_text_button("admin-refresh", Icon::Refresh, "Check SSH", ButtonKind::Ghost).on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| this.request_admin(Action::Check, window, cx)),
            ),
        ));
        if let Some(client) = client {
            let id = client.id.clone();
            let active = self.tunnel.server.as_ref().is_some_and(|s| s.id == id)
                && self.tunnel.status != crate::app::footer::Status::Disconnected;
            body = body
                .child(div().h(px(1.)).bg(color(theme::BORDER)).my(px(4.)))
                .child(heading("Client connection"))
                .child(detail("Saved in Manual", client.endpoint()))
                .child(layout::hint(format!(
                    "Allow inbound TCP port {} in both VPS and provider firewalls before connecting.",
                    client.port
                )))
                .when(self.store.tun_mode && !self.uses_tun(), |body| {
                    body.child(layout::hint(
                        "Astryx will use the system proxy. Set up the network helper in Settings for TUN mode.",
                    ))
                })
                .child(
                    actions()
                        .child(
                            button("admin-manual", "Open Manual", ButtonKind::Secondary).on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.server_search.update(cx, |field, cx| field.clear(cx));
                                    this.source = Source::Manual;
                                    cx.notify();
                                },
                            )),
                        )
                        .when(state == Status::Running && !active, |row| {
                            row.child(
                                icon_text_button("admin-connect", Icon::Zap, "Connect", ButtonKind::Primary).on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| this.select_server(id.clone(), cx)),
                                ),
                            )
                        }),
                );
        }
        body
    }

    fn edit_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button("edit-ssh", "Change host", ButtonKind::Secondary)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.edit_host(window, cx)))
    }

    fn feedback(&self) -> Option<Div> {
        let session = &self.admin.session;
        session.error.clone().map(banner).or_else(|| {
            session
                .note
                .clone()
                .map(|s| layout::hint(s).text_color(color(theme::accent())))
        })
    }
}

fn progress(target: &Target, action: &Action) -> Div {
    let label = match action {
        Action::Check => "Checking SSH and service status…",
        Action::Install { .. } => "Installing Xray and checking the listener…",
        Action::Import => "Retrieving client settings…",
        _ => "Updating the service…",
    };
    column()
        .child(row().child(spinner("check-ssh", 16.)).child(heading(label)))
        .child(detail("SSH destination", target.destination()))
        .child(layout::hint(
            "You can leave this page while Astryx works. Check SSH again if the connection drops.",
        ))
}

fn steps(current: usize) -> Div {
    let mut rail = row().gap(px(10.));
    for (n, label) in ["SSH access", "Configure", "Review"].into_iter().enumerate() {
        let selected = n <= current;
        let ink = color(if selected { theme::accent() } else { theme::SUBTLE });
        if n > 0 {
            rail = rail.child(div().flex_1().h(px(1.)).bg(if selected {
                ink.opacity(0.45)
            } else {
                color(theme::BORDER)
            }));
        }
        rail = rail.child(
            row()
                .child(
                    div()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if selected { color(theme::ON_ACCENT) } else { ink })
                        .bg(if selected { ink } else { color(theme::RAISED) })
                        .when(n >= current, |marker| marker.child((n + 1).to_string()))
                        .when(n < current, |marker| {
                            marker.child(icon(Icon::Check, 14.).text_color(color(theme::ON_ACCENT)))
                        }),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color(if selected { theme::TEXT } else { theme::MUTED }))
                        .child(label),
                ),
        );
    }
    rail
}

fn column() -> Div {
    div().flex().flex_col().flex_shrink_0().gap(px(16.))
}

fn row() -> Div {
    div().flex().items_center().gap(px(8.))
}

fn actions() -> Div {
    row().justify_end().pt(px(4.))
}

fn heading(title: &'static str) -> Div {
    div()
        .text_size(px(16.))
        .line_height(px(22.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

fn field(title: &'static str, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(6.))
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(input.clone())
}

fn detail(label: &'static str, value: impl Into<SharedString>) -> Div {
    row()
        .flex_wrap()
        .justify_between()
        .gap_y(px(4.))
        .child(layout::hint(label))
        .child(
            div()
                .min_w_0()
                .max_w_full()
                .font_family(theme::MONO)
                .text_size(px(12.))
                .child(value.into()),
        )
}

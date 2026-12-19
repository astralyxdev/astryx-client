//! Server setup and management. Only Check SSH can run without a review;
//! results and confirmations are tied to the exact target that was checked.
mod view;

use gpui::{ClickEvent, Context, Div, Entity, Focusable, Window, div, prelude::*};

use super::{AstryxApp, Source, Tool, layout};
use crate::admin::{self, Action, Status, Target};
use crate::ui::text_input::{InputEvent, TextInput};
use crate::ui::{ButtonKind, Icon, icon_text_button};

#[derive(Default)]
struct Session {
    /// Only the explicit setup path may offer an installation.
    setup: bool,
    checked: Option<(Target, Status)>,
    review: Option<(Target, Action)>,
    busy: Option<(Target, Action)>,
    verifying: Option<admin::HostKey>,
    client_id: Option<String>,
    error: Option<String>,
    note: Option<String>,
}

impl Session {
    fn can_review(&self, target: &Target, action: &Action) -> bool {
        let Some((checked, state)) = &self.checked else {
            return false;
        };
        if checked != target || self.busy.is_some() || self.verifying.is_some() {
            return false;
        }
        match state {
            Status::Conflict => false,
            Status::Absent => self.setup && matches!(action, Action::Install { .. }),
            Status::Running => matches!(action, Action::Stop | Action::Restart | Action::Import),
            Status::Stopped => matches!(action, Action::Start | Action::Restart | Action::Import),
            Status::Failed => matches!(action, Action::Start | Action::Stop | Action::Restart | Action::Import),
        }
    }
}

pub(super) struct ServerAdmin {
    host: Entity<TextInput>,
    username: Entity<TextInput>,
    ssh_port: Entity<TextInput>,
    identity: Entity<TextInput>,
    port: Entity<TextInput>,
    sni: Entity<TextInput>,
    session: Session,
}

impl ServerAdmin {
    pub(super) fn new(window: &mut Window, cx: &mut Context<AstryxApp>) -> Self {
        let mut input = |hint: &'static str, initial: &str, ssh: bool| {
            let input = cx.new(|cx| {
                let mut field = TextInput::new(hint, cx).tab_stop();
                field.set_text(initial, cx);
                field
            });
            cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::ContextMenu(position) => this.input_menu(input.clone(), *position, cx),
                    InputEvent::Submit => window.focus_next(),
                    InputEvent::Cancel => window.focus(&this.focus_handle),
                    InputEvent::Changed => {
                        let session = &mut this.admin.session;
                        if ssh {
                            session.checked = None;
                            session.verifying = None;
                            session.client_id = None;
                        }
                        session.review = None;
                        session.error = None;
                        session.note = None;
                        cx.notify();
                    }
                },
            )
            .detach();
            input
        };
        Self {
            host: input("vpn.example.org", "", true),
            username: input("Username", "root", true),
            ssh_port: input("22", "22", true),
            identity: input("SSH agent or default keys", "", true),
            port: input("443", "443", false),
            sni: input("www.example.org", "", false),
            session: Session::default(),
        }
    }

    fn load(&mut self, t: &Target, cx: &mut Context<AstryxApp>) {
        self.session = Session {
            setup: self.session.setup,
            ..Session::default()
        };
        self.host.update(cx, |f, cx| f.set_text(&t.host, cx));
        self.username.update(cx, |f, cx| f.set_text(&t.user, cx));
        self.ssh_port.update(cx, |f, cx| f.set_text(&t.port.to_string(), cx));
        self.identity.update(cx, |f, cx| f.set_text(&t.identity, cx));
        self.port.update(cx, |f, cx| f.set_text("443", cx));
        self.sni.update(cx, |f, cx| f.clear(cx));
        cx.notify();
    }

    fn target(&self, cx: &Context<AstryxApp>) -> Target {
        Target {
            host: self.host.read(cx).text().trim().to_ascii_lowercase(),
            user: self.username.read(cx).text().trim().to_owned(),
            port: self.ssh_port.read(cx).text().trim().parse().unwrap_or(0),
            identity: self.identity.read(cx).text().trim().to_owned(),
        }
    }

    fn install(&self, cx: &Context<AstryxApp>) -> Action {
        Action::Install {
            port: self.port.read(cx).text().trim().parse().unwrap_or(0),
            sni: self.sni.read(cx).text().trim().to_ascii_lowercase(),
        }
    }
}

impl AstryxApp {
    fn pick_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose SSH key".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.first()
            {
                this.update_in(cx, |this, _, cx| {
                    if this.admin.session.busy.is_none() {
                        this.admin
                            .identity
                            .update(cx, |f, cx| f.set_text(&path.to_string_lossy(), cx));
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn trust_host(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.admin.session.verifying.take() else {
            return;
        };
        if self.admin.target(cx) != key.target || self.admin.session.busy.is_some() {
            self.admin.session.error = Some("The SSH details changed. Check again.".into());
        } else if let Err(message) = key.remember() {
            self.admin.session.error = Some(message);
        } else {
            self.run_admin(key.target, Action::Check, cx);
        }
        cx.notify();
    }

    fn save_target(&mut self, cx: &mut Context<Self>) {
        let target = self.admin.target(cx);
        if let Err(error) = target.validate() {
            self.admin.session.error = Some(error);
        } else {
            let hosts = &mut self.store.ssh_targets;
            hosts.retain(|h| h.host != target.host || h.user != target.user || h.port != target.port);
            hosts.push(target);
            self.save();
            self.admin.session.error = None;
            self.admin.session.note = Some("SSH details saved on this device.".into());
        }
        cx.notify();
    }

    fn request_admin(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.admin.session.busy.is_some() {
            return;
        }
        window.focus(&self.focus_handle);
        let target = self.admin.target(cx);
        let session = &mut self.admin.session;
        session.error = None;
        session.note = None;
        session.review = None;
        if let Err(error) = action.validate(&target) {
            session.error = Some(error);
        } else if action == Action::Check {
            self.run_admin(target, action, cx);
        } else if session.can_review(&target, &action) {
            session.review = Some((target, action));
        } else {
            session.error = Some("Check SSH again before making changes.".into());
        }
        cx.notify();
    }

    fn confirm_admin(&mut self, cx: &mut Context<Self>) {
        let Some((target, action)) = self.admin.session.review.take() else {
            return;
        };
        if self.admin.target(cx) != target
            || matches!(action, Action::Install { .. }) && self.admin.install(cx) != action
            || !self.admin.session.can_review(&target, &action)
        {
            self.admin.session.error = Some("The details changed. Check SSH and review again.".into());
            cx.notify();
            return;
        }
        self.run_admin(target, action, cx);
    }

    fn run_admin(&mut self, target: Target, action: Action, cx: &mut Context<Self>) {
        // Preserve the exact imported client through service controls on this
        // host. A hostname alone cannot identify a manual client.
        let client_id = self
            .admin
            .session
            .checked
            .as_ref()
            .filter(|(checked, _)| checked == &target)
            .and(self.admin.session.client_id.clone());
        self.admin.session = Session {
            setup: self.admin.session.setup,
            busy: Some((target.clone(), action.clone())),
            client_id,
            ..Session::default()
        };
        cx.notify();
        let job = cx.background_executor().spawn(async move {
            let report = admin::run(&target, &action);
            (target, report)
        });
        cx.spawn(async move |this, cx| {
            let (target, result) = job.await;
            this.update(cx, |this, cx| {
                this.admin.session.busy = None;
                match result {
                    Ok(admin::Outcome::VerifyKey(key)) => {
                        this.admin.session.verifying = Some(key);
                    }
                    Ok(admin::Outcome::Verified(report)) => {
                        if let Some(client) = report.connection {
                            let id = if let Some(saved) = this.store.manual.iter().find(|c| c.uri == client.uri) {
                                saved.id.clone()
                            } else {
                                let id = client.id.clone();
                                if this.store.selected.is_none() {
                                    this.store.selected = Some(id.clone());
                                }
                                this.store.manual.push(client);
                                this.save();
                                this.check_hosts(cx);
                                id
                            };
                            this.admin.session.client_id = Some(id);
                        }
                        if matches!(report.status, Status::Conflict | Status::Absent) {
                            this.admin.session.client_id = None;
                        }
                        if target == this.admin.target(cx) {
                            if report.status != Status::Absent {
                                this.admin.session.setup = false;
                            }
                            this.admin.session.checked = Some((target, report.status));
                        }
                    }
                    Err(error) => this.admin.session.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn edit_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.admin.session = Session {
            setup: self.admin.session.setup,
            ..Session::default()
        };
        window.focus(&self.admin.host.focus_handle(cx));
        self.admin.host.update(cx, |field, cx| field.select_everything(cx));
        cx.notify();
    }

    pub(super) fn back_from_admin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.admin.session.review.take().is_some() {
            cx.notify();
        } else if self.admin.session.checked.is_some() || self.admin.session.verifying.is_some() {
            self.edit_host(window, cx);
        }
    }

    pub(super) fn open_admin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_hosts(true, window, cx);
    }

    pub(super) fn manage_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_hosts(false, window, cx);
    }

    fn open_hosts(&mut self, setup: bool, window: &mut Window, cx: &mut Context<Self>) {
        let session = &mut self.admin.session;
        if session.busy.is_none() && session.setup != setup {
            // Keep the address but invalidate reviews and recheck when
            // changing intent. A check never installs anything by itself.
            *session = Session {
                setup,
                ..Session::default()
            };
        }
        self.close_add(window, cx);
        self.renaming = None;
        self.source = Source::Tool(Tool::Admin);
        if self.admin.session.busy.is_none()
            && self.admin.session.checked.is_none()
            && self.admin.session.verifying.is_none()
        {
            window.focus(&self.admin.host.focus_handle(cx));
        }
        cx.notify();
    }

    pub(super) fn create_button(&self, id: &'static str, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        icon_text_button(id, Icon::Server, "Create server", ButtonKind::Secondary)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_admin(window, cx)))
    }

    pub(super) fn manage_server_row(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let active = self.source == Source::Tool(Tool::Admin);
        layout::sidebar_row("nav-manage", Icon::Server, active)
            .child(div().flex_1().child(Tool::Admin.label()))
            .when(self.admin.session.busy.is_some(), |row| {
                row.child(gpui_kit::controls::spinner("nav-admin", 14.))
            })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.manage_hosts(window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_checked_destination_can_be_reviewed() {
        let target = Target {
            host: "vps.example".into(),
            user: "root".into(),
            port: 22,
            identity: String::new(),
        };
        let install = Action::Install {
            port: 443,
            sni: "tls.example".into(),
        };
        let mut session = Session::default();
        assert!(!session.can_review(&target, &install));
        session.checked = Some((target.clone(), Status::Absent));
        assert!(
            !session.can_review(&target, &install),
            "Manage servers must never install"
        );
        session.setup = true;
        assert!(session.can_review(&target, &install));
        assert!(!session.can_review(&target, &Action::Stop));
        for other in [
            Target {
                port: 2222,
                ..target.clone()
            },
            Target {
                host: "other.example".into(),
                ..target.clone()
            },
            Target {
                user: "admin".into(),
                ..target.clone()
            },
            Target {
                identity: "/different/key".into(),
                ..target.clone()
            },
        ] {
            assert!(!session.can_review(&other, &install));
        }
        session.busy = Some((target.clone(), Action::Check));
        assert!(!session.can_review(&target, &install));
    }

    #[test]
    fn existing_services_cannot_be_overwritten() {
        let target = Target {
            host: "vps.example".into(),
            user: "root".into(),
            port: 22,
            identity: String::new(),
        };
        for status in [Status::Conflict, Status::Running, Status::Stopped, Status::Failed] {
            let session = Session {
                setup: true,
                checked: Some((target.clone(), status)),
                ..Session::default()
            };
            assert!(!session.can_review(
                &target,
                &Action::Install {
                    port: 443,
                    sni: "tls.example".into()
                }
            ));
            assert_eq!(session.can_review(&target, &Action::Import), status != Status::Conflict);
            assert_eq!(
                session.can_review(&target, &Action::Stop),
                matches!(status, Status::Running | Status::Failed)
            );
            assert_eq!(
                session.can_review(&target, &Action::Start),
                matches!(status, Status::Stopped | Status::Failed)
            );
        }
    }
}

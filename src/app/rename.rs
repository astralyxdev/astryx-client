//! Renaming in the sidebar: a subscription or rule set's name turns into a
//! text field (double-click, or Rename in its menu); Enter keeps the new
//! name, Escape keeps the old one.

use gpui::{AnyElement, Context, Focusable, Window, div, prelude::*};

use super::{AstryxApp, Source};
use crate::log;

#[derive(Clone, PartialEq)]
pub enum Renaming {
    Subscription(String),
    RuleSet(String),
}

impl AstryxApp {
    pub(super) fn start_rename(&mut self, target: Renaming, window: &mut Window, cx: &mut Context<Self>) {
        let name = match &target {
            Renaming::Subscription(id) => self.store.subscription(id).map(|s| s.name.clone()),
            Renaming::RuleSet(id) => self.store.rule_sets.iter().find(|r| &r.id == id).map(|r| r.name.clone()),
        };
        let Some(name) = name else {
            return;
        };
        self.renaming = Some(target);
        self.rename_input.update(cx, |input, cx| {
            input.set_text(&name, cx);
            input.select_everything(cx);
        });
        window.focus(&self.rename_input.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.renaming.take() else {
            return;
        };
        let name = self.rename_input.read(cx).text().trim().to_string();
        if !name.is_empty() {
            match &target {
                Renaming::Subscription(id) => {
                    if let Some(s) = self.store.subscriptions.iter_mut().find(|s| &s.id == id) {
                        log::info("app", format!("renamed subscription “{}” to “{name}”", s.name));
                        s.name = name;
                        s.renamed = true;
                    }
                }
                Renaming::RuleSet(id) => {
                    if let Some(set) = self.store.rule_sets.iter_mut().find(|r| &r.id == id) {
                        log::info("rules", format!("renamed “{}” to “{name}”", set.name));
                        set.name = name.clone();
                    }
                    // The editor's name field follows.
                    if self.source == Source::Rules(id.clone()) {
                        self.rules_editor.name.update(cx, |input, cx| input.set_text(&name, cx));
                    }
                }
            }
            self.save();
        }
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            window.focus(&self.focus_handle);
            cx.notify();
        }
    }

    /// The text field in place of the name, if `target` is being renamed.
    pub(super) fn rename_field(&self, target: &Renaming) -> Option<AnyElement> {
        (self.renaming.as_ref() == Some(target))
            .then(|| div().flex_1().min_w_0().child(self.rename_input.clone()).into_any_element())
    }
}

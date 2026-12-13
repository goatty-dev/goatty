//! "Rename tab": a modal dialog for giving a tab a custom name or reverting
//! it to its automatic title.
//!
//! Showing the text field in a dialog instead of inline inside the tab avoids
//! clipping and overflow when tabs are narrow or the tab bar is hidden.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, KeyDownEvent, Subscription, Window, actions, div, prelude::*,
    px,
};

use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, button};
use crate::ui::dialog::{Dialog, Size};
use crate::ui::focus::Stops;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

pub const CONTEXT: &str = "TabRename";

actions!(tab_rename, [Cancel, FocusNext, FocusPrev]);

pub fn bindings() -> Vec<KeyBinding> {
    let c = Some(CONTEXT);
    vec![KeyBinding::new("escape", Cancel, c), KeyBinding::new("tab", FocusNext, c), KeyBinding::new("shift-tab", FocusPrev, c)]
}

/// What the user chose in the rename tab dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabRenameChoice {
    Cancel,
    /// Clear the custom name so the tab uses its automatic title again.
    UseAutomatic,
    /// Set the tab's custom name.
    Rename(String),
}

pub enum TabRenameEvent {
    Done(TabRenameChoice),
}

pub struct TabRename {
    custom_name: Option<String>,
    auto_name: String,
    input: Entity<TextInput>,
    focus: FocusHandle,
    stops: Stops,
    _subscription: Subscription,
}

impl EventEmitter<TabRenameEvent> for TabRename {}

impl Focusable for TabRename {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// The muted caption under the input showing the previous (and automatic) name.
pub fn previous_hint(custom_name: Option<&str>, auto_name: &str) -> String {
    match custom_name {
        Some(prev) if !auto_name.is_empty() && prev != auto_name => format!("Was: {prev} · Automatic: {auto_name}"),
        Some(prev) => format!("Was: {prev}"),
        None => format!("Was: {auto_name} (automatic)"),
    }
}

/// Turn the input text into the resulting choice: blank clears to automatic.
pub fn choice_for_text(text: &str) -> TabRenameChoice {
    let trimmed = text.trim();
    if trimmed.is_empty() { TabRenameChoice::UseAutomatic } else { TabRenameChoice::Rename(trimmed.to_string()) }
}

impl TabRename {
    pub fn new(custom_name: Option<String>, auto_name: String, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let initial = custom_name.clone().unwrap_or_else(|| auto_name.clone());
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Automatic name", initial, cx).label("Tab name");
            input.select_all_text(cx);
            input
        });
        let subscription = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| {
            if let TextInputEvent::Submitted(_) = ev {
                this.submit(cx);
            }
        });
        let focus = cx.focus_handle();
        let stops = Stops::new(3, cx);
        input.focus_handle(cx).focus(window, cx);
        Self { custom_name, auto_name, input, focus, stops, _subscription: subscription }
    }

    fn finish(&mut self, choice: TabRenameChoice, cx: &mut Context<'_, Self>) {
        cx.emit(TabRenameEvent::Done(choice));
    }

    fn submit(&mut self, cx: &mut Context<'_, Self>) {
        let choice = choice_for_text(self.input.read(cx).text());
        self.finish(choice, cx);
    }

    fn cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<'_, Self>) {
        self.finish(TabRenameChoice::Cancel, cx);
    }

    fn step_focus(&mut self, delta: isize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let input_focus = self.input.focus_handle(cx);
        let current = if input_focus.is_focused(window) { Some(0) } else { self.stops.focused_index(window).map(|i| i + 1) };
        let len = 1 + self.stops.len();
        let next = match current {
            Some(i) => (i as isize + delta).rem_euclid(len as isize) as usize,
            None if delta > 0 => 0,
            None => len - 1,
        };
        if next == 0 {
            window.focus(&input_focus, cx);
        } else {
            self.stops.focus(next - 1, window, cx);
        }
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.step_focus(1, window, cx);
    }

    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.step_focus(-1, window, cx);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Focused buttons handle Enter/Space via GPUI's on_click, and TextInput
        // handles Enter via TextInputEvent::Submitted; this is the fallback when
        // focus sits on the dialog frame itself.
        if ev.keystroke.key == "enter"
            && !ev.keystroke.modifiers.modified()
            && !self.stops.any_focused(window)
            && !self.input.read(cx).is_focused(window)
        {
            cx.stop_propagation();
            self.submit(cx);
        }
    }

    fn done(&self, cx: &mut Context<'_, Self>, choice: TabRenameChoice) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let choice = choice.clone();
            let _ = this.update(cx, |this, cx| this.finish(choice, cx));
        }
    }

    fn submit_action(&self, cx: &mut Context<'_, Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |this, cx| this.submit(cx));
        }
    }
}

impl Render for TabRename {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let bar = ui.dialog;
        let hint = previous_hint(self.custom_name.as_deref(), &self.auto_name);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.input.clone())
            .child(div().min_w_0().truncate().text_size(px(text::SMALL)).text_color(ui.muted).child(hint));
        let actions = vec![
            self.stops.wrap(
                0,
                button("tab-rename-cancel", "Cancel", ButtonKind::Ghost, ui, self.done(cx, TabRenameChoice::Cancel)),
                ui,
                bar,
            ),
            self.stops.wrap(
                1,
                button("tab-rename-auto", "Use automatic", ButtonKind::Normal, ui, self.done(cx, TabRenameChoice::UseAutomatic)),
                ui,
                bar,
            ),
            self.stops.wrap(2, button("tab-rename-ok", "Rename", ButtonKind::Primary, ui, self.submit_action(cx)), ui, bar),
        ];

        Dialog::new("tab-rename", "Rename tab")
            .body(body)
            .actions(actions)
            .size(Size::Small)
            .card(ui)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.finish(TabRenameChoice::Cancel, cx)))
            .font_family(ui_font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_hint_formats_custom_and_automatic_names() {
        assert_eq!(previous_hint(None, "~/goatty"), "Was: ~/goatty (automatic)");
        assert_eq!(previous_hint(Some("backend"), "~/goatty"), "Was: backend · Automatic: ~/goatty");
        assert_eq!(previous_hint(Some("~/goatty"), "~/goatty"), "Was: ~/goatty");
        assert_eq!(previous_hint(Some("backend"), ""), "Was: backend");
    }

    #[test]
    fn choice_for_text_trims_and_treats_blank_as_automatic() {
        assert_eq!(choice_for_text(""), TabRenameChoice::UseAutomatic);
        assert_eq!(choice_for_text("   \t "), TabRenameChoice::UseAutomatic);
        assert_eq!(choice_for_text("  build  "), TabRenameChoice::Rename("build".into()));
    }
}

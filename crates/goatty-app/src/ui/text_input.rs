//! A single-line text field. Adapted from GPUI's `input` example
//! (Apache-2.0, Zed Industries): IME-aware through `EntityInputHandler`,
//! mouse selection, clipboard. Emits [`TextInputEvent`]s.

use crate::ui::style::radius;
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Role, ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window,
    actions, div, fill, point, prelude::*, px, relative, size,
};

use super::style::Ui;

pub const CONTEXT: &str = "TextInput";

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Submit
    ]
);

pub fn bindings() -> Vec<KeyBinding> {
    use super::platform_key as k;
    let c = Some(CONTEXT);
    let mut v = vec![
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        // Word motions: Ctrl elsewhere, Option on a Mac.
        KeyBinding::new(k("ctrl-backspace", "alt-backspace"), DeleteWordLeft, c),
        KeyBinding::new(k("ctrl-delete", "alt-delete"), DeleteWordRight, c),
        KeyBinding::new(k("ctrl-left", "alt-left"), WordLeft, c),
        KeyBinding::new(k("ctrl-right", "alt-right"), WordRight, c),
        KeyBinding::new(k("ctrl-shift-left", "alt-shift-left"), SelectWordLeft, c),
        KeyBinding::new(k("ctrl-shift-right", "alt-shift-right"), SelectWordRight, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        // Cmd on a Mac, Ctrl elsewhere.
        KeyBinding::new(k("ctrl-a", "cmd-a"), SelectAll, c),
        KeyBinding::new(k("ctrl-v", "cmd-v"), Paste, c),
        KeyBinding::new(k("ctrl-c", "cmd-c"), Copy, c),
        KeyBinding::new(k("ctrl-x", "cmd-x"), Cut, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("enter", Submit, c),
    ];
    if cfg!(target_os = "macos") {
        // Cmd+Left/Right go to the start and end of the line.
        v.extend([KeyBinding::new("cmd-left", Home, c), KeyBinding::new("cmd-right", End, c)]);
    }
    v
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed(String),
    /// Enter.
    Submitted(String),
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// How far the text is scrolled left, so the cursor stays in view when
    /// the text is wider than the field (a long pasted code).
    scroll_x: Pixels,
    is_selecting: bool,
    /// Draw no border, background or padding: the caller wraps the field
    /// (search fields with an icon, inline editors).
    bare: bool,
    /// Size to one text line plus [`COMPACT_PAD_Y`] and the border instead of
    /// the full control height, in the surrounding text size: for editing in
    /// place inside a list row.
    compact: bool,
    /// Disabled fields do not accept focus, clicks, or edits.
    disabled: bool,
    /// What the field is for, for screen readers (default: the placeholder).
    label: Option<SharedString>,
    /// A password: shown as dots, never copied, and hidden from screen
    /// readers' value.
    masked: bool,
}

/// A compact field's padding above and below its text line.
pub const COMPACT_PAD_Y: f32 = 1.0;
/// A compact field's padding left and right of its text, so a caller can
/// pull the field left by this plus the border to keep the text in place.
pub const COMPACT_PAD_X: f32 = 6.0;

/// What a masked field shows for each character.
const MASK: char = '•';

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, text: impl Into<SharedString>, cx: &mut Context<'_, Self>) -> Self {
        let content: SharedString = text.into();
        let end = content.len();
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            content,
            placeholder: placeholder.into(),
            selected_range: end..end,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            bare: false,
            compact: false,
            disabled: false,
            label: None,
            masked: false,
        }
    }

    /// A password field (see the `masked` field).
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Where content offset `offset` is in the text shown.
    fn shown_index(&self, offset: usize) -> usize {
        if self.masked { self.content[..offset.min(self.content.len())].chars().count() * MASK.len_utf8() } else { offset }
    }

    /// The content offset of index `shown` in the text shown.
    fn content_index(&self, shown: usize) -> usize {
        if !self.masked {
            return shown;
        }
        let n = shown / MASK.len_utf8();
        self.content.char_indices().nth(n).map_or(self.content.len(), |(i, _)| i)
    }

    /// What the field is for, for screen readers. A placeholder is only a
    /// good name when it says that ("Search settings"), not for an example.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// [`TextInput::label`] on a field that exists. Doesn't redraw.
    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = Some(label.into());
    }

    /// No chrome of its own (see [`TextInput::bare`]'s field).
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// Chrome sized to the text line (see [`TextInput::compact`]'s field),
    /// for a field that replaces a label inside a row of fixed height.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Enable or disable editing, focus, and IME input on this field.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<'_, Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            if disabled {
                self.is_selecting = false;
                self.marked_range = None;
            }
            cx.notify();
        }
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        !self.disabled && self.focus_handle.is_focused(window)
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Select everything (typing replaces it).
    pub fn select_all_text(&mut self, cx: &mut Context<'_, Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<'_, Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Replace the text without emitting `Changed`.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<'_, Self>) {
        self.content = text.into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.marked_range = None;
        cx.notify();
    }

    /// Put `text` at the cursor (in place of the selection), as if typed:
    /// emits `Changed`.
    pub fn insert(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        let range = self.selected_range.start.min(self.content.len())..self.selected_range.end.min(self.content.len());
        let mut s = self.content.to_string();
        s.replace_range(range.clone(), text);
        self.content = s.into();
        let end = range.start + text.len();
        self.selected_range = end..end;
        self.marked_range = None;
        self.changed(cx);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        cx.emit(TextInputEvent::Changed(self.content.to_string()));
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if self.selected_range.is_empty() {
            let start = word_start_before(&self.content, self.cursor_offset());
            if start == self.cursor_offset() {
                return;
            }
            self.select_to(start, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if self.selected_range.is_empty() {
            let end = word_end_after(&self.content, self.cursor_offset());
            if end == self.cursor_offset() {
                return;
            }
            self.select_to(end, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_to(word_start_before(&self.content, self.cursor_offset()), window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_to(word_end_after(&self.content, self.cursor_offset()), window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.select_to(word_start_before(&self.content, self.cursor_offset()), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.select_to(word_end_after(&self.content, self.cursor_offset()), window, cx);
    }

    fn submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        cx.emit(TextInputEvent::Submitted(self.content.to_string()));
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        self.is_selecting = true;
        window.focus(&self.focus_handle, cx);
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<'_, Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace('\n', " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<'_, Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled || self.masked {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<'_, Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed { self.selected_range.start } else { self.selected_range.end }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else { return 0 };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.content_index(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<'_, Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.char_indices().rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content.char_indices().find_map(|(idx, _)| (idx > offset).then_some(idx)).unwrap_or(self.content.len())
    }
}

/// Character classes for word motions: spaces, word characters, and other
/// symbols (a run of which counts as one word: `#1e1e2e,` is `#`, `1e1e2e`, `,`).
fn char_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// Where Ctrl+Backspace / Ctrl+Left goes from byte `offset`: back over
/// spaces, then over one run of word (or punctuation) characters.
pub fn word_start_before(text: &str, offset: usize) -> usize {
    let mut chars = text[..offset].char_indices().rev().peekable();
    while chars.next_if(|&(_, c)| char_class(c) == 0).is_some() {}
    let Some(&(_, first)) = chars.peek() else { return 0 };
    let class = char_class(first);
    let mut start = offset;
    while let Some((i, _)) = chars.next_if(|&(_, c)| char_class(c) == class) {
        start = i;
    }
    start
}

/// Where Ctrl+Delete / Ctrl+Right goes from byte `offset`: forward over
/// spaces, then over one run of word (or punctuation) characters.
pub fn word_end_after(text: &str, offset: usize) -> usize {
    let mut chars = text[offset..].char_indices().map(|(i, c)| (i + offset, c)).peekable();
    while chars.next_if(|&(_, c)| char_class(c) == 0).is_some() {}
    let Some(&(_, first)) = chars.peek() else { return text.len() };
    let class = char_class(first);
    while chars.next_if(|&(_, c)| char_class(c) == class).is_some() {}
    chars.peek().map_or(text.len(), |&(i, _)| i)
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.disabled {
            return;
        }
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        self.changed(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
        self.marked_range = (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<'_, Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let left = bounds.left() - self.scroll_x;
        Some(Bounds::from_corners(
            point(left + last_layout.x_for_index(range.start), bounds.top()),
            point(left + last_layout.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx).into_iter().collect()
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _window: &mut Window, _cx: &mut Context<'_, Self>) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.content {
            return None;
        }
        Some(self.offset_to_utf16(last_layout.closest_index_for_x(line_point.x + self.scroll_x)))
    }
}

/// The scroll that keeps the cursor (at `cursor` in a line `line_w` wide)
/// in a field `field_w` wide, moving as little as possible from `scroll`
/// and never past the text's end.
fn scroll_for_cursor(scroll: Pixels, cursor: Pixels, line_w: Pixels, field_w: Pixels) -> Pixels {
    // Room for the 2px cursor after the last character.
    let room = field_w - px(2.);
    let mut scroll = scroll;
    if cursor - scroll > room {
        scroll = cursor - room;
    }
    if cursor < scroll {
        scroll = cursor;
    }
    let max = line_w - room;
    if scroll > max {
        scroll = max;
    }
    if scroll < px(0.) { px(0.) } else { scroll }
}

struct TextElement {
    input: Entity<TextInput>,
    text: Hsla,
    placeholder: Hsla,
    accent: Hsla,
    selection: Hsla,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.shown_index(input.selected_range.start)..input.shown_index(input.selected_range.end);
        let cursor = input.shown_index(input.cursor_offset());
        let marked = input.marked_range.as_ref().map(|r| input.shown_index(r.start)..input.shown_index(r.end));
        let style = window.text_style();
        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), self.placeholder)
        } else if input.masked {
            (SharedString::from(MASK.to_string().repeat(content.chars().count())), self.text)
        } else {
            (content, self.text)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = marked.as_ref() {
            vec![
                TextRun { len: marked_range.start, ..run.clone() },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false }),
                    ..run.clone()
                },
                TextRun { len: display_text.len() - marked_range.end, ..run },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(display_text, font_size, &runs, None);
        let shown_cursor = if input.content.is_empty() { 0 } else { cursor };
        let cursor_pos = line.x_for_index(shown_cursor);
        let scroll_x = scroll_for_cursor(input.scroll_x, cursor_pos, line.width, bounds.size.width);
        self.input.update(cx, |input, _| input.scroll_x = scroll_x);
        let left = bounds.left() - scroll_x;
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(Bounds::new(point(left + cursor_pos, bounds.top()), size(px(2.), bounds.bottom() - bounds.top())), self.accent)),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(left + line.x_for_index(selected_range.start), bounds.top()),
                        point(left + line.x_for_index(selected_range.end), bounds.bottom()),
                    ),
                    self.selection,
                )),
                None,
            )
        };
        PrepaintState { line: Some(line), cursor, selection }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, disabled, scroll_x) = {
            let input = self.input.read(cx);
            (input.focus_handle.clone(), input.disabled, input.scroll_x)
        };
        if !disabled {
            window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        }
        let Some(line) = prepaint.line.take() else { return };
        // Text wider than the field is scrolled and clipped to it.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if !disabled && let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            let origin = point(bounds.left() - scroll_x, bounds.top());
            let _ = line.paint(origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
            if !disabled
                && focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let focused = !self.disabled && self.focus_handle.is_focused(window);
        let label = self.label.clone().unwrap_or_else(|| self.placeholder.clone());
        div()
            .id(ElementId::from(("text-input", cx.entity_id().as_u64() as usize)))
            .flex()
            .role(Role::TextInput)
            .aria_label(label)
            .aria_value(if self.masked { SharedString::default() } else { self.content.clone() })
            .aria_placeholder(self.placeholder.clone())
            .when(!self.disabled, |d| d.key_context(CONTEXT).track_focus(&self.focus_handle))
            .cursor(if self.disabled { CursorStyle::Arrow } else { CursorStyle::IBeam })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .w_full()
            .items_center()
            // A compact field keeps the size of the text it stands in for.
            .when(!self.compact, |d| d.text_size(px(super::style::text::BODY)))
            .text_color(ui.text)
            .when(!self.bare, |d| {
                // A compact field takes its height from the text line (the
                // `TextElement`), its padding and its border, so the border
                // always fits however tall the line is.
                d.when(self.compact, |d| d.py(px(COMPACT_PAD_Y)).px(px(COMPACT_PAD_X)).rounded(px(radius::of(radius::SMALL))))
                    .when(!self.compact, |d| d.h(px(36.)).px(px(12.)).rounded(px(radius::of(radius::CONTROL))))
                    .border_1()
                    .border_color(if focused { ui.accent } else { ui.border })
                    .bg(ui.input_bg)
                    .when(!self.disabled && !focused, |d| d.hover(|s| s.border_color(ui.muted)))
            })
            .child(TextElement {
                input: cx.entity(),
                text: ui.text,
                placeholder: ui.faint,
                accent: ui.accent,
                selection: ui.accent.opacity(0.3),
            })
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_keeps_the_cursor_in_view() {
        // Short text never scrolls.
        assert_eq!(scroll_for_cursor(px(0.), px(50.), px(50.), px(200.)), px(0.));
        // The cursor at the end of long text: the end is in view.
        assert_eq!(scroll_for_cursor(px(0.), px(500.), px(500.), px(202.)), px(300.));
        // Moving left inside the view doesn't scroll; past its left edge does.
        assert_eq!(scroll_for_cursor(px(300.), px(400.), px(500.), px(202.)), px(300.));
        assert_eq!(scroll_for_cursor(px(300.), px(100.), px(500.), px(202.)), px(100.));
        // Text shrank (deleted): no empty space after its end.
        assert_eq!(scroll_for_cursor(px(300.), px(250.), px(250.), px(202.)), px(50.));
    }

    #[test]
    fn word_start() {
        let t = "open settings  now";
        assert_eq!(word_start_before(t, t.len()), 15);
        assert_eq!(word_start_before(t, 15), 5, "spaces, then the word before them");
        assert_eq!(word_start_before(t, 9), 5, "from inside a word: its start");
        assert_eq!(word_start_before(t, 5), 0);
        assert_eq!(word_start_before(t, 0), 0);
        assert_eq!(word_start_before("   ", 3), 0);
        assert_eq!(word_start_before("rgb(30, 30", 10), 8);
        assert_eq!(word_start_before("rgb(30, ", 8), 6, "punctuation is its own run");
        assert_eq!(word_start_before("Öffnen Über", 13), 8, "multi-byte chars");
    }

    #[test]
    fn word_end() {
        let t = "open settings  now";
        assert_eq!(word_end_after(t, 0), 4);
        assert_eq!(word_end_after(t, 4), 13);
        assert_eq!(word_end_after(t, 13), t.len());
        assert_eq!(word_end_after(t, t.len()), t.len());
        assert_eq!(word_end_after("a.b", 1), 2);
        assert_eq!(word_end_after("Über x", 0), 5);
    }
}

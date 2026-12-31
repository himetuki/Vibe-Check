//! Reusable single-line GPUI text input.
//!
//! Editing logic lives in [`TextInputState`] and is fully testable without a
//! GPU or a window. [`TextInput`] adapts that state to GPUI's official input
//! contract: `EntityInputHandler` for IME/clipboard/UTF-16 selection, and a
//! focused, clipped, themed text element with caret and selection painting.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId,
    InspectorElementId, IntoElement, KeyBinding, KeyDownEvent, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, Role,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div,
    fill, point, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::ui::assets::{IconName, icon};
use crate::ui::theme::{Theme, sans_font};

actions!(
    vibecheck_text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
    ]
);

/// Registers the Windows/Linux/macOS-neutral Ctrl shortcuts for every
/// `TextInput`. Bind these as part of application startup.
pub fn bind_key_bindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("TextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("TextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("TextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
    ]);
}

/// Single-line normalization for keyboard inserts and clipboard text.
///
/// Regular spaces and all printable Unicode (including CJK and emoji) survive;
/// tabs, CR, LF and CRLF become one space, other control characters are removed.
fn single_line(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                output.push(' ');
            }
            '\n' | '\t' => output.push(' '),
            other if other.is_control() => {}
            other => output.push(other),
        }
    }
    output
}

/// GPU-independent editing state.
///
/// Ranges are UTF-8 byte offsets on grapheme/character boundaries. Conversion
/// helpers mirror GPUI's UTF-16 contract at the boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextInputState {
    text: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    read_only: bool,
    disabled: bool,
}

impl Default for TextInputState {
    fn default() -> Self {
        Self {
            text: String::new(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            read_only: false,
            disabled: false,
        }
    }
}

impl TextInputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: impl AsRef<str>) -> Self {
        let mut state = Self::default();
        state.set_text(text);
        state
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    pub fn selection_reversed(&self) -> bool {
        self.selection_reversed
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn can_edit(&self) -> bool {
        !self.disabled && !self.read_only
    }

    pub fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        (!self.selected_range.is_empty()).then(|| &self.text[self.selected_range.clone()])
    }

    pub fn set_disabled(&mut self, disabled: bool) -> bool {
        if self.disabled == disabled {
            return false;
        }
        self.disabled = disabled;
        if disabled {
            self.marked_range = None;
        }
        true
    }

    pub fn set_read_only(&mut self, read_only: bool) -> bool {
        if self.read_only == read_only {
            return false;
        }
        self.read_only = read_only;
        if read_only {
            self.marked_range = None;
        }
        true
    }

    pub fn set_text(&mut self, text: impl AsRef<str>) {
        self.text = single_line(text.as_ref());
        self.selected_range = self.text.len()..self.text.len();
        self.selection_reversed = false;
        self.marked_range = None;
    }

    pub fn clear(&mut self) -> bool {
        if !self.can_edit() || self.text.is_empty() {
            return false;
        }
        self.text.clear();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        true
    }

    fn floor_boundary(&self, mut offset: usize) -> usize {
        offset = offset.min(self.text.len());
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn ceil_boundary(&self, mut offset: usize) -> usize {
        offset = offset.min(self.text.len());
        while offset < self.text.len() && !self.text.is_char_boundary(offset) {
            offset += 1;
        }
        offset
    }

    fn normalized_range(&self, range: Range<usize>) -> Range<usize> {
        let start = self.floor_boundary(range.start);
        let end = self.ceil_boundary(range.end.max(start));
        start..end
    }

    pub fn previous_boundary(&self, offset: usize) -> usize {
        let offset = self.floor_boundary(offset);
        self.text
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        let offset = self.floor_boundary(offset);
        self.text
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.text.len())
    }

    pub fn move_to(&mut self, offset: usize) -> bool {
        if self.disabled {
            return false;
        }
        let offset = self.floor_boundary(offset);
        let changed = self.selected_range != (offset..offset) || self.selection_reversed;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        changed
    }

    pub fn select_to(&mut self, offset: usize) -> bool {
        if self.disabled {
            return false;
        }
        let offset = self.floor_boundary(offset);
        let previous = self.selected_range.clone();
        let previous_reversed = self.selection_reversed;
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            let start = self.selected_range.end;
            let end = self.selected_range.start;
            self.selected_range = start..end;
            self.selection_reversed = !self.selection_reversed;
        }
        previous != self.selected_range || previous_reversed != self.selection_reversed
    }

    pub fn move_left(&mut self) -> bool {
        let target = if self.selected_range.is_empty() {
            self.previous_boundary(self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(target)
    }

    pub fn move_right(&mut self) -> bool {
        let target = if self.selected_range.is_empty() {
            self.next_boundary(self.selected_range.end)
        } else {
            self.selected_range.end
        };
        self.move_to(target)
    }

    pub fn select_left(&mut self) -> bool {
        let target = self.previous_boundary(self.cursor_offset());
        self.select_to(target)
    }

    pub fn select_right(&mut self) -> bool {
        let target = self.next_boundary(self.cursor_offset());
        self.select_to(target)
    }

    pub fn move_home(&mut self) -> bool {
        self.move_to(0)
    }

    pub fn move_end(&mut self) -> bool {
        self.move_to(self.text.len())
    }

    pub fn select_all(&mut self) -> bool {
        if self.disabled {
            return false;
        }
        let changed = self.selected_range != (0..self.text.len()) || self.selection_reversed;
        self.selected_range = 0..self.text.len();
        self.selection_reversed = false;
        changed
    }

    fn delete_selection(&mut self) -> bool {
        if self.selected_range.is_empty() {
            return false;
        }
        let start = self.selected_range.start;
        let end = self.selected_range.end;
        self.text.replace_range(start..end, "");
        self.selected_range = start..start;
        self.selection_reversed = false;
        self.marked_range = None;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if !self.can_edit() {
            return false;
        }
        if self.selected_range.is_empty() {
            let cursor = self.cursor_offset();
            let previous = self.previous_boundary(cursor);
            if previous == cursor {
                return false;
            }
            self.selected_range = previous..cursor;
            self.selection_reversed = false;
        }
        self.delete_selection()
    }

    pub fn delete(&mut self) -> bool {
        if !self.can_edit() {
            return false;
        }
        if self.selected_range.is_empty() {
            let cursor = self.cursor_offset();
            let next = self.next_boundary(cursor);
            if next == cursor {
                return false;
            }
            self.selected_range = cursor..next;
            self.selection_reversed = false;
        }
        self.delete_selection()
    }

    pub fn replace_text_in_range(&mut self, range: Option<Range<usize>>, new_text: &str) -> bool {
        if !self.can_edit() {
            return false;
        }
        let range = self.normalized_range(
            range
                .or_else(|| self.marked_range.clone())
                .unwrap_or_else(|| self.selected_range.clone()),
        );
        let new_text = single_line(new_text);
        let changed = self.text[range.clone()] != new_text;
        let mut replacement =
            String::with_capacity(self.text.len() - (range.end - range.start) + new_text.len());
        replacement.push_str(&self.text[..range.start]);
        replacement.push_str(&new_text);
        replacement.push_str(&self.text[range.end..]);
        self.text = replacement;
        let cursor = range.start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        changed
    }

    pub fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
    ) -> bool {
        if !self.can_edit() {
            return false;
        }
        let range = self.normalized_range(
            range
                .or_else(|| self.marked_range.clone())
                .unwrap_or_else(|| self.selected_range.clone()),
        );
        let new_text = single_line(new_text);
        let changed = self.text[range.clone()] != new_text;
        let mut replacement =
            String::with_capacity(self.text.len() - (range.end - range.start) + new_text.len());
        replacement.push_str(&self.text[..range.start]);
        replacement.push_str(&new_text);
        replacement.push_str(&self.text[range.end..]);
        self.text = replacement;
        self.marked_range =
            (!new_text.is_empty()).then_some(range.start..range.start + new_text.len());

        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        let selected_relative = new_selected_range_utf16
            .unwrap_or_else(|| inserted_length_utf16..inserted_length_utf16);
        let selected_start_utf16 =
            insertion_start_utf16 + selected_relative.start.min(inserted_length_utf16);
        let selected_end_utf16 =
            insertion_start_utf16 + selected_relative.end.min(inserted_length_utf16);
        let start = self.offset_from_utf16(selected_start_utf16);
        let end = self.offset_from_utf16(selected_end_utf16).max(start);
        self.selected_range = start..end;
        self.selection_reversed = false;
        changed
    }

    pub fn unmark_text(&mut self) -> bool {
        self.marked_range.take().is_some()
    }

    pub fn insert_text(&mut self, new_text: &str) -> bool {
        self.replace_text_in_range(None, new_text)
    }

    /// Copies and removes the selection, returning the copied text.
    pub fn cut_selection(&mut self) -> Option<String> {
        if !self.can_edit() {
            return None;
        }
        let copied = self.selected_text()?.to_owned();
        self.delete_selection();
        Some(copied)
    }

    /// Maps a UTF-8 byte offset to a UTF-16 code-unit offset.
    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        let offset = self.floor_boundary(offset);
        self.text[..offset].encode_utf16().count()
    }

    /// Maps a UTF-16 code-unit offset to the nearest preceding UTF-8 boundary.
    pub fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf16_count = 0;
        for (index, character) in self.text.char_indices() {
            if utf16_count >= offset {
                return index;
            }
            utf16_count += character.len_utf16();
        }
        self.text.len()
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    pub fn utf16_len(&self) -> usize {
        self.text.encode_utf16().count()
    }

    pub fn set_selected_range_from_utf16(&mut self, range: Range<usize>) {
        if self.disabled {
            return;
        }
        self.selected_range = self.range_from_utf16(&range);
        self.selection_reversed = false;
    }
}

/// Change notifications emitted to the parent view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed(SharedString),
    Submit(SharedString),
}

/// Focused, theme-aware single-line input entity.
pub struct TextInput {
    state: TextInputState,
    placeholder: SharedString,
    aria_label: SharedString,
    element_id: SharedString,
    leading_icon: Option<IconName>,
    theme: Theme,
    focus_handle: FocusHandle,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            state: TextInputState::default(),
            placeholder: placeholder.into(),
            aria_label: "文本输入".into(),
            element_id: "vibecheck-text-input".into(),
            leading_icon: None,
            theme,
            focus_handle: cx.focus_handle().tab_stop(true),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
        }
    }

    pub fn with_text(mut self, text: impl AsRef<str>) -> Self {
        self.state.set_text(text);
        self
    }

    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.state.set_disabled(disabled);
        self
    }

    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.state.set_read_only(read_only);
        self
    }

    pub fn with_aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = label.into();
        self
    }

    pub fn with_element_id(mut self, id: impl Into<SharedString>) -> Self {
        self.element_id = id.into();
        self
    }

    /// Adds a decorative leading icon (for example a search glyph).
    pub fn with_leading_icon(mut self, icon_name: IconName) -> Self {
        self.leading_icon = Some(icon_name);
        self
    }

    pub fn text(&self) -> &str {
        self.state.text()
    }

    pub fn state(&self) -> &TextInputState {
        &self.state
    }

    pub fn is_disabled(&self) -> bool {
        self.state.is_disabled()
    }

    pub fn is_read_only(&self) -> bool {
        self.state.is_read_only()
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            self.theme = theme;
            cx.notify();
        }
    }

    pub fn set_text(&mut self, text: impl AsRef<str>, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.state.text().to_owned();
        self.state.set_text(text);
        self.last_layout = None;
        window.notify_text_input_changed(&self.focus_handle);
        if previous != self.state.text() {
            self.emit_changed(cx);
        }
        cx.notify();
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.clear() {
            window.notify_text_input_changed(&self.focus_handle);
            self.emit_changed(cx);
            cx.notify();
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.set_disabled(disabled) {
            if disabled && self.focus_handle.is_focused(window) {
                window.blur(cx);
            }
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn set_read_only(&mut self, read_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.set_read_only(read_only) {
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if !self.state.is_disabled() {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Changed(self.state.text().to_owned().into()));
    }

    fn finish_selection_change(
        &mut self,
        changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if changed {
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn finish_edit(&mut self, changed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if changed {
            window.notify_text_input_changed(&self.focus_handle);
            self.emit_changed(cx);
        }
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.backspace();
        if !changed
            && self.state.can_edit()
            && self.state.cursor_offset() == 0
            && self.state.selected_range().is_empty()
        {
            window.play_system_bell();
        }
        self.finish_edit(changed, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.delete();
        if !changed
            && self.state.can_edit()
            && self.state.cursor_offset() == self.state.text().len()
            && self.state.selected_range().is_empty()
        {
            window.play_system_bell();
        }
        self.finish_edit(changed, window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.move_left();
        self.finish_selection_change(changed, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.move_right();
        self.finish_selection_change(changed, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.select_left();
        self.finish_selection_change(changed, window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.select_right();
        self.finish_selection_change(changed, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.select_all();
        self.finish_selection_change(changed, window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.move_home();
        self.finish_selection_change(changed, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.state.move_end();
        self.finish_selection_change(changed, window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.can_edit() {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let changed = self.state.insert_text(&text);
            self.finish_edit(changed, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.state.selected_text().map(str::to_owned) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.state.cut_selection() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.finish_edit(true, window, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key.eq_ignore_ascii_case("enter")
            && !event.keystroke.modifiers.modified()
            && !self.state.is_disabled()
            && !self.state.is_read_only()
        {
            cx.emit(TextInputEvent::Submit(self.state.text().to_owned().into()));
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.is_disabled() {
            return;
        }
        window.focus(&self.focus_handle, cx);
        window.request_virtual_keyboard();
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        let changed = if event.modifiers.shift {
            self.state.select_to(offset)
        } else {
            self.state.move_to(offset)
        };
        self.finish_selection_change(changed, window, cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting && !self.state.is_disabled() {
            let offset = self.index_for_mouse_position(event.position);
            let changed = self.state.select_to(offset);
            self.finish_selection_change(changed, window, cx);
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.state.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.state.text().len();
        }
        self.state
            .floor_boundary(line.closest_index_for_x(position.x - bounds.left()))
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.state.is_disabled() {
            return None;
        }
        let range = self.state.range_from_utf16(&range_utf16);
        actual_range.replace(self.state.range_to_utf16(&range));
        Some(self.state.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.state.is_disabled() && !ignore_disabled_input {
            return None;
        }
        Some(UTF16Selection {
            range: self.state.range_to_utf16(&self.state.selected_range()),
            reversed: self.state.selection_reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.set_selected_range_from_utf16(range_utf16);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        (!self.state.is_disabled()).then(|| self.state.utf16_len())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.state
            .marked_range()
            .as_ref()
            .map(|range| self.state.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.unmark_text();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.can_edit() {
            return;
        }
        let range = range_utf16.map(|range| self.state.range_from_utf16(&range));
        let changed = self.state.replace_text_in_range(range, new_text);
        window.notify_text_input_changed(&self.focus_handle);
        if changed {
            self.emit_changed(cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.can_edit() {
            return;
        }
        let range = range_utf16.map(|range| self.state.range_from_utf16(&range));
        let changed =
            self.state
                .replace_and_mark_text_in_range(range, new_text, new_selected_range_utf16);
        window.notify_text_input_changed(&self.focus_handle);
        if changed {
            self.emit_changed(cx);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != self.state.text() {
            return None;
        }
        let range = self.state.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end),
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != self.state.text() {
            return None;
        }
        let utf8_index = last_layout.closest_index_for_x(line_point.x);
        Some(self.state.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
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
        _inspector_id: Option<&InspectorElementId>,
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
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let style = window.text_style();
        let is_empty = input.state.is_empty();
        let theme = &input.theme;
        let display_text: SharedString = if is_empty {
            input.placeholder.clone()
        } else {
            input.state.text().to_owned().into()
        };
        let text_color = if is_empty {
            if input.state.is_disabled() {
                theme.text_disabled
            } else {
                theme.text_faint
            }
        } else if input.state.is_disabled() {
            theme.text_disabled
        } else {
            theme.text_primary
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if !is_empty && let Some(marked_range) = input.state.marked_range() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end.saturating_sub(marked_range.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked_range.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);
        let cursor = input.state.cursor_offset();
        let selected_range = input.state.selected_range();
        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor_quad) = if is_empty || selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    theme.accent_text,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    theme.selection,
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor: cursor_quad,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, disabled) = {
            let input = self.input.read(cx);
            (input.focus_handle.clone(), input.state.is_disabled())
        };
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        if !disabled && let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().expect("shaped text line");
        line.paint(
            bounds.origin,
            window.line_height(),
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        )
        .unwrap();

        if !disabled
            && focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();
        let disabled = self.state.is_disabled();
        let read_only = self.state.is_read_only();
        let focused_bg = theme.bg_input_focus;
        let focused_border = theme.border_focus;
        let focus_ring = theme.focus_ring_shadow();
        let background = if disabled {
            theme.bg_input_disabled
        } else {
            theme.bg_input
        };
        let border = if disabled {
            theme.border_subtle
        } else if read_only {
            theme.border_strong
        } else {
            theme.border_strong
        };
        let text_color = if disabled {
            theme.text_disabled
        } else if read_only {
            theme.text_secondary
        } else {
            theme.text_primary
        };
        let leading_icon_color = if disabled {
            theme.text_disabled
        } else {
            theme.text_muted
        };
        let leading_icon = self.leading_icon;

        let container = div()
            .id(self.element_id.clone())
            .accessibility_id(self.element_id.clone())
            .key_context("TextInput")
            .role(Role::TextInput)
            .aria_label(self.aria_label.clone())
            .aria_value(self.state.text().to_owned())
            .aria_placeholder(self.placeholder.clone())
            .w_full()
            .h(px(44.))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(theme.radius_md))
            .border_1()
            .border_color(border)
            .bg(background)
            .px(px(13.))
            .gap(px(9.))
            .font(sans_font())
            .text_size(px(14.))
            .line_height(px(22.))
            .text_color(text_color);

        let interactive = container
            .track_focus(&self.focus_handle)
            .tab_stop(!disabled)
            .cursor(if disabled {
                CursorStyle::Arrow
            } else {
                CursorStyle::IBeam
            })
            .focus(move |style| {
                style
                    .bg(focused_bg)
                    .border_color(focused_border)
                    .shadow(focus_ring)
            })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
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
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move));

        interactive
            .when_some(leading_icon, |this, icon_name| {
                this.child(icon(icon_name, 17.0, leading_icon_color))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .child(TextElement { input: cx.entity() }),
            )
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

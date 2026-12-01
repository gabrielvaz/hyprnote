//! Unlocked fork: the rich-text editor's right-click menu (memos, summaries, briefs): Cut,
//! Copy and Paste with macOS's labels and shortcuts, running the same clipboard actions as
//! ⌘X, ⌘C and ⌘V. A right click outside the selection first moves the caret there, as on
//! macOS. Esc, a click outside or choosing an item closes it.

use gpui::{
    AnyElement, ClipboardEntry, ClipboardItem, Context, MouseButton, MouseDownEvent, Pixels, Point,
    SharedString, Window, div, prelude::*, px,
};

use super::{EditorPane, model::Selection};
use crate::ui::{
    a11y::Accessible,
    popover,
    theme::{is_dark, theme},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClipboardCommand {
    Cut,
    Copy,
    Paste,
}

impl ClipboardCommand {
    pub(super) const ALL: [Self; 3] = [Self::Cut, Self::Copy, Self::Paste];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
        }
    }

    /// The keyboard shortcut shown on the item's right.
    pub(super) fn shortcut(self) -> &'static str {
        let mac = cfg!(target_os = "macos");
        match self {
            Self::Cut if mac => "⌘X",
            Self::Copy if mac => "⌘C",
            Self::Paste if mac => "⌘V",
            Self::Cut => "Ctrl+X",
            Self::Copy => "Ctrl+C",
            Self::Paste => "Ctrl+V",
        }
    }

    /// Cut and Copy need a selection; Paste needs something on the clipboard; read-only
    /// editors only copy.
    pub(super) fn enabled(
        self,
        has_selection: bool,
        clipboard_filled: bool,
        read_only: bool,
    ) -> bool {
        match self {
            Self::Cut => has_selection && !read_only,
            Self::Copy => has_selection,
            Self::Paste => clipboard_filled && !read_only,
        }
    }
}

/// The open menu: where it was opened and whether the clipboard had anything then.
pub(super) struct ContextMenu {
    pub(super) position: Point<Pixels>,
    pub(super) clipboard_filled: bool,
}

/// The selection after a right click at `position`: macOS keeps a selection clicked inside
/// (its edges included) and otherwise moves the caret to the click. `None` leaves it as is.
pub(super) fn right_click_selection(selection: Selection, position: usize) -> Option<Selection> {
    let range = selection.range();
    if !selection.is_empty() && range.start <= position && position <= range.end {
        return None;
    }
    (selection != Selection::caret(position)).then(|| Selection::caret(position))
}

/// Whether a paste would have anything to insert.
pub(super) fn clipboard_filled(item: Option<&ClipboardItem>) -> bool {
    item.is_some_and(|item| {
        item.entries().iter().any(|entry| match entry {
            ClipboardEntry::String(string) => !string.text().is_empty(),
            ClipboardEntry::Image(_) => true,
            ClipboardEntry::ExternalPaths(paths) => !paths.paths().is_empty(),
        })
    })
}

impl EditorPane {
    pub(super) fn open_context_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_image = None;
        self.dragging = false;
        self.focus.focus(window, cx);
        if let Some(position) = self.hit(event.position)
            && let Some(model) = &mut self.model
            && let Some(selection) = right_click_selection(model.selection, position)
        {
            model.select(selection);
        }
        self.context_menu = Some(ContextMenu {
            position: event.position,
            clipboard_filled: clipboard_filled(cx.read_from_clipboard().as_ref()),
        });
        cx.notify();
    }

    pub(super) fn close_context_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.context_menu.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub(super) fn run_clipboard_command(
        &mut self,
        command: ClipboardCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.focus.focus(window, cx);
        match command {
            ClipboardCommand::Cut => self.copy(true, cx),
            ClipboardCommand::Copy => self.copy(false, cx),
            ClipboardCommand::Paste => self.paste_clipboard(false, window, cx),
        }
        cx.notify();
    }

    /// The fork's popovers round their rows like the other menus (`popover::ROW_RADIUS`).
    #[allow(clippy::disallowed_methods)]
    pub(super) fn context_menu_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let colors = theme(window);
        let dark = is_dark(window);
        let has_selection = self
            .model
            .as_ref()
            .is_some_and(|model| !model.selection.is_empty());
        let rows = ClipboardCommand::ALL.into_iter().map(|command| {
            let enabled = command.enabled(has_selection, menu.clipboard_filled, self.read_only);
            div()
                .id(SharedString::from(format!(
                    "editor-context-{}",
                    command.label()
                )))
                .a11y_menu_item(command.label())
                .aria_description(command.shortcut())
                .a11y_disabled(!enabled)
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .px_2()
                .py(px(4.))
                .rounded(px(popover::ROW_RADIUS))
                .text_sm()
                .line_height(px(20.))
                .when_else(
                    enabled,
                    |row| {
                        row.cursor_pointer()
                            .hover(|style| style.bg(colors.accent))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_command(command, window, cx);
                            }))
                    },
                    |row| row.opacity(0.4),
                )
                .child(command.label())
                .child(
                    div()
                        .text_color(colors.muted_foreground)
                        .child(command.shortcut()),
                )
        });
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(menu.position)
                    .snap_to_window()
                    .child(
                        popover::surface(
                            div()
                                .id("editor-context-menu")
                                .a11y_group(gpui::Role::Menu, "Edit")
                                .min_w(px(180.))
                                .p(px(6.))
                                .occlude()
                                .text_color(colors.popover_foreground)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    this.close_context_menu(cx);
                                })),
                            &colors,
                            dark,
                        )
                        .children(rows),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_follow_selection_clipboard_and_read_only() {
        use ClipboardCommand::*;
        // Nothing selected: Cut and Copy are off, Paste follows the clipboard.
        assert!(!Cut.enabled(false, true, false));
        assert!(!Copy.enabled(false, true, false));
        assert!(Paste.enabled(false, true, false));
        assert!(!Paste.enabled(true, false, false));
        // A selection in an editable note: everything with a filled clipboard.
        assert!(Cut.enabled(true, true, false));
        assert!(Copy.enabled(true, true, false));
        // Read-only: only Copy.
        assert!(!Cut.enabled(true, true, true));
        assert!(Copy.enabled(true, true, true));
        assert!(!Paste.enabled(true, true, true));
    }

    #[test]
    fn labels_and_shortcuts_read_like_macos() {
        let labels: Vec<_> = ClipboardCommand::ALL.map(ClipboardCommand::label).into();
        assert_eq!(labels, ["Cut", "Copy", "Paste"]);
        if cfg!(target_os = "macos") {
            let shortcuts: Vec<_> = ClipboardCommand::ALL.map(ClipboardCommand::shortcut).into();
            assert_eq!(shortcuts, ["⌘X", "⌘C", "⌘V"]);
        }
    }

    #[test]
    fn right_click_keeps_a_selection_it_lands_in() {
        let selection = Selection { anchor: 9, head: 4 };
        assert_eq!(right_click_selection(selection, 4), None);
        assert_eq!(right_click_selection(selection, 6), None);
        assert_eq!(right_click_selection(selection, 9), None);
    }

    #[test]
    fn right_click_outside_the_selection_moves_the_caret() {
        let selection = Selection { anchor: 4, head: 9 };
        assert_eq!(
            right_click_selection(selection, 2),
            Some(Selection::caret(2))
        );
        assert_eq!(
            right_click_selection(selection, 12),
            Some(Selection::caret(12))
        );
        // A bare caret moves to the click, and stays put when clicked where it is.
        let caret = Selection::caret(5);
        assert_eq!(right_click_selection(caret, 8), Some(Selection::caret(8)));
        assert_eq!(right_click_selection(caret, 5), None);
    }

    #[test]
    fn clipboard_counts_only_something_to_paste() {
        assert!(!clipboard_filled(None));
        assert!(!clipboard_filled(Some(&ClipboardItem::new_string(
            String::new()
        ))));
        assert!(clipboard_filled(Some(&ClipboardItem::new_string(
            "memo".into()
        ))));
    }
}

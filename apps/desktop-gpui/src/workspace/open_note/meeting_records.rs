//! Shipping's memo extras below the editor (`note-input/meeting-screen-gallery.tsx` and
//! `note-input/meeting-chat-highlights.tsx`): the shared screens and meeting chat captured
//! while the meeting was recorded. Nothing renders until something was captured.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Local};
use desktop_runtime::{CancellationToken, RuntimeHandle, SessionId};
use gpui::{
    ClipboardItem, Context, FocusHandle, FontWeight, HighlightStyle, Hsla, Image, ImageFormat,
    InteractiveText, MouseButton, MouseDownEvent, Pixels, Point, Render, SharedString, Size,
    StyledText, Task, UnderlineStyle, Window, div, point, prelude::*, px, rgb, size, svg,
};
use serde_json::{Value, json};

use crate::{
    application::toasts,
    editor::AttachmentService,
    meeting::schedule::{
        apps::MeetingChatDirection,
        records::{self, ChatRecord, ScreenRecord},
    },
    ui::{
        a11y::Accessible,
        popover,
        theme::{MEDIUM, RADIUS_LG, RADIUS_MD, Theme, is_dark, shadow_card, shadow_dialog, theme},
    },
};

/// Both kinds in one watch: screens in capture order, then the latest chat.
const QUERY: &str = "SELECT 'meeting_screen' AS kind, id, body, created_at FROM (
        SELECT id, body, created_at FROM session_documents
        WHERE session_id = ?1 AND kind = 'meeting_screen' AND deleted_at IS NULL
        ORDER BY sort_order ASC, created_at ASC)
    UNION ALL
    SELECT 'meeting_chat' AS kind, id, body, created_at FROM (
        SELECT id, body, created_at, sort_order FROM (
            SELECT id, body, created_at, sort_order FROM session_documents
            WHERE session_id = ?1 AND kind = 'meeting_chat' AND deleted_at IS NULL
              AND length(CAST(body AS BLOB)) <= 16384
            ORDER BY sort_order DESC, created_at DESC, id DESC LIMIT 1000)
        ORDER BY sort_order, created_at, id)";

/// Unlocked fork: a shared screen leaves the gallery by tombstone, like a removed summary, so
/// sync sees the delete and undo can bring back exactly this row. The image stays in the
/// note's attachments, as it does when an image is removed from the memo.
const DELETE_SCREEN_SQL: &str = "UPDATE session_documents SET deleted_at = ?1, updated_at = ?1
    WHERE id = ?2 AND session_id = ?3 AND kind = 'meeting_screen' AND deleted_at IS NULL";

/// Unlocked fork: undo restores only the row the matching delete tombstoned.
const RESTORE_SCREEN_SQL: &str = "UPDATE session_documents SET deleted_at = NULL, updated_at = ?1
    WHERE id = ?2 AND session_id = ?3 AND kind = 'meeting_screen' AND deleted_at = ?4";

/// Shipping's `UNDO_TIMEOUT_MS`, as the note delete's Undo toast uses it.
const UNDO_TIMEOUT: Duration = Duration::from_secs(5);

/// Unlocked fork: the room the viewer leaves around the image for its buttons and caption.
const VIEWER_SIDE: f32 = 72.;
const VIEWER_TOP: f32 = 56.;
const VIEWER_BOTTOM: f32 = 64.;

/// Unlocked fork: the shared screen's right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScreenAction {
    Open,
    Download,
    Copy,
    Delete,
}

impl ScreenAction {
    const ALL: [Self; 4] = [Self::Open, Self::Download, Self::Copy, Self::Delete];

    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Download => "Download",
            Self::Copy => "Copy image",
            Self::Delete => "Delete",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Open => "chat/ArrowExpandIcon.svg",
            Self::Download => "chat/Download01Icon.svg",
            Self::Copy => "chat/CopyIcon.svg",
            Self::Delete => "chat/TrashIcon.svg",
        }
    }
}

pub struct MeetingRecords {
    chat: Vec<ChatRecord>,
    screens: Vec<ScreenRecord>,
    sources: HashMap<String, Arc<PathBuf>>,
    resolving: HashSet<String>,
    attachments: AttachmentService,
    session: SessionId,
    // Unlocked fork: the open viewer and right-click menu, by record id.
    runtime: RuntimeHandle,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    viewer: Option<String>,
    menu: Option<(Point<Pixels>, String)>,
    /// Unlocked fork: the shared screen waiting for the user to confirm its deletion.
    confirm_delete: Option<String>,
    _watch: Task<()>,
}

impl MeetingRecords {
    pub fn new(
        runtime: RuntimeHandle,
        attachments: AttachmentService,
        session: SessionId,
        cx: &mut Context<Self>,
    ) -> Self {
        let reply = runtime.watch_query(QUERY.into(), vec![json!(session)]);
        let watch = cx.spawn(async move |this, cx| {
            let Ok(mut watch) = async { reply?.receive().await }.await else {
                return;
            };
            loop {
                if watch.terminal_error().is_some() || watch.errors.try_recv().is_ok() {
                    break;
                }
                let rows = watch.snapshots.borrow_and_update().rows.clone();
                if this.update(cx, |this, cx| this.replace(&rows, cx)).is_err()
                    || watch.snapshots.changed().await.is_err()
                {
                    break;
                }
            }
            let _ = watch.unsubscribe().await;
        });
        Self {
            chat: Vec::new(),
            screens: Vec::new(),
            sources: HashMap::new(),
            resolving: HashSet::new(),
            attachments,
            session,
            runtime,
            focus: cx.focus_handle(),
            return_focus: None,
            viewer: None,
            menu: None,
            confirm_delete: None,
            _watch: watch,
        }
    }

    fn replace(&mut self, rows: &[Value], cx: &mut Context<Self>) {
        let (screens, chat): (Vec<Value>, Vec<Value>) = rows
            .iter()
            .cloned()
            .partition(|row| row["kind"] == "meeting_screen");
        let chat = records::parse_chat(&chat);
        let screens = records::parse_screens(&screens);
        for record in &screens {
            self.resolve(record.attachment_id.clone(), cx);
        }
        if chat != self.chat || screens != self.screens {
            // Unlocked fork: a screen deleted elsewhere closes its viewer and menu.
            let present = |id: &String| screens.iter().any(|record| &record.id == id);
            if self.viewer.as_ref().is_some_and(|id| !present(id)) {
                self.viewer = None;
            }
            if self.menu.as_ref().is_some_and(|(_, id)| !present(id)) {
                self.menu = None;
            }
            self.chat = chat;
            self.screens = screens;
            cx.notify();
        }
    }

    fn resolve(&mut self, id: String, cx: &mut Context<Self>) {
        if self.sources.contains_key(&id) || !self.resolving.insert(id.clone()) {
            return;
        }
        let attachments = self.attachments.clone();
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let result = attachments
                .resolve(session, id.clone(), CancellationToken::new())
                .await;
            let _ = this.update(cx, |this, cx| {
                this.resolving.remove(&id);
                if let Ok(preview) = result {
                    this.sources.insert(id, preview.path);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Unlocked fork: opening, saving, copying and deleting a shared screen.
impl MeetingRecords {
    fn record(&self, id: &str) -> Option<&ScreenRecord> {
        self.screens.iter().find(|record| record.id == id)
    }

    fn open_viewer(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if self.viewer.is_none() {
            self.return_focus = window.focused(cx);
        }
        self.viewer = Some(id);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.viewer = None;
        if let Some(focus) = self.return_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn step_viewer(&mut self, forward: bool, cx: &mut Context<Self>) {
        let current = self
            .viewer
            .as_ref()
            .and_then(|id| self.screens.iter().position(|record| &record.id == id));
        if let Some(index) = current.and_then(|index| step(self.screens.len(), index, forward)) {
            self.viewer = Some(self.screens[index].id.clone());
            self.menu = None;
            cx.notify();
        }
    }

    fn choose(
        &mut self,
        action: ScreenAction,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        match action {
            ScreenAction::Open => self.open_viewer(id, window, cx),
            ScreenAction::Download => self.download(&id, cx),
            ScreenAction::Copy => self.copy_image(&id, cx),
            ScreenAction::Delete => self.request_delete(id, cx),
        }
        cx.notify();
    }

    /// Unlocked fork: deleting a shared screen always asks first.
    fn request_delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = None;
        self.confirm_delete = Some(id);
        cx.notify();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.confirm_delete.take() {
            self.delete(id, window, cx);
        }
        cx.notify();
    }

    fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        cx.notify();
    }

    fn source(&self, id: &str) -> Option<(ScreenRecord, Arc<PathBuf>)> {
        let record = self.record(id)?.clone();
        let path = self.sources.get(&record.attachment_id)?.clone();
        Some((record, path))
    }

    /// Saves a copy through the save dialog, in Downloads as `<note title> <time>.<ext>`.
    fn download(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((record, path)) = self.source(id) else {
            toasts::error("This shared screen is not available on this Mac", cx);
            return;
        };
        let title = self.runtime.read_rows(
            "SELECT title FROM sessions WHERE id = ?".into(),
            vec![json!(self.session)],
        );
        cx.spawn(async move |this, cx| {
            let title = async { title?.receive().await }
                .await
                .ok()
                .and_then(|rows| rows.first()?["title"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let name = download_name(&title, &record.captured_at, &path);
            let directory = dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_default();
            let Ok(target) =
                this.update(cx, |_, cx| cx.prompt_for_new_path(&directory, Some(&name)))
            else {
                return;
            };
            let Ok(Ok(Some(target))) = target.await else {
                return;
            };
            let saved = target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or(name);
            let copied = cx
                .background_spawn(async move { std::fs::copy(&*path, &target) })
                .await;
            let _ = this.update(cx, |_, cx| match copied {
                Ok(_) => toasts::success(format!("Saved {saved}"), cx),
                Err(error) => {
                    tracing::error!(%error, "shared screen download failed");
                    toasts::error("Could not save the shared screen", cx)
                }
            });
        })
        .detach();
    }

    fn copy_image(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((_, path)) = self.source(id) else {
            toasts::error("This shared screen is not available on this Mac", cx);
            return;
        };
        let format = image_format(&path);
        cx.spawn(async move |this, cx| {
            let bytes = cx
                .background_spawn(async move { std::fs::read(&*path) })
                .await;
            let _ = this.update(cx, |_, cx| match bytes {
                Ok(bytes) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(
                        format, bytes,
                    )));
                    toasts::success("Image copied to clipboard", cx);
                }
                Err(error) => {
                    tracing::error!(%error, "shared screen copy failed");
                    toasts::error("Could not copy the shared screen", cx)
                }
            });
        })
        .detach();
    }

    /// Tombstones the screen at once; an Undo toast brings it back for five seconds.
    fn delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.as_ref() == Some(&id) {
            let index = self.screens.iter().position(|record| record.id == id);
            let neighbour = index
                .and_then(|index| {
                    step(self.screens.len(), index, true)
                        .or_else(|| step(self.screens.len(), index, false))
                })
                .map(|index| self.screens[index].id.clone());
            match neighbour {
                Some(next) => self.viewer = Some(next),
                None => self.close_viewer(window, cx),
            }
        }
        let tombstone = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let session = self.session.clone();
        let params = vec![json!(tombstone), json!(id), json!(session)];
        let reply = self.runtime.submit(move |services| async move {
            services
                .executor
                .execute(DELETE_SCREEN_SQL.into(), params)
                .await
                .map_err(crate::workspace::mutations::failure)?;
            Ok(())
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = async { reply?.receive().await }.await;
            let _ = this.update(cx, |_, cx| {
                if let Err(error) = result {
                    tracing::error!(%error, "shared screen delete failed");
                    toasts::error("Could not delete the shared screen", cx);
                    return;
                }
                toasts::show(
                    toasts::Toast::info("Shared screen deleted")
                        .id(format!("meeting-screen-deleted-{id}"))
                        .duration(UNDO_TIMEOUT)
                        .gauge(Instant::now(), UNDO_TIMEOUT)
                        .action("Undo", move |_, cx| {
                            restore(&runtime, id.clone(), session.clone(), tombstone.clone(), cx)
                        }),
                    cx,
                );
            });
        })
        .detach();
        cx.notify();
    }
}

fn restore(
    runtime: &RuntimeHandle,
    id: String,
    session: SessionId,
    tombstone: String,
    cx: &mut gpui::App,
) {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let params = vec![json!(now), json!(id), json!(session), json!(tombstone)];
    let reply = runtime.submit(move |services| async move {
        services
            .executor
            .execute(RESTORE_SCREEN_SQL.into(), params)
            .await
            .map_err(crate::workspace::mutations::failure)?;
        Ok(())
    });
    cx.spawn(async move |cx| {
        if let Err(error) = async { reply?.receive().await }.await {
            tracing::error!(%error, "shared screen restore failed");
            cx.update(|cx| toasts::error("Could not restore the shared screen", cx));
        }
    })
    .detach();
}

/// The neighbouring screen's index, without wrapping around.
fn step(len: usize, index: usize, forward: bool) -> Option<usize> {
    if forward {
        (index + 1 < len).then_some(index + 1)
    } else {
        index.checked_sub(1)
    }
}

/// The image's size scaled to fit `available`, keeping its aspect ratio (16:9 when unknown).
fn fit(width: u32, height: u32, available: Size<f32>) -> Size<f32> {
    let (width, height) = if width > 0 && height > 0 {
        (width as f32, height as f32)
    } else {
        (16., 9.)
    };
    let scale = (available.width / width)
        .min(available.height / height)
        .max(0.);
    size(width * scale, height * scale)
}

fn image_format(path: &Path) -> ImageFormat {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => ImageFormat::Png,
        Some("webp") => ImageFormat::Webp,
        Some("gif") => ImageFormat::Gif,
        _ => ImageFormat::Jpeg,
    }
}

/// `<note title> <yyyy-mm-dd> at <hh.mm.ss>.<ext>` like macOS screenshots, in local time,
/// with characters a file name can't hold replaced.
fn download_name(title: &str, captured_at: &str, path: &Path) -> String {
    let title: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = title.trim_start_matches('.').trim().to_owned();
    let mut title = if title.is_empty() {
        "Shared screen".to_owned()
    } else {
        title
    };
    if let Some((cut, _)) = title.char_indices().nth(80) {
        title.truncate(cut);
        title = title.trim_end().to_owned();
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| !extension.is_empty())
        .map_or_else(|| "jpg".to_owned(), str::to_ascii_lowercase);
    match DateTime::parse_from_rfc3339(captured_at) {
        Ok(time) => format!(
            "{title} {}.{extension}",
            time.with_timezone(&Local).format("%Y-%m-%d at %H.%M.%S")
        ),
        Err(_) => format!("{title}.{extension}"),
    }
}

/// Shipping's section: `mx-auto mt-4 mb-6 w-full max-w-3xl rounded-xl border px-3 py-2.5`.
fn section(colors: Theme, title: &'static str) -> gpui::Div {
    div()
        .mx_auto()
        .mt_4()
        .mb_6()
        .w_full()
        .max_w(px(768.))
        // Unlocked fork: the Meeting chat and Shared screens boxes have rounded corners.
        .rounded(RADIUS_LG)
        .border_1()
        .border_color(colors.border.opacity(0.7))
        .bg(colors.muted.opacity(0.3))
        .px_3()
        .py(px(10.))
        .child(
            div()
                .mb_2()
                .text_xs()
                .line_height(px(16.))
                .font_weight(MEDIUM)
                .text_color(colors.muted_foreground)
                .child(title),
        )
}

fn local_time(captured_at: &str) -> String {
    DateTime::parse_from_rfc3339(captured_at)
        .map(|time| time.with_timezone(&Local).format("%-I:%M %p").to_string())
        .unwrap_or_default()
}

/// Shipping's `splitMeetingChatText`: the record's http(s) links found in the text.
fn link_ranges(text: &str, links: &[String]) -> Vec<(Range<usize>, String)> {
    let mut unique: Vec<&String> = Vec::new();
    for link in links {
        if text.contains(link.as_str()) && !unique.contains(&link) {
            unique.push(link);
        }
    }
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let next = unique
            .iter()
            .filter_map(|link| {
                text[cursor..]
                    .find(link.as_str())
                    .map(|at| (cursor + at, *link))
            })
            .min_by_key(|(at, _)| *at);
        let Some((at, link)) = next else {
            break;
        };
        ranges.push((at..at + link.len(), link.clone()));
        cursor = at + link.len();
    }
    ranges
}

fn chat_row(index: usize, record: &ChatRecord, colors: Theme) -> gpui::Div {
    let direction = match record.direction {
        Some(MeetingChatDirection::Outgoing) => Some("sent"),
        Some(MeetingChatDirection::Incoming) => Some("received"),
        None => None,
    };
    let metadata: Vec<&str> = [
        record.timestamp.as_deref(),
        record.sender.as_deref(),
        direction,
    ]
    .into_iter()
    .flatten()
    .filter(|value| !value.is_empty())
    .collect();
    let mut label = records::platform_label(&record.platform).to_owned();
    if !metadata.is_empty() {
        label = format!("{label} · {}", metadata.join(" · "));
    }
    let links = link_ranges(&record.text, &record.links);
    let highlight = HighlightStyle {
        color: Some(colors.primary),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(colors.primary),
            wavy: false,
        }),
        ..HighlightStyle::default()
    };
    let styled = StyledText::new(SharedString::from(record.text.clone()))
        .with_highlights(links.iter().map(|(range, _)| (range.clone(), highlight)));
    let text = if links.is_empty() {
        styled.into_any_element()
    } else {
        let ranges = links.iter().map(|(range, _)| range.clone()).collect();
        InteractiveText::new(("meeting-chat-text", index), styled)
            .on_click(ranges, move |index, _, cx| cx.open_url(&links[index].1))
            .into_any_element()
    };
    div()
        .text_sm()
        .line_height(px(20.))
        .text_color(colors.foreground)
        .child(
            div()
                .text_xs()
                .line_height(px(16.))
                .text_color(colors.muted_foreground)
                .child(label),
        )
        .child(div().child(text))
}

/// The caption under a thumbnail and in the viewer: the platform and local capture time.
fn screen_label(record: &ScreenRecord) -> String {
    record.caption(&local_time(&record.captured_at))
}

fn icon(path: &'static str, size: f32, color: Hsla) -> gpui::Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

impl MeetingRecords {
    /// Unlocked fork: a thumbnail opens the viewer on click and the menu on right click, with
    /// a pointer and a ring on hover.
    fn thumbnail(
        &self,
        index: usize,
        record: &ScreenRecord,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = screen_label(record);
        let ratio = if record.width > 0 && record.height > 0 {
            record.width as f32 / record.height as f32
        } else {
            16. / 9.
        };
        let open_id = record.id.clone();
        let menu_id = record.id.clone();
        let menu_open = self.menu.as_ref().is_some_and(|(_, id)| id == &record.id);
        let group = SharedString::from(format!("meeting-screen-group-{index}"));
        let actions = self.hover_actions(index, record, group.clone(), colors, cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(("meeting-screen", index))
                    .group(group)
                    .relative()
                    .a11y_button(format!("Open shared screen, {label}"))
                    .aria_description("Hover or right-click for Copy image, Save and Delete.")
                    .w_full()
                    .aspect_ratio(ratio)
                    .rounded(RADIUS_MD)
                    .overflow_hidden()
                    .border_1()
                    .border_color(if menu_open {
                        colors.ring
                    } else {
                        colors.border.opacity(0.)
                    })
                    .bg(colors.muted)
                    .cursor_pointer()
                    .hover(|style| style.border_color(colors.ring).opacity(0.92))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_viewer(open_id.clone(), window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.menu = Some((event.position, menu_id.clone()));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .children(self.sources.get(&record.attachment_id).map(|path| {
                        gpui::img(path.as_ref().clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain)
                    }))
                    .child(actions),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(colors.muted_foreground)
                    .child(label),
            )
    }

    /// Unlocked fork: the right-click menu, on the shared popover surface.
    fn menu_view(
        &self,
        position: Point<Pixels>,
        id: String,
        window: &Window,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dark = is_dark(window);
        let red: Hsla = rgb(if dark { 0xf87171 } else { 0xdc2626 }).into();
        let red_bg: Hsla = rgb(if dark { 0x450a0a } else { 0xfef2f2 }).into();
        let available = self.source(&id).is_some();
        let rows = ScreenAction::ALL.into_iter().map(|action| {
            let destructive = action == ScreenAction::Delete;
            let disabled =
                matches!(action, ScreenAction::Download | ScreenAction::Copy) && !available;
            let id = id.clone();
            let separator = destructive.then(|| {
                div()
                    .mx(px(-4.))
                    .my_1()
                    .h(px(1.))
                    .bg(colors.muted)
                    .into_any_element()
            });
            let row = div()
                .id(SharedString::from(format!(
                    "meeting-screen-menu-{}",
                    action.label()
                )))
                .a11y_menu_item(action.label())
                .a11y_disabled(disabled)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py(px(6.))
                .rounded(popover::ROW)
                .text_sm()
                .line_height(px(20.))
                .when(destructive, |row| row.text_color(red))
                .when_else(
                    disabled,
                    |row| row.opacity(0.5),
                    |row| {
                        row.cursor_pointer()
                            .hover(move |style| {
                                style.bg(if destructive { red_bg } else { colors.accent })
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(action, id.clone(), window, cx)
                            }))
                    },
                )
                .child(icon(
                    action.icon(),
                    16.,
                    if destructive {
                        red
                    } else {
                        colors.popover_foreground
                    },
                ))
                .child(action.label())
                .into_any_element();
            separator.into_iter().chain([row])
        });
        gpui::deferred(
            gpui::anchored().position(position).snap_to_window().child(
                popover::surface(
                    div()
                        .id("meeting-screen-menu")
                        .a11y_group(gpui::Role::Menu, "Shared screen")
                        .w(px(200.))
                        .p(px(6.))
                        .occlude()
                        .text_color(colors.popover_foreground)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        })),
                    &colors,
                    dark,
                )
                .children(rows.flatten()),
            ),
        )
        .with_priority(3)
    }

    /// Unlocked fork: the screen fit to the window over a dimmed note; Esc, a click outside
    /// or the close button closes it, the arrows step through the gallery.
    fn viewer_view(
        &self,
        id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let index = self.screens.iter().position(|record| record.id == id)?;
        let record = &self.screens[index];
        let viewport = window.viewport_size();
        let available = size(
            (f32::from(viewport.width) - 2. * VIEWER_SIDE).max(0.),
            (f32::from(viewport.height) - VIEWER_TOP - VIEWER_BOTTOM).max(0.),
        );
        let fitted = fit(record.width, record.height, available);
        let count = self.screens.len();
        let caption = if count > 1 {
            format!("{} · {} of {count}", screen_label(record), index + 1)
        } else {
            screen_label(record)
        };
        let white = gpui::white();
        let button = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .a11y_button(label)
                .size(px(36.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.45))
                .cursor_pointer()
                .hover(|style| style.bg(gpui::black().opacity(0.7)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(path, 18., white))
        };
        let menu_id = record.id.clone();
        let image = div()
            .id("meeting-screen-viewer-image")
            .w(px(fitted.width))
            .h(px(fitted.height))
            .rounded(RADIUS_LG)
            .overflow_hidden()
            .bg(gpui::black())
            .shadow(shadow_dialog(true))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.menu = Some((event.position, menu_id.clone()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .children(self.sources.get(&record.attachment_id).map(|path| {
                gpui::img(path.as_ref().clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain)
            }));
        let previous = step(count, index, false).map(|_| {
            div()
                .absolute()
                .left(px((VIEWER_SIDE - 36.) / 2.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(
                    button(
                        "meeting-screen-viewer-previous",
                        "Previous shared screen",
                        "workspace/ArrowLeft01Icon.svg",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_viewer(false, cx))),
                )
        });
        let next = step(count, index, true).map(|_| {
            div()
                .absolute()
                .right(px((VIEWER_SIDE - 36.) / 2.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(
                    button(
                        "meeting-screen-viewer-next",
                        "Next shared screen",
                        "workspace/ArrowRight01Icon.svg",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_viewer(true, cx))),
                )
        });
        Some(
            gpui::deferred(
                gpui::anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("meeting-screen-viewer")
                        .a11y_dialog("Shared screen")
                        .aria_description(caption.clone())
                        .track_focus(&self.focus)
                        .relative()
                        .w(viewport.width)
                        .h(viewport.height)
                        .occlude()
                        .bg(gpui::black().opacity(0.8))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.close_viewer(window, cx)),
                        )
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "escape" if this.menu.is_some() => this.menu = None,
                                "escape" => this.close_viewer(window, cx),
                                "left" => this.step_viewer(false, cx),
                                "right" => this.step_viewer(true, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .child(image)
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(VIEWER_BOTTOM))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .line_height(px(20.))
                                .text_color(white.opacity(0.85))
                                .child(caption),
                        )
                        .children(previous)
                        .children(next)
                        .child(
                            div()
                                .absolute()
                                .top(px((VIEWER_TOP - 36.) / 2.))
                                .right(px((VIEWER_SIDE - 36.) / 2.))
                                .child(
                                    button(
                                        "meeting-screen-viewer-close",
                                        "Close",
                                        "chat/XIcon.svg",
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| this.close_viewer(window, cx),
                                    )),
                                ),
                        ),
                ),
            )
            .with_priority(2),
        )
    }
}

impl Render for MeetingRecords {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        let gallery = (!self.screens.is_empty()).then(|| {
            let thumbnails: Vec<_> = self
                .screens
                .iter()
                .enumerate()
                .map(|(index, record)| self.thumbnail(index, record, colors, cx))
                .collect();
            section(colors, "Shared screens")
                .child(div().grid().grid_cols(2).gap_2().children(thumbnails))
        });
        let chat = (!self.chat.is_empty()).then(|| {
            section(colors, "Meeting chat").child(
                div().flex().flex_col().gap_2().children(
                    self.chat
                        .iter()
                        .enumerate()
                        .map(|(index, record)| chat_row(index, record, colors)),
                ),
            )
        });
        let viewer = self
            .viewer
            .clone()
            .and_then(|id| self.viewer_view(&id, window, cx));
        let menu = self
            .menu
            .clone()
            .map(|(position, id)| self.menu_view(position, id, window, colors, cx));
        let confirm = self
            .confirm_delete
            .is_some()
            .then(|| self.confirm_view(window, colors, cx));
        let empty = gallery.is_none() && chat.is_none();
        // The memo editor's 24px bottom padding comes before shipping's sections.
        div()
            .w_full()
            .px_3()
            .when(!empty, |view| view.pt(px(24.)))
            .font_weight(FontWeight::NORMAL)
            .children(gallery)
            .children(chat)
            .children(viewer)
            .children(menu)
            .children(confirm)
    }
}

impl MeetingRecords {
    /// Unlocked fork: "Delete this shared screen?" over everything, viewer included.
    fn confirm_view(
        &self,
        window: &Window,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        use crate::workspace::resource_list::{dialog_button, glass_dialog};
        let title = "Delete this shared screen?";
        let detail = "It is removed from the note. You can undo this for a few seconds.";
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(0.), px(0.)))
                .child(
                    div()
                        .id("meeting-screen-confirm")
                        .w(window.viewport_size().width)
                        .h(window.viewport_size().height)
                        .occlude()
                        .bg(gpui::rgba(0x00000066))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            glass_dialog(colors)
                                .a11y_dialog(title)
                                .on_mouse_down_out(
                                    cx.listener(|this, _, _, cx| this.cancel_delete(cx)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap_2()
                                        .text_center()
                                        .text_size(px(13.))
                                        .child(
                                            div()
                                                .line_height(px(20.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(title),
                                        )
                                        .child(div().w_full().line_height(px(17.7)).child(detail)),
                                )
                                .child(
                                    div()
                                        .grid()
                                        .grid_cols(2)
                                        .gap_2()
                                        .child(
                                            dialog_button("dialog-cancel", "Cancel", false, colors)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_delete(cx)
                                                })),
                                        )
                                        .child(
                                            dialog_button("dialog-confirm", "Delete", true, colors)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.confirm_delete(window, cx)
                                                })),
                                        ),
                                ),
                        ),
                ),
        )
        .with_priority(4)
    }

    /// Unlocked fork: Copy, Save and Delete in the thumbnail's top-right corner on hover.
    fn hover_actions(
        &self,
        index: usize,
        record: &ScreenRecord,
        group: SharedString,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let available = self.source(&record.id).is_some();
        let actions = [
            (ScreenAction::Copy, "Copy image"),
            (ScreenAction::Download, "Save"),
            (ScreenAction::Delete, "Delete"),
        ];
        div()
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .flex()
            .gap_1()
            .opacity(0.)
            .group_hover(group, |style| style.opacity(1.))
            .children(
                actions
                    .into_iter()
                    .filter(|(action, _)| available || *action == ScreenAction::Delete)
                    .map(|(action, label)| {
                        let id = record.id.clone();
                        div()
                            .id(SharedString::from(format!(
                                "meeting-screen-{index}-{}",
                                action.label()
                            )))
                            .a11y_button(label)
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_MD)
                            .border_1()
                            .border_color(colors.border.opacity(0.7))
                            .bg(colors.card.opacity(0.94))
                            .shadow(shadow_card(super::is_dark(colors)))
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.accent))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.choose(action, id.clone(), window, cx);
                            }))
                            .child(icon(action.icon(), 14., colors.foreground))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_the_record_lists_become_clickable_ranges() {
        let text = "Deck https://a.test/x and https://a.test/x again, not https://b.test";
        let ranges = link_ranges(text, &["https://a.test/x".into(), "https://c.test".into()]);
        assert_eq!(
            ranges
                .iter()
                .map(|(range, _)| &text[range.clone()])
                .collect::<Vec<_>>(),
            vec!["https://a.test/x", "https://a.test/x"]
        );
    }

    #[test]
    fn download_names_follow_the_note_title_and_local_capture_time() {
        let captured = "2026-11-17T10:02:33.000Z";
        let time = DateTime::parse_from_rfc3339(captured)
            .unwrap()
            .with_timezone(&Local)
            .format("%Y-%m-%d at %H.%M.%S")
            .to_string();
        let path = Path::new("/vault/s/attachments/shared-screen.JPG");
        assert_eq!(
            download_name("Weekly sync", captured, path),
            format!("Weekly sync {time}.jpg")
        );
        assert_eq!(
            download_name("  Q4: plan / review?  ", captured, path),
            format!("Q4 plan review {time}.jpg")
        );
        assert_eq!(
            download_name("", captured, Path::new("/a/b.png")),
            format!("Shared screen {time}.png")
        );
        assert_eq!(
            download_name("..hidden", "not a time", Path::new("/a/b")),
            "hidden.jpg"
        );
        let long = download_name(&"é".repeat(200), "", path);
        assert_eq!(long, format!("{}.jpg", "é".repeat(80)));
    }

    #[test]
    fn the_viewer_steps_without_wrapping_and_fits_the_window() {
        assert_eq!(step(3, 0, true), Some(1));
        assert_eq!(step(3, 2, true), None);
        assert_eq!(step(3, 0, false), None);
        assert_eq!(step(3, 2, false), Some(1));
        assert_eq!(fit(1920, 1080, size(960., 960.)), size(960., 540.));
        assert_eq!(fit(1000, 2000, size(800., 500.)), size(250., 500.));
        assert_eq!(fit(0, 0, size(160., 900.)), size(160., 90.));
        assert_eq!(image_format(Path::new("a.PNG")), ImageFormat::Png);
        assert_eq!(image_format(Path::new("a.jpeg")), ImageFormat::Jpeg);
    }

    #[test]
    fn deleting_a_shared_screen_tombstones_only_it_and_undo_restores_it() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
            database: directory.path().join("library.sqlite"),
        })
        .unwrap();
        futures::executor::block_on(ready.receive()).unwrap();
        let run = |sql: &'static str, params: Vec<Value>| {
            futures::executor::block_on(async {
                runtime
                    .submit(move |services| async move {
                        services
                            .executor
                            .execute(sql.into(), params)
                            .await
                            .map_err(crate::workspace::mutations::failure)
                    })
                    .unwrap()
                    .receive()
                    .await
                    .unwrap()
            })
        };
        run(
            "INSERT INTO sessions(id,title) VALUES ('s','Sync'), ('t','Other')",
            vec![],
        );
        run(
            "INSERT INTO session_documents(id,session_id,kind,body_format,body,sort_order) VALUES
                ('s:meeting-screen:a','s','meeting_screen','json','{}',1),
                ('s:meeting-screen:b','s','meeting_screen','json','{}',2),
                ('s:summary','s','summary','markdown','## Summary',0)",
            vec![],
        );
        let screens = || {
            run(QUERY, vec![json!("s")])
                .iter()
                .filter(|row| row["kind"] == "meeting_screen")
                .map(|row| row["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let tombstone = "2026-11-17T10:00:00.000Z";
        // Another note's id, another kind and the wrong session are left alone.
        run(
            DELETE_SCREEN_SQL,
            vec![json!(tombstone), json!("s:meeting-screen:a"), json!("t")],
        );
        run(
            DELETE_SCREEN_SQL,
            vec![json!(tombstone), json!("s:summary"), json!("s")],
        );
        assert_eq!(screens(), ["s:meeting-screen:a", "s:meeting-screen:b"]);
        run(
            DELETE_SCREEN_SQL,
            vec![json!(tombstone), json!("s:meeting-screen:a"), json!("s")],
        );
        assert_eq!(screens(), ["s:meeting-screen:b"]);
        let row = run(
            "SELECT deleted_at, updated_at FROM session_documents WHERE id = 's:meeting-screen:a'",
            vec![],
        );
        assert_eq!(row[0]["deleted_at"], tombstone);
        assert_eq!(row[0]["updated_at"], tombstone);
        // Undo needs the delete's own tombstone.
        let later = "2026-11-17T10:00:03.000Z";
        run(
            RESTORE_SCREEN_SQL,
            vec![
                json!(later),
                json!("s:meeting-screen:a"),
                json!("s"),
                json!("2026-01-01T00:00:00.000Z"),
            ],
        );
        assert_eq!(screens(), ["s:meeting-screen:b"]);
        run(
            RESTORE_SCREEN_SQL,
            vec![
                json!(later),
                json!("s:meeting-screen:a"),
                json!("s"),
                json!(tombstone),
            ],
        );
        assert_eq!(screens(), ["s:meeting-screen:a", "s:meeting-screen:b"]);
    }
}

//! Unlocked fork: the note header's Notion delivery indicator, left of Copy, and the "⋯"
//! menu's Send to Notion / Open in Notion rows. State lives in
//! [`crate::workspace::notion_delivery`]; this file only shows it.

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, MouseButton, Render, SharedString, Subscription, Window, div, prelude::*,
    px,
};

use super::{MenuAction, MenuItem, NoteView, icon, is_dark, neutral};
use crate::{
    meeting::{live::SessionMode, widgets::spinner},
    ui::{
        a11y::Accessible,
        theme::{RADIUS_MD, RADIUS_SM, Theme, theme},
    },
    workspace::{
        automation_runner,
        notion_delivery::{self, Indicator, NotionDeliveries},
    },
};

#[derive(Default)]
pub(super) struct NotionUi {
    /// The open note's indicator as last rendered; `None` hides it and its menu rows.
    indicator: Option<Indicator>,
    /// An automatic summary was queued for the note when it opened.
    summary_pending: bool,
    /// The Failed state's popover with the error and Retry.
    popover: bool,
}

/// Re-renders the note whenever a delivery starts, finishes or loads.
pub(super) fn observe(cx: &mut Context<NoteView>) -> Subscription {
    let deliveries = NotionDeliveries::global(cx);
    cx.observe(&deliveries, |this, _, cx| {
        this.refresh_notion(cx);
        cx.notify();
    })
}

impl NoteView {
    fn notion_session(&self) -> Option<String> {
        self.current
            .as_ref()
            .map(|session| session.summary.id.0.to_string())
    }

    /// Recomputes the cached indicator from the shared state and the note's live summary work.
    fn refresh_notion(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.current.as_ref() else {
            self.notion.indicator = None;
            return;
        };
        let pending = self.notion.summary_pending
            || self.jobs.contains_key(&session.summary.id)
            || self.mode != SessionMode::Inactive;
        let id = session.summary.id.0.to_string();
        self.notion.indicator = NotionDeliveries::global(cx)
            .read(cx)
            .indicator(&id, pending);
        if !matches!(self.notion.indicator, Some(Indicator::Failed { .. })) {
            self.notion.popover = false;
        }
    }

    /// Loads the Notion setup and the note's stored status when the note shows.
    pub(super) fn load_notion(&mut self, cx: &mut Context<Self>) {
        self.notion = NotionUi::default();
        let Some(session) = self.current.as_ref().map(|s| s.summary.id.clone()) else {
            return;
        };
        let Ok(reply) = notion_delivery::load(&self.runtime, session.clone()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Ok(snapshot) = reply.receive().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.notion_session().as_deref() != Some(session.0.as_ref()) {
                    return;
                }
                this.notion.summary_pending = snapshot.summary_pending;
                NotionDeliveries::global(cx).update(cx, |deliveries, cx| {
                    deliveries.loaded(&session.0, &snapshot);
                    cx.notify();
                });
                this.refresh_notion(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Sends the open note to Notion now, past the automations' once-per-note guard.
    pub(super) fn send_to_notion(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.current.as_ref().map(|s| s.summary.id.clone()) else {
            return;
        };
        self.notion.popover = false;
        let runtime = self.runtime.clone();
        let reply = notion_delivery::send_now(&runtime, session.clone());
        cx.spawn(async move |_, cx| {
            let message = match reply {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            }
            .unwrap_or_else(|error| error.to_string());
            let title = automation_runner::notice_title(&runtime, session).await;
            let _ = cx.update(|cx| automation_runner::show_notices(&[message], &title, cx));
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_in_notion(&mut self, cx: &mut Context<Self>) {
        let url = self.notion_session().and_then(|id| {
            NotionDeliveries::global(cx)
                .read(cx)
                .record(&id)
                .and_then(|record| record.url.clone())
        });
        if let Some(url) = url {
            cx.open_url(&url);
        }
    }

    /// The "⋯" menu's Notion rows, after Export: Send (or Resend) and, once sent, Open.
    pub(super) fn notion_menu_items(&self) -> Vec<MenuItem> {
        let Some(indicator) = &self.notion.indicator else {
            return Vec::new();
        };
        let sending = *indicator == Indicator::Sending;
        let url = match indicator {
            Indicator::Sent { url, .. } => url.is_some(),
            _ => false,
        };
        let mut send = if url {
            let mut item = MenuItem::new(
                MenuAction::SendToNotion,
                "editor/NotionLogo.svg",
                "Resend to Notion",
            );
            item.subtitle = Some("Creates a new page");
            item
        } else {
            MenuItem::new(
                MenuAction::SendToNotion,
                "editor/NotionLogo.svg",
                "Send to Notion",
            )
        };
        send = send.disabled(sending);
        let mut items = vec![send];
        if url {
            items.push(MenuItem::new(
                MenuAction::OpenInNotion,
                "chat/ExternalLinkIcon.svg",
                "Open in Notion",
            ));
        }
        items
    }

    /// The header's indicator, or `None` when Notion is not set up.
    pub(super) fn notion_indicator(
        &mut self,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.refresh_notion(cx);
        let indicator = self.notion.indicator.clone()?;
        let muted = colors.muted_foreground;
        let green = neutral(colors, 0x16a34a, 0x4ade80);
        let red = neutral(colors, 0xdc2626, 0xf87171);
        let (label, tip): (SharedString, SharedString) = match &indicator {
            Indicator::NotSent => ("Send to Notion".into(), "Send to Notion".into()),
            Indicator::Waiting => (
                "Notion: waiting for the summary".into(),
                "Waiting for the summary".into(),
            ),
            Indicator::Sending => ("Sending to Notion".into(), "Sending to Notion…".into()),
            Indicator::Sent { at, .. } => {
                let time = self.notion_time(at);
                (
                    format!("Sent to Notion at {time}. Open in Notion").into(),
                    format!("Notion · {time} · Open page").into(),
                )
            }
            Indicator::Failed { .. } => (
                "Notion delivery failed. Show details".into(),
                "Couldn't send to Notion".into(),
            ),
        };
        let badge = |color: gpui::Hsla, child: AnyElement| {
            div()
                .absolute()
                .right(px(-3.))
                .bottom(px(-3.))
                .size(px(10.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(color)
                .border_1()
                .border_color(colors.background)
                .child(child)
        };
        let white = gpui::white();
        let glyph = match &indicator {
            Indicator::Sending => spinner("note-notion-sending", 14., muted).into_any_element(),
            _ => div()
                .relative()
                .size(px(14.))
                .child(icon(
                    "editor/NotionLogo.svg",
                    14.,
                    if matches!(indicator, Indicator::Sent { .. }) {
                        colors.foreground
                    } else {
                        muted
                    },
                ))
                .map(|view| match &indicator {
                    Indicator::Waiting => view.child(badge(
                        muted,
                        icon("editor/Clock01Icon.svg", 8., white).into_any_element(),
                    )),
                    Indicator::Sent { .. } => view.child(badge(
                        green,
                        icon("editor/CheckIcon.svg", 8., white).into_any_element(),
                    )),
                    Indicator::Failed { .. } => view.child(badge(
                        red,
                        div()
                            .text_size(px(7.))
                            .line_height(px(8.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(white)
                            .child("!")
                            .into_any_element(),
                    )),
                    _ => view,
                })
                .into_any_element(),
        };
        let clickable = !matches!(indicator, Indicator::Waiting | Indicator::Sending);
        let time = match &indicator {
            Indicator::Sent { at, .. } => Some(self.notion_time(at)),
            _ => None,
        };
        let failed = match &indicator {
            Indicator::Failed { error } => Some(error.clone()),
            _ => None,
        };
        let button = div()
            .id("note-notion")
            .a11y_button(label)
            .h(px(28.))
            .min_w(px(28.))
            .px(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            // Unlocked fork: a pill, like the header's other buttons.
            .rounded_full()
            .tooltip(move |_, cx| cx.new(|_| NotionTip(tip.clone())).into())
            .when(clickable, |view| {
                view.cursor_pointer()
                    .hover(|view| view.bg(colors.accent))
                    .on_click(cx.listener(
                        move |this, _, _, cx| match this.notion.indicator.clone() {
                            Some(Indicator::NotSent) => this.send_to_notion(cx),
                            Some(Indicator::Sent { .. }) => this.open_in_notion(cx),
                            Some(Indicator::Failed { .. }) => {
                                this.notion.popover = !this.notion.popover;
                                cx.notify();
                            }
                            _ => {}
                        },
                    ))
            })
            .child(glyph)
            .when_some(time, |view, time| {
                view.child(
                    div()
                        .text_xs()
                        .line_height(px(16.))
                        .text_color(muted)
                        .child(time),
                )
            });
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .child(button)
                .when_some(failed.filter(|_| self.notion.popover), |view, error| {
                    view.child(self.notion_popover(error, colors, cx))
                })
                .into_any_element(),
        )
    }

    /// The Failed state's popover: what went wrong, and Retry.
    fn notion_popover(&self, error: String, colors: Theme, cx: &mut Context<Self>) -> AnyElement {
        let red = neutral(colors, 0xdc2626, 0xf87171);
        div()
            .absolute()
            .top(px(32.))
            .right_0()
            .child(gpui::deferred(
                crate::ui::popover::surface(
                    div()
                        .id("note-notion-error")
                        .a11y_group(gpui::Role::Dialog, "Notion delivery failed")
                        .occlude()
                        .w(px(260.))
                        .p(px(12.)),
                    &colors,
                    is_dark(colors),
                )
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_color(colors.popover_foreground)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.notion.popover = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_sm()
                        .font_weight(crate::ui::theme::MEDIUM)
                        .child(icon("editor/AlertCircleIcon.svg", 14., red))
                        .child("Couldn't send to Notion"),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(px(16.))
                        .text_color(colors.muted_foreground)
                        .child(error),
                )
                .child(
                    div().flex().justify_end().child(
                        div()
                            .id("note-notion-retry")
                            .a11y_button("Retry")
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(RADIUS_MD)
                            .border_1()
                            .border_color(colors.border)
                            .text_sm()
                            .cursor_pointer()
                            .hover(|view| view.bg(colors.accent))
                            .on_click(cx.listener(|this, _, _, cx| this.send_to_notion(cx)))
                            .child("Retry"),
                    ),
                ),
            ))
            .into_any_element()
    }

    /// The send time: the time today, else the date.
    fn notion_time(&self, at: &str) -> String {
        let Ok(at) = DateTime::parse_from_rfc3339(at).map(|at| at.with_timezone(&Utc)) else {
            return String::new();
        };
        if self.clock.day(at) == self.clock.day(Utc::now()) {
            self.clock.format(at, false)
        } else {
            match self.clock.timezone {
                Some(zone) => at.with_timezone(&zone).format("%b %-d").to_string(),
                None => at
                    .with_timezone(&chrono::Local)
                    .format("%b %-d")
                    .to_string(),
            }
        }
    }
}

/// A short hover label for the indicator.
struct NotionTip(SharedString);

impl Render for NotionTip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        div()
            .px_2()
            .py_1()
            .rounded(RADIUS_SM)
            .text_xs()
            .line_height(px(16.))
            .border_1()
            .border_color(colors.border.opacity(0.7))
            .bg(colors.popover)
            .text_color(colors.popover_foreground)
            .shadow(crate::ui::popover::shadow(is_dark(colors)))
            .child(self.0.clone())
    }
}

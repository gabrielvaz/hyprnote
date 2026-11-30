//! Unlocked fork: the "Rename notes with AI" action on the Meetings page
//! (`workspace::rename_notes` runs the job).

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*};

use super::{
    controls::{self, setting_row},
    preferences_view::{PreferencesView, SelectOption},
};
use crate::ui::{a11y::Accessible, theme::theme};
use crate::workspace::rename_notes::{self, Scope};

impl PreferencesView {
    pub(super) fn rename_notes_row(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = theme(window);
        let job = rename_notes::model(cx);
        let (scope, only_untitled, running, line, last_error) = {
            let state = job.read(cx);
            (
                state.scope,
                state.only_untitled,
                state.status.running(),
                state.status.line(),
                state
                    .last_error
                    .clone()
                    .filter(|_| matches!(state.status, rename_notes::Status::Done { .. })),
            )
        };
        let options = Scope::OPTIONS
            .iter()
            .map(|(_, value, label)| SelectOption::new(*value, *label))
            .collect();
        let scope_job = job.clone();
        let select = self.dropdown_select(
            "rename_notes_scope",
            options,
            scope.value(),
            "",
            !running,
            false,
            controls::CONTROL_WIDTH,
            move |_, value, cx| {
                scope_job.update(cx, |job, cx| job.set_scope(&value, cx));
            },
            window,
            cx,
        );
        let toggle_job = job.clone();
        let toggle = controls::switch(
            "switch-rename_notes_only_untitled",
            only_untitled,
            !running,
            &colors,
            move |_, _, cx| {
                toggle_job.update(cx, |job, cx| job.set_only_untitled(!only_untitled, cx));
            },
        )
        .aria_label("Only untitled notes");
        let action_job = job.clone();
        let runtime = self.runtime.clone();
        let button = controls::outline_button(
            "rename-notes-action",
            if running { "Cancel" } else { "Rename" },
            true,
            &colors,
            Some(Box::new(move |_, _, cx| {
                action_job.update(cx, |job, cx| {
                    if job.status.running() {
                        job.cancel(cx);
                    } else {
                        job.start(runtime.clone(), cx);
                    }
                });
            })),
        );
        let status = line.map(SharedString::from);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(setting_row(
                "Rename notes with AI",
                Some(
                    "Give existing notes a title written from their summary, memo or transcript."
                        .into(),
                ),
                true,
                select,
                &colors,
            ))
            .child(
                controls::nested(&colors)
                    .child(setting_row(
                        "Only untitled notes",
                        Some(
                            "Notes named “Untitled note” or after the meeting app and time.".into(),
                        ),
                        false,
                        toggle,
                        &colors,
                    ))
                    .when(!only_untitled, |view| {
                        view.child(
                            div()
                                .id("rename-notes-warning")
                                .a11y_text(
                                    "Titles you typed will be replaced. Calendar titles are kept.",
                                )
                                .text_xs()
                                .text_color(colors.destructive)
                                .child(
                                    "Titles you typed will be replaced. Calendar titles are kept.",
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .when_some(status, |view, status| {
                                        view.child(
                                            div()
                                                .id("rename-notes-status")
                                                .a11y_text(status.clone())
                                                .text_sm()
                                                .child(status),
                                        )
                                    })
                                    .when_some(last_error, |view, error| {
                                        view.child(controls::description(
                                            format!("Last error: {error}"),
                                            &colors,
                                        ))
                                    }),
                            )
                            .child(button),
                    ),
            )
            .into_any_element()
    }
}

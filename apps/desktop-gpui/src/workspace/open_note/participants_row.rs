//! Unlocked fork: the participants row under the note title (Memos and Transcript tabs). One
//! pill per meeting participant, with an "x" on hover to remove them, and an "Add participant"
//! pill that opens the transcript's speaker picker look (search, contacts, `Add "…"`) as a
//! toggle list: choosing a person adds or removes them and the picker stays open.
//!
//! It reads the same participants query as the Meeting info panel and writes with that
//! panel's `add_participant` / `remove_participant`, so both stay in step.

use std::sync::Arc;

use chrono::{DateTime, Utc};

use desktop_runtime::{CancellationToken, Result, RuntimeHandle, SessionId};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, Focusable, Render, SharedString, Subscription, Task,
    Window, div, prelude::*, px, svg,
};
use serde_json::json;

use super::super::mutations::failure;
use super::meeting_info::{
    Clock, PARTICIPANTS_SQL, Participant, add_participant, parse_participants, remove_participant,
};
use crate::editor::transcript::speakers::{
    self, CONTACTS_SQL, Person, create_row, empty_row, group_header, new_person_avatar, option_row,
    picker_panel, picker_surface,
};
use crate::ui::{
    a11y::Accessible,
    input::{InputEvent, TextInput},
    theme::{MEDIUM, Theme, tabular_numbers, theme},
};
use crate::workspace::facehash;

pub enum ParticipantsRowEvent {
    OpenContact(Arc<str>),
}

/// A picker row the user chose.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pick {
    Person { id: Arc<str>, name: Arc<str> },
    New(Arc<str>),
}

/// What choosing a picker row does to the meeting.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Toggle {
    /// Adds the contact, creating it first when `human` is `None`.
    Add {
        human: Option<Arc<str>>,
        name: Arc<str>,
    },
    /// Removes the participant mapping `mapping` of contact `human`.
    Remove { mapping: Arc<str>, human: Arc<str> },
}

/// A person already in the meeting is removed; anyone else is added.
pub(super) fn toggle(participants: &[Participant], pick: &Pick) -> Toggle {
    match pick {
        Pick::Person { id, name } => match participants.iter().find(|p| &p.human == id) {
            Some(participant) => Toggle::Remove {
                mapping: participant.id.clone(),
                human: participant.human.clone(),
            },
            None => Toggle::Add {
                human: Some(id.clone()),
                name: name.clone(),
            },
        },
        Pick::New(name) => Toggle::Add {
            human: None,
            name: name.clone(),
        },
    }
}

/// Writes `toggle` with the Meeting info panel's mutations.
pub(super) async fn apply(
    runtime: &RuntimeHandle,
    session: SessionId,
    toggle: Toggle,
) -> Result<()> {
    match toggle {
        Toggle::Add { human, name } => add_participant(runtime, session, human, name)?
            .receive()
            .await
            .map(|_| ()),
        Toggle::Remove { mapping, human } => {
            remove_participant(runtime, session, mapping, human)?
                .receive()
                .await
        }
    }
}

/// The participants the picker lists (and checks): those linked to a contact.
fn picker_participants(participants: &[Participant]) -> Vec<Person> {
    participants
        .iter()
        .filter(|p| !p.human.is_empty() && !p.name.is_empty())
        .map(|p| Person {
            id: p.human.to_string(),
            name: p.name.to_string(),
            email: p.email.to_string(),
        })
        .collect()
}

/// The search text, the listed participants, other people and the `Add "…"` name.
type Groups = (String, Vec<Person>, Vec<Person>, Option<String>);

struct Picker {
    search: Entity<TextInput>,
    contacts: Option<Vec<Person>>,
    _search: Subscription,
}

pub struct ParticipantsRow {
    runtime: RuntimeHandle,
    session: SessionId,
    participants: Vec<Participant>,
    picker: Option<Picker>,
    /// The picker was open when the Add pill was pressed, so the click closes it.
    picker_toggle: bool,
    /// Picks being written, so a double click does not add a person twice.
    busy: Vec<Pick>,
    message: Option<String>,
    /// When the recording started: the first transcript's start, else the note's creation.
    started_at: Option<DateTime<Utc>>,
    clock: Clock,
    _watch: Option<Task<()>>,
}

/// The first transcript's start (`started_ms`), else the note's `created_at`.
fn recording_start(row: &serde_json::Value) -> Option<DateTime<Utc>> {
    row["started_ms"]
        .as_i64()
        .filter(|ms| *ms > 0)
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .or_else(|| {
            DateTime::parse_from_rfc3339(row["created_at"].as_str()?)
                .ok()
                .map(|at| at.with_timezone(&Utc))
        })
}

impl EventEmitter<ParticipantsRowEvent> for ParticipantsRow {}

impl ParticipantsRow {
    pub fn new(
        runtime: RuntimeHandle,
        session: SessionId,
        clock: Clock,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            runtime,
            session,
            participants: Vec::new(),
            picker: None,
            picker_toggle: false,
            busy: Vec::new(),
            message: None,
            started_at: None,
            clock,
            _watch: None,
        };
        this.watch(cx);
        this
    }

    pub fn set_clock(&mut self, clock: Clock, cx: &mut Context<Self>) {
        if self.clock != clock {
            self.clock = clock;
            cx.notify();
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let reply = self.runtime.watch_query(
            format!(
                "SELECT {PARTICIPANTS_SQL} AS participants, s.created_at,
                   (SELECT MIN(t.started_at_ms) FROM transcripts t
                    WHERE t.session_id = s.id AND t.started_at_ms > 0
                      AND t.deleted_at IS NULL) AS started_ms
                 FROM sessions s WHERE s.id = ? AND s.deleted_at IS NULL"
            ),
            vec![json!(self.session)],
        );
        self._watch = Some(cx.spawn(async move |this, cx| {
            let Ok(mut watch) = async { reply?.receive().await }.await else {
                return;
            };
            loop {
                let rows = watch.snapshots.borrow_and_update().rows.clone();
                let terminal = watch
                    .terminal_error()
                    .or_else(|| watch.errors.try_recv().ok());
                if this
                    .update(cx, |this, cx| {
                        if terminal.is_none() {
                            this.participants = rows
                                .first()
                                .map(|row| parse_participants(&row["participants"]))
                                .unwrap_or_default();
                            this.started_at = rows.first().and_then(recording_start);
                        }
                        cx.notify();
                    })
                    .is_err()
                    || terminal.is_some()
                    || watch.snapshots.changed().await.is_err()
                {
                    break;
                }
            }
            let _ = watch.unsubscribe().await;
        }));
    }

    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| {
            TextInput::new("Search or type to add a person", cx)
                .inline()
                .label("Search people")
        });
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if let InputEvent::Submitted = event {
                this.pick_first(cx);
            }
            cx.notify();
        });
        search.focus_handle(cx).focus(window, cx);
        self.picker = Some(Picker {
            search,
            contacts: None,
            _search: subscription,
        });
        self.load_contacts(cx);
        cx.notify();
    }

    fn load_contacts(&mut self, cx: &mut Context<Self>) {
        let reply = self
            .runtime
            .read(CancellationToken::new(), |services| async move {
                services
                    .executor
                    .execute(CONTACTS_SQL.into(), vec![])
                    .await
                    .map_err(failure)
            });
        cx.spawn(async move |this, cx| {
            let result = async { reply?.receive().await }.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(rows) => {
                        if let Some(picker) = &mut this.picker {
                            picker.contacts = Some(speakers::people(rows));
                        }
                    }
                    Err(error) => this.message = Some(format!("People unavailable: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The picker's groups for the current search: participants (checked), other people and
    /// the `Add "…"` name.
    fn groups(&self, cx: &gpui::App) -> Option<Groups> {
        let picker = self.picker.as_ref()?;
        let query = picker.search.read(cx).buffer.text.clone();
        let participants = picker_participants(&self.participants);
        let contacts = picker.contacts.as_deref().unwrap_or_default();
        let (listed, others, create) = speakers::groups(&participants, contacts, &query);
        Some((query, listed, others, create))
    }

    /// Enter in the search chooses the first row shown.
    fn pick_first(&mut self, cx: &mut Context<Self>) {
        let Some((_, listed, others, create)) = self.groups(cx) else {
            return;
        };
        let pick = listed
            .iter()
            .chain(&others)
            .next()
            .map(|person| Pick::Person {
                id: person.id.as_str().into(),
                name: person.name.as_str().into(),
            })
            .or_else(|| create.map(|name| Pick::New(name.into())));
        if let Some(pick) = pick {
            self.pick(pick, cx);
        }
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.busy.contains(&pick) {
            return;
        }
        let change = toggle(&self.participants, &pick);
        if let Toggle::Remove { mapping, .. } = &change {
            self.participants.retain(|p| &p.id != mapping);
        }
        let created = matches!(pick, Pick::New(_));
        // A chosen search result clears the search for the next person.
        if let Some(picker) = &self.picker {
            picker
                .search
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        self.busy.push(pick.clone());
        let runtime = self.runtime.clone();
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let result = apply(&runtime, session, change).await;
            let _ = this.update(cx, |this, cx| {
                this.busy.retain(|busy| busy != &pick);
                match result {
                    Ok(()) if created && this.picker.is_some() => this.load_contacts(cx),
                    Ok(()) => {}
                    Err(error) => this.message = Some(format!("Participants not updated: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, participant: Participant, cx: &mut Context<Self>) {
        self.participants.retain(|p| p.id != participant.id);
        let runtime = self.runtime.clone();
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let change = Toggle::Remove {
                mapping: participant.id,
                human: participant.human,
            };
            if let Err(error) = apply(&runtime, session, change).await {
                let _ = this.update(cx, |this, cx| {
                    this.message = Some(format!("Could not remove participant: {error}"));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        cx.notify();
    }

    fn chip(&self, participant: &Participant, colors: Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = participant.name.clone();
        let open = participant.human.clone();
        let removed = participant.clone();
        div()
            .id(SharedString::from(format!(
                "participant-chip:{}",
                participant.id
            )))
            .a11y_button(SharedString::from(name.clone()))
            .h(px(26.))
            .pl(px(3.))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(colors.border)
            .bg(colors.foreground.opacity(0.05))
            .text_xs()
            .line_height(px(16.))
            .font_weight(MEDIUM)
            .text_color(colors.foreground)
            .cursor_pointer()
            .hover(move |style| style.bg(colors.accent))
            .on_click(cx.listener(move |_, _, _, cx| {
                if !open.is_empty() {
                    cx.emit(ParticipantsRowEvent::OpenContact(open.clone()));
                }
            }))
            .child(facehash(&name, 18.))
            .child(
                div()
                    .max_w(px(180.))
                    .truncate()
                    .child(SharedString::from(name.clone())),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "remove-participant-chip:{}",
                        participant.id
                    )))
                    .a11y_button(format!("Remove {name}"))
                    .size(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .hover(move |style| style.bg(colors.foreground.opacity(0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove(removed.clone(), cx);
                    }))
                    .child(
                        svg()
                            .path("editor/XIcon.svg")
                            .size(px(10.))
                            .text_color(colors.muted_foreground),
                    ),
            )
            .into_any_element()
    }

    fn picker_view(&self, colors: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let (query, listed, others, create) = self.groups(cx)?;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (title, people, checked) in
            [("PARTICIPANTS", &listed, true), ("PEOPLE", &others, false)]
        {
            if people.is_empty() {
                continue;
            }
            rows.push(group_header(title, colors).into_any_element());
            for person in people.iter() {
                let pick = Pick::Person {
                    id: person.id.as_str().into(),
                    name: person.name.as_str().into(),
                };
                rows.push(self.option(
                    format!("participant-option-{}", person.id).into(),
                    pick,
                    checked,
                    facehash(&person.name, 28.).into_any_element(),
                    person.name.clone(),
                    person.email.clone(),
                    colors,
                    cx,
                ));
            }
        }
        if let Some(name) = &create {
            if others.is_empty() {
                rows.push(group_header("PEOPLE", colors).into_any_element());
            }
            rows.push(self.option(
                "participant-option-new".into(),
                Pick::New(name.as_str().into()),
                false,
                new_person_avatar(colors),
                format!("Add \"{name}\""),
                String::new(),
                colors,
                cx,
            ));
        }
        if create.is_none() && listed.is_empty() && others.is_empty() && picker.contacts.is_some() {
            rows.push(empty_row(&query, colors));
        }
        if query.trim().is_empty() {
            rows.push(create_row(
                "participant-create",
                "Add a new person",
                picker.search.focus_handle(cx),
                colors,
            ));
        }
        Some(
            picker_surface("participants-picker", colors)
                .a11y_group(gpui::Role::Dialog, "Add participants")
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_picker(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_picker(cx);
                    }
                }))
                .child(picker_panel(
                    &picker.search,
                    "participant-options",
                    rows,
                    colors,
                ))
                .into_any_element(),
        )
    }

    /// One picker row: a checked participant is removed when chosen, anyone else added.
    #[allow(clippy::too_many_arguments)]
    fn option(
        &self,
        id: SharedString,
        pick: Pick,
        checked: bool,
        avatar: AnyElement,
        name: String,
        email: String,
        colors: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.busy.contains(&pick);
        let label = name.clone();
        option_row(id, false, avatar, name, email, colors)
            .role(gpui::Role::MenuItemCheckBox)
            .aria_label(SharedString::from(label))
            .aria_toggled(crate::ui::a11y::toggled(checked))
            .when(busy, |row| row.opacity(0.6))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(pick.clone(), cx)))
            .when(checked, |row| {
                row.child(
                    svg()
                        .path("editor/CheckIcon.svg")
                        .size_4()
                        .flex_shrink_0()
                        .text_color(colors.foreground),
                )
            })
            .into_any_element()
    }
}

impl Render for ParticipantsRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        let shown: Vec<Participant> = self
            .participants
            .iter()
            .filter(|p| !p.name.is_empty())
            .cloned()
            .collect();
        let empty = shown.is_empty();
        let open = self.picker.is_some();
        let picker = self.picker_view(colors, cx);
        let started = self.started_at.map(|at| self.clock.format(at, true));
        let add = div()
            .id("add-participant")
            .a11y_button("Add participant")
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .rounded_full()
            .border_1()
            .when_else(
                empty,
                |chip| chip.border_dashed().border_color(colors.border),
                |chip| chip.border_color(colors.border.opacity(0.)),
            )
            .text_xs()
            .line_height(px(16.))
            .font_weight(MEDIUM)
            .text_color(colors.muted_foreground)
            .cursor_pointer()
            .when(open, |chip| chip.bg(colors.accent))
            .hover(move |style| style.bg(colors.accent).text_color(colors.foreground))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.picker_toggle = this.picker.is_some();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if std::mem::take(&mut this.picker_toggle) || this.picker.is_some() {
                    this.close_picker(cx);
                } else {
                    this.open_picker(window, cx);
                }
            }))
            .child(
                svg()
                    .path("editor/PlusIcon.svg")
                    .size(px(12.))
                    .text_color(colors.muted_foreground),
            )
            .child("Add participant");
        div()
            .id("note-participants")
            .a11y_group(gpui::Role::Group, "Participants")
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .when_some(started, |row, started| {
                row.child(
                    div()
                        .id("recording-started")
                        .a11y_text(format!("Recorded {started}"))
                        .h(px(26.))
                        .mr(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_xs()
                        .line_height(px(16.))
                        .font_weight(MEDIUM)
                        .font_features(tabular_numbers())
                        .text_color(colors.muted_foreground)
                        .child(
                            svg()
                                .path("workspace/Calendar04Icon.svg")
                                .size(px(12.))
                                .text_color(colors.muted_foreground),
                        )
                        .child(started),
                )
            })
            .children(
                shown
                    .iter()
                    .map(|participant| self.chip(participant, colors, cx)),
            )
            .child(div().relative().child(add).children(picker.map(|picker| {
                div()
                    .absolute()
                    .top_full()
                    .left_0()
                    .pt_1()
                    .child(gpui::deferred(picker).with_priority(1))
            })))
            .when_some(self.message.clone(), |row, message| {
                row.child(
                    div()
                        .id("participants-message")
                        .a11y_status(message.clone(), true)
                        .text_xs()
                        .text_color(colors.destructive)
                        .child(message),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn participants(runtime: &RuntimeHandle) -> Vec<Participant> {
        let rows = runtime
            .read(CancellationToken::new(), |services| async move {
                services
                    .executor
                    .execute(
                        format!(
                            "SELECT {PARTICIPANTS_SQL} AS participants FROM sessions s WHERE s.id = 's'"
                        ),
                        vec![],
                    )
                    .await
                    .map_err(failure)
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
        parse_participants(&rows[0]["participants"])
    }

    #[test]
    fn picking_toggles_people_in_and_out_of_the_meeting() {
        futures::executor::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
                database: directory.path().join("library.sqlite"),
            })
            .unwrap();
            ready.receive().await.unwrap();
            runtime
                .submit(|services| async move {
                    for sql in [
                        "INSERT INTO sessions(id,title,owner_user_id) VALUES ('s','Sync','me')",
                        "INSERT INTO humans(id,name,email) VALUES ('maya','Maya Chen','maya@x.com')",
                    ] {
                        services
                            .executor
                            .execute(sql.into(), vec![])
                            .await
                            .map_err(failure)?;
                    }
                    Ok(())
                })
                .unwrap()
                .receive()
                .await
                .unwrap();
            let session = SessionId("s".into());
            let maya = Pick::Person {
                id: "maya".into(),
                name: "Maya Chen".into(),
            };

            // Not yet in the meeting: choosing Maya adds her.
            let change = toggle(&[], &maya);
            assert!(
                matches!(&change, Toggle::Add { human: Some(id), .. } if id.as_ref() == "maya")
            );
            apply(&runtime, session.clone(), change).await.unwrap();
            let listed = participants(&runtime).await;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].human.as_ref(), "maya");
            assert_eq!(listed[0].email.as_ref(), "maya@x.com");
            assert_eq!(
                picker_participants(&listed)[0].name,
                "Maya Chen",
                "the picker checks her"
            );

            // Choosing her again removes her.
            let change = toggle(&listed, &maya);
            assert!(matches!(change, Toggle::Remove { .. }));
            apply(&runtime, session.clone(), change).await.unwrap();
            assert!(participants(&runtime).await.is_empty());

            // A typed name becomes a contact and a participant.
            apply(
                &runtime,
                session.clone(),
                toggle(&[], &Pick::New("Lee".into())),
            )
            .await
            .unwrap();
            let listed = participants(&runtime).await;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].name.as_ref(), "Lee");
            assert!(!listed[0].human.is_empty());

            // Re-adding a removed person brings them back.
            apply(&runtime, session.clone(), toggle(&listed, &maya))
                .await
                .unwrap();
            assert_eq!(participants(&runtime).await.len(), 2);
            runtime.shutdown().await.unwrap();
        });
    }
}

//! Unlocked fork: Settings › Transcription as "Your models" plus an "Add model" picker, in
//! place of the card of every provider in the catalog. The Intelligence page keeps the
//! shared provider list in `providers.rs`.

use std::collections::BTreeSet;

use gpui::{AnyElement, ClickEvent, Div, SharedString, Window, div, prelude::*, px};
use serde_json::json;

use super::{
    Operation, ProviderView, Saved, catalog, failure, field, is_local_stt_provider, provider_logo,
};
use crate::{
    meeting::config::ProviderKind,
    product::{
        controls, provider_catalog,
        transcription_models::{self as added, AddedModel, Existing},
    },
    ui::{
        a11y::Accessible,
        theme::{RADIUS_LG, RADIUS_MD, RADIUS_SM, Theme},
    },
    workspace::resource_list::{dialog_button, glass_dialog, modal},
};

/// Asks the settings pane to show Local models, where on-device models are downloaded.
pub struct OpenLocalModels;

impl gpui::EventEmitter<OpenLocalModels> for ProviderView {}

/// The "Add model" dialog: first a provider from the catalog, then its model and credentials.
#[derive(Clone)]
pub(super) enum Picker {
    Choose,
    Configure {
        provider: &'static str,
        model: String,
        /// The entry of "Your models" being edited, which the saved one replaces.
        editing: Option<AddedModel>,
    },
}

fn stt_info(provider: &str) -> Option<&'static provider_catalog::ProviderInfo> {
    catalog(ProviderKind::Stt)
        .iter()
        .find(|info| info.id == provider)
}

/// Models typed as an identifier rather than picked from a list.
fn typed(provider: &str) -> bool {
    provider_catalog::stt_models(provider).is_empty()
}

fn badge(label: &'static str, colors: &Theme) -> Div {
    div()
        .px(px(6.))
        .h(px(18.))
        .flex()
        .items_center()
        .rounded(RADIUS_SM)
        .border_1()
        .border_color(colors.border)
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(colors.muted_foreground)
        .whitespace_nowrap()
        .child(label)
}

fn badges(provider: &str, model: &str, colors: &Theme) -> Div {
    div().flex().flex_wrap().gap_1().children(
        provider_catalog::stt_badges(provider, model)
            .into_iter()
            .map(|label| badge(label, colors)),
    )
}

fn model_label(model: &str) -> String {
    if model.is_empty() {
        "Default model".into()
    } else {
        provider_catalog::stt_model_label(model).to_owned()
    }
}

impl ProviderView {
    /// "Your models": the stored list, or the one derived from existing settings, with the
    /// model in use always present.
    pub(super) fn added_models(&self) -> Vec<AddedModel> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let none = BTreeSet::new();
        let installed = self
            .on_device
            .as_ref()
            .map_or(&none, |status| &status.installed_stt_models);
        let provider = snapshot.choice("current_stt_provider");
        let model = snapshot.choice("current_stt_model");
        added::effective(
            added::parse(snapshot.parsed.get(added::ADDED_KEY)),
            &Existing {
                configured: snapshot
                    .values
                    .keys()
                    .filter_map(|key| key.strip_prefix("ai_provider:stt:"))
                    .collect(),
                installed,
                current_provider: &provider,
                current_model: &model,
            },
        )
    }

    fn in_use(&self, entry: &AddedModel) -> bool {
        let Some(snapshot) = &self.snapshot else {
            return false;
        };
        snapshot.choice("current_stt_provider") == entry.provider
            && snapshot.choice("current_stt_model") == entry.model
    }

    /// Why `entry` cannot be used right now, if it cannot.
    fn entry_unavailable(&self, entry: &AddedModel, cx: &gpui::App) -> Option<String> {
        let Some(info) = stt_info(&entry.provider) else {
            return Some("This provider is not in this build.".into());
        };
        if let Some(reason) = self.provider_unavailable_reason(ProviderKind::Stt, info) {
            return Some(reason);
        }
        if is_local_stt_provider(ProviderKind::Stt, info.id)
            && !self.is_local_model_installed(&entry.model)
        {
            return Some("Not downloaded. Download it in Manage local models.".into());
        }
        if entry.model == "cloud" && !super::super::account::is_paid(cx) {
            return Some("Needs an Anarlog Pro plan.".into());
        }
        None
    }

    fn open_picker(&mut self, cx: &mut gpui::Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.picker = Some(Picker::Choose);
        self.status.clear();
        self.search
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.refresh_on_device(cx);
        cx.notify();
    }

    fn close_picker(&mut self, cx: &mut gpui::Context<Self>) {
        self.picker = None;
        self.expanded = None;
        self.restore_card(cx);
        cx.notify();
    }

    /// Step 2 for `provider`, starting from `model` or the provider's usual first model.
    fn configure(
        &mut self,
        provider: &'static str,
        model: Option<String>,
        editing: Option<AddedModel>,
        cx: &mut gpui::Context<Self>,
    ) {
        let model = model.unwrap_or_else(|| {
            let next = self.next_model(provider, cx);
            if next.is_empty() {
                provider_catalog::stt_models(provider)
                    .first()
                    .copied()
                    .unwrap_or_default()
                    .to_owned()
            } else {
                next
            }
        });
        self.expanded = Some(provider);
        self.restore_card(cx);
        self.model_id
            .update(cx, |input, cx| input.set_text(model.clone(), cx));
        self.status.clear();
        self.picker = Some(Picker::Configure {
            provider,
            model,
            editing,
        });
        self.refresh_on_device(cx);
        cx.notify();
    }

    fn edit(&mut self, entry: AddedModel, cx: &mut gpui::Context<Self>) {
        let Some(info) = stt_info(&entry.provider) else {
            return;
        };
        if self.busy(cx) {
            return;
        }
        self.configure(info.id, Some(entry.model.clone()), Some(entry), cx);
    }

    /// "Use": makes `entry` the meetings' transcription model.
    fn use_model(&mut self, entry: &AddedModel, cx: &mut gpui::Context<Self>) {
        let Some(info) = stt_info(&entry.provider) else {
            return;
        };
        if self.in_use(entry) || self.busy(cx) {
            return;
        }
        if let Some(reason) = self.entry_unavailable(entry, cx) {
            self.status = reason;
            cx.notify();
            return;
        }
        self.draft = Some(info.id);
        self.dirty_choice = false;
        self.model
            .update(cx, |input, cx| input.set_text(entry.model.clone(), cx));
        self.save_choice(cx);
        cx.notify();
    }

    /// "Remove": drops `entry` from the list. Its provider row and API key stay saved.
    fn remove_model(&mut self, entry: &AddedModel, cx: &mut gpui::Context<Self>) {
        if self.in_use(entry) {
            return;
        }
        let Some(snapshot) = self.snapshot.clone().filter(|_| !self.busy(cx)) else {
            return;
        };
        let list = added::without(self.added_models(), entry);
        let statement = snapshot.upsert(added::ADDED_KEY.into(), json!(list));
        let reply = self.services.runtime.submit(move |services| async move {
            services
                .executor
                .execute_transaction(vec![statement])
                .await
                .map_err(failure)?;
            Ok(())
        });
        self.finish(
            reply,
            Saved::List,
            "Removed from your models. Its API key stays saved.",
            cx,
        );
    }

    /// Step 2's "Add model" / "Save": checks the form like the provider cards did, writes the
    /// API key to the keyring, then saves the provider row and the list in one transaction.
    /// The first model added (or an edit of the one in use) also becomes the model in use.
    pub(super) fn save_added(&mut self, cx: &mut gpui::Context<Self>) {
        let Some(Picker::Configure {
            provider,
            model,
            editing,
        }) = self.picker.clone()
        else {
            return;
        };
        let (Some(snapshot), Some(info)) = (self.snapshot.clone(), stt_info(provider)) else {
            return;
        };
        if self.busy(cx) {
            return;
        }
        let model = if typed(provider) {
            self.model_id.read(cx).buffer.text.trim().to_owned()
        } else {
            model
        };
        let shows_base = !info.built_in && (info.needs_base_url || !info.base_url.is_empty());
        let base = if shows_base {
            self.base.read(cx).buffer.text.trim().to_owned()
        } else {
            self.stored_base(provider)
        };
        let secret = self.secret.read(cx).buffer.text.clone();
        let entry = AddedModel::new(provider, model.clone());
        let problem = if let Some(reason) = self.entry_unavailable(&entry, cx) {
            Some(reason)
        } else if typed(provider) && model.is_empty() {
            Some("Enter a model ID.".into())
        } else if model.len() > 512 {
            Some("The model ID is too long.".into())
        } else if info.needs_base_url && base.is_empty() {
            Some("Enter the base URL.".into())
        } else if !secret.is_ascii() {
            Some("Enter an ASCII API key.".into())
        } else if !info.built_in
            && info.needs_api_key
            && secret.is_empty()
            && !self.configured(provider)
        {
            Some("Enter an API key.".into())
        } else {
            None
        };
        if let Some(problem) = problem {
            self.status = problem;
            cx.notify();
            return;
        }
        let current = (
            snapshot.choice("current_stt_provider"),
            snapshot.choice("current_stt_model"),
        );
        let use_now = current.0.is_empty()
            || editing
                .as_ref()
                .is_some_and(|old| old.provider == current.0 && old.model == current.1);
        let list = added::with_added(self.added_models(), entry, editing.as_ref());
        let built_in = info.built_in;
        let writer = self.services.secret_write.clone();
        let runtime = self.services.runtime.clone();
        let reply = self.services.runtime.service(move |_| async move {
            let kind = ProviderKind::Stt;
            let mut statements = if use_now {
                snapshot.statements(kind, provider, &model, &base)?
            } else if !built_in {
                vec![snapshot.provider_statement(kind, provider, &base)?]
            } else {
                Vec::new()
            };
            statements.push(snapshot.upsert(added::ADDED_KEY.into(), json!(list)));
            if !secret.is_empty() {
                writer(kind, provider.to_owned(), secret).await?;
            }
            runtime
                .submit(move |services| async move {
                    services
                        .executor
                        .execute_transaction(statements)
                        .await
                        .map_err(failure)?;
                    Ok(())
                })?
                .receive()
                .await
        });
        self.finish(
            reply,
            Saved::Added(provider),
            if editing.is_some() {
                "Model saved. API keys are stored in the system keyring."
            } else {
                "Model added. API keys are stored in the system keyring."
            },
            cx,
        );
    }

    /// Settings › Transcription.
    pub(super) fn render_transcription(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let colors = super::theme(window);
        let entries = self.added_models();
        let busy = self.busy(cx);
        let heading = div()
            .text_base()
            .line_height(px(24.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child("Your models");
        let add = div()
            .id("add-transcription-model")
            .a11y_button("Add model")
            .a11y_disabled(busy || self.snapshot.is_none())
            .h(px(32.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded(RADIUS_MD)
            .bg(colors.primary)
            .text_color(colors.primary_foreground)
            .text_sm()
            .font_weight(crate::ui::theme::MEDIUM)
            .child(controls::icon(
                "product/PlusIcon.svg",
                14.,
                colors.primary_foreground,
            ))
            .child("Add model")
            .when(!busy && self.snapshot.is_some(), |view| {
                view.cursor_pointer()
                    .hover(|style| style.bg(colors.primary.opacity(0.9)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_picker(cx)))
            })
            .when(busy || self.snapshot.is_none(), |view| view.opacity(0.5));
        let rows: Vec<AnyElement> = entries
            .iter()
            .map(|entry| self.model_row(entry, &colors, busy, cx))
            .collect();
        let empty = rows.is_empty() && self.snapshot.is_some();
        let picker = self
            .picker
            .clone()
            .map(|picker| self.picker_dialog(picker, &colors, window, cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(heading)
                            .child(controls::description(
                                "The model marked In use transcribes your meetings. Add more to switch between them.",
                                &colors,
                            )),
                    )
                    .child(add),
            )
            .when(!self.status.is_empty() && self.picker.is_none(), |view| {
                view.child(
                    div()
                        .id("transcription-status")
                        .a11y_status(self.status.clone(), false)
                        .text_xs()
                        .text_color(colors.muted_foreground)
                        .child(self.status.clone()),
                )
            })
            .child(
                div()
                    .id("your-models")
                    .a11y_group(gpui::Role::RadioGroup, "Your models")
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(rows),
            )
            .when(empty, |view| {
                view.child(
                    div()
                        .py_8()
                        .text_center()
                        .text_sm()
                        .text_color(colors.muted_foreground)
                        .child("No models yet. Add one to start transcribing meetings."),
                )
            })
            .children(picker)
            .into_any_element()
    }

    fn model_row(
        &self,
        entry: &AddedModel,
        colors: &Theme,
        busy: bool,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let info = stt_info(&entry.provider);
        let in_use = self.in_use(entry);
        let unavailable = self.entry_unavailable(entry, cx);
        let label = model_label(&entry.model);
        let provider_name: SharedString = info
            .map(|info| info.name.into())
            .unwrap_or_else(|| entry.provider.clone().into());
        let key = format!("{}:{}", entry.provider, entry.model);
        let can_use = !in_use && !busy && unavailable.is_none();
        let use_entry = entry.clone();
        let radio = div()
            .id(SharedString::from(format!("use-model-{key}")))
            .a11y_radio(
                format!("Use {label} ({provider_name}) for meetings"),
                in_use,
            )
            .a11y_disabled(!in_use && !can_use)
            .size(px(16.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(if in_use { colors.primary } else { colors.input })
            .when(in_use, |view| {
                view.child(div().size(px(8.)).rounded_full().bg(colors.primary))
            })
            .when(can_use, |view| {
                view.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.use_model(&use_entry, cx)))
            });
        let use_entry = entry.clone();
        let action: AnyElement = if in_use {
            div()
                .px_2()
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(RADIUS_SM)
                .bg(colors.primary)
                .text_color(colors.primary_foreground)
                .text_xs()
                .font_weight(crate::ui::theme::MEDIUM)
                .child("In use")
                .into_any_element()
        } else {
            small_button(
                SharedString::from(format!("use-{key}")),
                "Use",
                format!("Use {label} ({provider_name}) for meetings"),
                can_use,
                colors,
                cx.listener(move |this, _, _, cx| this.use_model(&use_entry, cx)),
            )
            .into_any_element()
        };
        let edit_entry = entry.clone();
        let remove_entry = entry.clone();
        div()
            .id(SharedString::from(format!("model-row-{key}")))
            .px_4()
            .py_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded(RADIUS_LG)
            .border_1()
            .border_color(if in_use {
                colors.primary
            } else {
                colors.border
            })
            .bg(colors.muted)
            .child(radio)
            .child(
                div()
                    .size(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(info, |view, info| {
                        view.child(provider_logo(info, 16., colors))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(crate::ui::theme::MEDIUM)
                                    .truncate()
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(colors.muted_foreground)
                                    .truncate()
                                    .child(provider_name.clone()),
                            ),
                    )
                    .child(badges(&entry.provider, &entry.model, colors))
                    .when_some(unavailable, |view, reason| {
                        view.child(
                            div()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child(reason),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(action)
                    .child(small_button(
                        SharedString::from(format!("edit-{key}")),
                        "Edit",
                        format!("Edit {label} ({provider_name})"),
                        !busy && info.is_some(),
                        colors,
                        cx.listener(move |this, _, _, cx| this.edit(edit_entry.clone(), cx)),
                    ))
                    .child(small_button(
                        SharedString::from(format!("remove-{key}")),
                        "Remove",
                        if in_use {
                            format!("Remove {label} ({provider_name}); use another model first")
                        } else {
                            format!("Remove {label} ({provider_name})")
                        },
                        !busy && !in_use,
                        colors,
                        cx.listener(move |this, _, _, cx| this.remove_model(&remove_entry, cx)),
                    )),
            )
            .into_any_element()
    }

    fn picker_dialog(
        &self,
        picker: Picker,
        colors: &Theme,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let (title, body, footer): (&str, AnyElement, AnyElement) = match &picker {
            Picker::Choose => (
                "Add model",
                self.choose_step(colors, cx),
                div()
                    .flex()
                    .justify_end()
                    .child(
                        dialog_button("dialog-cancel", "Cancel", false, *colors)
                            .on_click(cx.listener(|this, _, _, cx| this.close_picker(cx))),
                    )
                    .into_any_element(),
            ),
            Picker::Configure {
                provider,
                model,
                editing,
            } => {
                let busy = self.operation == Some(Operation::Saving);
                (
                    if editing.is_some() {
                        "Edit model"
                    } else {
                        "Add model"
                    },
                    self.configure_step(provider, model, colors, cx),
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(div().when(editing.is_none(), |view| {
                            view.child(
                                dialog_button("dialog-cancel", "Back", false, *colors).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.expanded = None;
                                        this.restore_card(cx);
                                        this.status.clear();
                                        this.picker = Some(Picker::Choose);
                                        cx.notify();
                                    }),
                                ),
                            )
                        }))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    dialog_button("dialog-cancel", "Cancel", false, *colors)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.close_picker(cx)),
                                        ),
                                )
                                .child(
                                    dialog_button(
                                        "add-model-save",
                                        if editing.is_some() {
                                            "Save"
                                        } else {
                                            "Add model"
                                        },
                                        false,
                                        *colors,
                                    )
                                    .a11y_disabled(busy)
                                    .when(busy, |view| view.opacity(0.5))
                                    .when(!busy, |view| {
                                        view.on_click(
                                            cx.listener(|this, _, _, cx| this.save_added(cx)),
                                        )
                                    }),
                                ),
                        )
                        .into_any_element(),
                )
            }
        };
        modal(
            window,
            glass_dialog(*colors)
                .a11y_dialog(title)
                .w(px(600.))
                .max_w(window.viewport_size().width - px(32.))
                .bg(colors.card)
                .child(
                    div()
                        .text_base()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(body)
                .when(!self.status.is_empty(), |view| {
                    view.child(
                        div()
                            .id("add-model-status")
                            .a11y_status(self.status.clone(), true)
                            .text_xs()
                            .text_color(colors.muted_foreground)
                            .child(self.status.clone()),
                    )
                })
                .child(footer)
                .into_any_element(),
        )
    }

    /// Step 1: every catalog provider, searchable, with its usual model's badges.
    fn choose_step(&self, colors: &Theme, cx: &mut gpui::Context<Self>) -> AnyElement {
        let query = self.search.read(cx).buffer.text.trim().to_lowercase();
        let providers: Vec<_> = catalog(ProviderKind::Stt)
            .iter()
            .filter(|info| {
                query.is_empty()
                    || info.name.to_lowercase().contains(&query)
                    || info.id.contains(&query)
                    || provider_catalog::stt_models(info.id).iter().any(|model| {
                        model.to_lowercase().contains(&query)
                            || provider_catalog::stt_model_label(model)
                                .to_lowercase()
                                .contains(&query)
                    })
                    || provider_catalog::stt_badges(info.id, "")
                        .iter()
                        .any(|badge| badge.to_lowercase().contains(&query))
            })
            .collect();
        let empty = providers.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(RADIUS_MD)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.background)
                    .text_sm()
                    .child(controls::icon(
                        "Search01Icon.svg",
                        16.,
                        colors.muted_foreground,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(20.))
                            .line_height(px(20.))
                            .child(self.search.clone()),
                    ),
            )
            .child(
                div()
                    .id("add-model-providers")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(providers.into_iter().map(|info| {
                        let reason = self.provider_unavailable_reason(ProviderKind::Stt, info);
                        let enabled = reason.is_none();
                        let id = info.id;
                        let usual = provider_catalog::default_stt_model(id)
                            .or_else(|| provider_catalog::stt_models(id).first().copied())
                            .unwrap_or_default();
                        let count = provider_catalog::stt_models(id).len();
                        let detail = match (&reason, count) {
                            (Some(reason), _) => reason.clone(),
                            (None, 0) => provider_catalog::stt_description(id)
                                .map(str::to_owned)
                                .unwrap_or_else(|| "Enter a model ID".into()),
                            (None, 1) => model_label(usual),
                            (None, count) => format!("{count} models"),
                        };
                        div()
                            .id(SharedString::from(format!("add-model-provider-{id}")))
                            .a11y_button(format!("{}, {detail}", info.name))
                            .a11y_disabled(!enabled)
                            .px_3()
                            .py_2()
                            .flex()
                            .items_start()
                            .gap_3()
                            .rounded(RADIUS_MD)
                            .child(
                                div()
                                    .mt(px(2.))
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(provider_logo(info, 16., colors)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(crate::ui::theme::MEDIUM)
                                                    .child(info.name),
                                            )
                                            .when_some(info.badge, |view, label| {
                                                view.child(badge(label, colors))
                                            })
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(colors.muted_foreground)
                                                    .truncate()
                                                    .child(detail),
                                            ),
                                    )
                                    .child(badges(id, usual, colors)),
                            )
                            .when(!enabled, |view| view.opacity(0.5))
                            .when(enabled, |view| {
                                view.cursor_pointer()
                                    .hover(|style| style.bg(colors.accent))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.configure(id, None, None, cx)
                                    }))
                            })
                    }))
                    .when(empty, |view| {
                        view.child(
                            div()
                                .py_8()
                                .text_center()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child("No providers found."),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Step 2: the model, then the provider's base URL and API key, as its card had them.
    fn configure_step(
        &self,
        provider: &'static str,
        selected: &str,
        colors: &Theme,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let Some(info) = stt_info(provider) else {
            return div().into_any_element();
        };
        let local = is_local_stt_provider(ProviderKind::Stt, provider);
        let models = self.models(provider, cx);
        let model_section: AnyElement = if typed(provider) {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(field("Model ID", self.model_id.clone()))
                .child(badges(provider, "", colors))
                .into_any_element()
        } else {
            div()
                .id("add-model-models")
                .a11y_group(gpui::Role::RadioGroup, "Model")
                .max_h(px(260.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .children(models.into_iter().map(|(id, label, note)| {
                    let checked = id == selected;
                    div()
                        .id(SharedString::from(format!("add-model-model-{id}")))
                        .a11y_radio(
                            match &note {
                                Some(note) => format!("{label}, {note}"),
                                None => label.to_owned(),
                            },
                            checked,
                        )
                        .px_3()
                        .py_2()
                        .flex()
                        .items_start()
                        .gap_3()
                        .rounded(RADIUS_MD)
                        .border_1()
                        .border_color(if checked {
                            colors.primary
                        } else {
                            colors.border
                        })
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.accent))
                        .child(
                            div()
                                .mt(px(2.))
                                .size(px(14.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .border_1()
                                .border_color(if checked {
                                    colors.primary
                                } else {
                                    colors.input
                                })
                                .when(checked, |view| {
                                    view.child(div().size(px(6.)).rounded_full().bg(colors.primary))
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().text_sm().child(label))
                                        .when_some(note, |view, note| {
                                            view.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(colors.muted_foreground)
                                                    .child(note),
                                            )
                                        }),
                                )
                                .child(badges(provider, id, colors)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Picker::Configure { model, .. }) = &mut this.picker {
                                *model = id.to_owned();
                                this.status.clear();
                                cx.notify();
                            }
                        }))
                }))
                .into_any_element()
        };
        let shows_base = !info.built_in && (info.needs_base_url || !info.base_url.is_empty());
        let shows_key = !info.built_in && info.needs_api_key;
        let needs_download = local && !self.is_local_model_installed(selected);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(provider_logo(info, 16., colors))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(crate::ui::theme::MEDIUM)
                            .child(info.name),
                    ),
            )
            .child(model_section)
            .when(shows_base, |view| {
                view.child(field("Base URL", self.base.clone()))
            })
            .when(shows_key, |view| {
                view.child(field("API Key", self.secret.clone())).child(
                    controls::description(
                        if self.configured(provider) {
                            "A key may already be saved for this provider. Leave this empty to keep it."
                        } else {
                            "Stored in the system keyring."
                        },
                        colors,
                    ),
                )
            })
            .when(local, |view| {
                view.child(controls::description(
                    if needs_download {
                        "This model runs on this Mac. Download it in Local models, then add it here."
                    } else {
                        "Downloaded. It runs on this Mac."
                    },
                    colors,
                ))
                .when(needs_download, |view| {
                    view.child(
                        div().flex().child(controls::outline_button(
                            "add-model-open-local-models",
                            "Open Local models",
                            true,
                            colors,
                            Some(Box::new(cx.listener(|this, _, _, cx| {
                                this.close_picker(cx);
                                cx.emit(OpenLocalModels);
                            }))),
                        )),
                    )
                })
            })
            .into_any_element()
    }
}

fn small_button(
    id: SharedString,
    label: &'static str,
    name: String,
    enabled: bool,
    colors: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .a11y_button(name)
        .a11y_disabled(!enabled)
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .rounded(RADIUS_MD)
        .border_1()
        .border_color(colors.input)
        .bg(colors.background)
        .text_xs()
        .font_weight(crate::ui::theme::MEDIUM)
        .child(label)
        .when(!enabled, |view| view.opacity(0.5))
        .when(enabled, |view| {
            view.cursor_pointer()
                .hover(|style| style.bg(colors.accent))
                .on_click(on_click)
        })
}

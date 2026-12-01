//! Unlocked fork: the transcription models the user has added in Settings › Transcription,
//! stored as `app_settings` row [`ADDED_KEY`] (a JSON array of `{provider, model}`).
//!
//! Before the row exists, the list is derived from what is already set up, so nothing
//! configured before this page existed disappears: the provider and model in use, every
//! provider with a saved `ai_provider:stt:*` row, and downloaded on-device models. The first
//! change on the page writes that derived list with the change applied; from then on the row
//! is the list, plus the model in use, which is always shown.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::provider_catalog;

pub const ADDED_KEY: &str = "transcription_added_models";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedModel {
    pub provider: String,
    pub model: String,
}

impl AddedModel {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }
}

/// The stored list, or `None` while the row is missing or not a list (then it is derived).
/// Malformed entries are skipped.
pub fn parse(value: Option<&Value>) -> Option<Vec<AddedModel>> {
    let entries = value?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| serde_json::from_value::<AddedModel>(entry.clone()).ok())
            .filter(|entry| !entry.provider.is_empty() && entry.provider.len() <= 128)
            .collect(),
    )
}

/// What already exists in settings, for deriving the list before it is stored.
pub struct Existing<'a> {
    /// Providers with a saved `ai_provider:stt:*` row.
    pub configured: Vec<&'a str>,
    /// Downloaded on-device model IDs (`OnDeviceStatus::installed_stt_models`).
    pub installed: &'a BTreeSet<String>,
    pub current_provider: &'a str,
    pub current_model: &'a str,
}

/// The models "Your models" lists: the stored list, or the one derived from `existing`, always
/// with the model in use.
pub fn effective(stored: Option<Vec<AddedModel>>, existing: &Existing) -> Vec<AddedModel> {
    let current = (!existing.current_provider.is_empty())
        .then(|| AddedModel::new(existing.current_provider, existing.current_model));
    let mut list = match stored {
        Some(stored) => stored,
        None => {
            let mut seeded = Vec::new();
            for provider in &existing.configured {
                if Some(*provider) == current.as_ref().map(|current| current.provider.as_str()) {
                    continue;
                }
                let model = provider_catalog::default_stt_model(provider)
                    .or_else(|| provider_catalog::stt_models(provider).first().copied())
                    .unwrap_or_default();
                seeded.push(AddedModel::new(*provider, model));
            }
            for info in provider_catalog::STT
                .iter()
                .filter(|info| matches!(info.id, "soniqo" | "apple_speech"))
            {
                for model in provider_catalog::stt_models(info.id) {
                    if existing.installed.contains(*model) {
                        seeded.push(AddedModel::new(info.id, *model));
                    }
                }
            }
            seeded
        }
    };
    if let Some(current) = current
        && !list.contains(&current)
    {
        list.insert(0, current);
    }
    let mut seen = Vec::new();
    list.retain(|entry| {
        if seen.contains(entry) {
            false
        } else {
            seen.push(entry.clone());
            true
        }
    });
    list
}

/// `list` with `entry` added, or replacing `replacing` in place when editing.
pub fn with_added(
    mut list: Vec<AddedModel>,
    entry: AddedModel,
    replacing: Option<&AddedModel>,
) -> Vec<AddedModel> {
    match replacing.and_then(|old| list.iter().position(|item| item == old)) {
        Some(index) => list[index] = entry.clone(),
        None if !list.contains(&entry) => list.push(entry.clone()),
        None => {}
    }
    let mut seen = 0;
    list.retain(|item| {
        if *item == entry {
            seen += 1;
            seen == 1
        } else {
            true
        }
    });
    list
}

pub fn without(mut list: Vec<AddedModel>, entry: &AddedModel) -> Vec<AddedModel> {
    list.retain(|item| item != entry);
    list
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn existing<'a>(
        configured: Vec<&'a str>,
        installed: &'a BTreeSet<String>,
        current: (&'a str, &'a str),
    ) -> Existing<'a> {
        Existing {
            configured,
            installed,
            current_provider: current.0,
            current_model: current.1,
        }
    }

    #[test]
    fn before_the_list_is_stored_everything_already_set_up_is_added() {
        let installed = BTreeSet::from(["soniqo-parakeet-batch".to_owned()]);
        let list = effective(
            None,
            &existing(
                vec!["deepgram", "assemblyai"],
                &installed,
                ("deepgram", "flux-general-multi"),
            ),
        );
        assert_eq!(
            list,
            vec![
                AddedModel::new("deepgram", "flux-general-multi"),
                AddedModel::new("assemblyai", "universal-3-5-pro"),
                AddedModel::new("soniqo", "soniqo-parakeet-batch"),
            ]
        );
        // A fresh install with nothing set up starts empty.
        assert!(effective(None, &existing(vec![], &BTreeSet::new(), ("", ""))).is_empty());
    }

    #[test]
    fn a_stored_list_keeps_removals_but_always_shows_the_model_in_use() {
        let installed = BTreeSet::from(["soniqo-parakeet-batch".to_owned()]);
        let stored = parse(Some(
            &json!([{"provider": "openai", "model": "gpt-transcribe"}]),
        ));
        let list = effective(
            stored,
            &existing(
                vec!["deepgram", "openai"],
                &installed,
                ("deepgram", "nova-3-general"),
            ),
        );
        assert_eq!(
            list,
            vec![
                AddedModel::new("deepgram", "nova-3-general"),
                AddedModel::new("openai", "gpt-transcribe"),
            ]
        );
    }

    #[test]
    fn parsing_skips_malformed_entries_and_derives_without_a_list() {
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some(&json!({"provider": "deepgram"}))), None);
        assert_eq!(
            parse(Some(&json!([
                {"provider": "deepgram", "model": "nova-3-general"},
                {"provider": ""},
                "soniox",
                {"provider": "", "model": "x"}
            ]))),
            Some(vec![AddedModel::new("deepgram", "nova-3-general")])
        );
    }

    #[test]
    fn adding_editing_and_removing_keep_one_entry_each() {
        let deepgram = AddedModel::new("deepgram", "nova-3-general");
        let flux = AddedModel::new("deepgram", "flux-general-multi");
        let list = with_added(Vec::new(), deepgram.clone(), None);
        let list = with_added(list, deepgram.clone(), None);
        assert_eq!(list, vec![deepgram.clone()]);
        let list = with_added(list, flux.clone(), Some(&deepgram));
        assert_eq!(list, vec![flux.clone()]);
        let list = with_added(list, AddedModel::new("soniox", "stt-rt-v5"), None);
        let list = with_added(
            list,
            flux.clone(),
            Some(&AddedModel::new("soniox", "stt-rt-v5")),
        );
        assert_eq!(list, vec![flux.clone()]);
        assert!(without(list, &flux).is_empty());
        let json = serde_json::to_value(vec![flux]).unwrap();
        assert_eq!(
            json,
            json!([{"provider": "deepgram", "model": "flux-general-multi"}])
        );
    }
}

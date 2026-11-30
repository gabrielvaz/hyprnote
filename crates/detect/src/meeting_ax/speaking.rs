//! Unlocked fork: who a meeting app shows speaking, read from its accessibility labels.
//!
//! Meeting apps announce the active speaker on the participant's tile or roster row, e.g. new
//! Teams' "<Name>, Speaking" (also with other states between, "<Name>, Muted, Speaking"),
//! "<Name> is speaking", "Speaking: <Name>" or Zoom's "<Name>, Active speaker". No live call was
//! available to confirm every app's wording, so the patterns are deliberately narrow: a label must
//! say speaking as a whole comma-separated state, or as a short "<Name> is speaking" sentence, and
//! the name must look like a name. `meeting_ax_probe` prints what is matched, to verify in a call.

#[cfg(any(test, target_os = "macos"))]
use super::types::AxNode;
use super::types::MeetingPlatform;

/// Who one meeting app in a call shows speaking right now.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingActiveSpeakers {
    pub app_id: String,
    pub platform: MeetingPlatform,
    /// Other participants shown speaking.
    pub names: Vec<String>,
    /// The local user's own tile, when the app marks it ("(You)") and it is lit.
    pub self_names: Vec<String>,
}

/// The participant a label shows speaking. `is_self` marks the local user's own tile ("(You)").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakingLabel {
    pub name: String,
    pub is_self: bool,
}

/// A whole comma-separated state meaning "speaking now".
const SPEAKING_STATES: &[&str] = &[
    "speaking",
    "is speaking",
    "currently speaking",
    "now speaking",
    "active speaker",
    "talking",
    "is talking",
    // pt-BR and es, for apps following the system language.
    "falando",
    "está falando",
    "hablando",
    "está hablando",
    "orador activo",
    "orador ativo",
];
/// A label prefix naming the speaker after it ("Speaking: Ana").
const SPEAKING_PREFIXES: &[&str] = &[
    "speaking:",
    "now speaking:",
    "currently speaking:",
    "active speaker:",
    "talking:",
    "falando:",
    "hablando:",
];
/// A sentence suffix after the speaker's name ("Ana is speaking").
const SPEAKING_SUFFIXES: &[&str] = &[
    " is speaking",
    " is talking",
    " está falando",
    " está hablando",
    " (speaking)",
    " - speaking",
];
const SELF_MARKERS: &[&str] = &["you", "(you)", "me", "(me)", "você", "(você)", "tú", "(tú)"];
const NEGATIONS: &[&str] = &[
    "not speaking",
    "stopped speaking",
    "no one is speaking",
    "nobody is speaking",
    "não está falando",
    "ninguém",
];
/// Words a tile shows instead of a name; never a participant.
const NOT_NAMES: &[&str] = &[
    "someone",
    "somebody",
    "nobody",
    "no one",
    "participant",
    "participants",
    "speaker",
    "speakers",
    "unknown",
    "guest",
    "you",
    "me",
];
const MAX_NAME_WORDS: usize = 6;
const MAX_NAME_CHARS: usize = 80;

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Strips parenthesized roles and self markers from a tile name: "Ana (Guest) (You)" is Ana, self.
fn strip_name(raw: &str) -> (String, bool) {
    let mut name = normalize(raw);
    let mut is_self = false;
    loop {
        let trimmed = name.trim_end();
        let Some(open) = trimmed.rfind('(').filter(|_| trimmed.ends_with(')')) else {
            break;
        };
        let inner = trimmed[open + 1..trimmed.len() - 1].trim().to_lowercase();
        if SELF_MARKERS.contains(&inner.as_str()) {
            is_self = true;
        }
        name = trimmed[..open].trim_end().to_owned();
    }
    (name, is_self)
}

fn plausible_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name.split_whitespace().count() <= MAX_NAME_WORDS
        && name.chars().any(char::is_alphabetic)
        && !NOT_NAMES.contains(&lower.as_str())
        && !lower.contains("speak")
        && !lower.contains("falando")
        && !lower.contains("hablando")
        && !lower.contains("mute")
        && !lower.contains("camera")
        && !name.contains(['\n', ':', '?', '!'])
}

fn label(raw_name: &str, extra_self: bool) -> Option<SpeakingLabel> {
    let (name, is_self) = strip_name(raw_name);
    plausible_name(&name).then_some(SpeakingLabel {
        name,
        is_self: is_self || extra_self,
    })
}

/// The participant an accessibility label shows speaking, if it says so.
pub fn speaking_label(text: &str) -> Option<SpeakingLabel> {
    let text = normalize(text);
    let lower = text.to_lowercase();
    if text.is_empty() || text.len() > 400 || NEGATIONS.iter().any(|neg| lower.contains(neg)) {
        return None;
    }

    // "Ana Souza, Muted, Speaking": the first part is the name, a later part is the state.
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    if parts.len() >= 2 {
        let states = &parts[1..];
        if states
            .iter()
            .any(|state| SPEAKING_STATES.contains(&state.to_lowercase().as_str()))
        {
            let extra_self = states
                .iter()
                .any(|state| SELF_MARKERS.contains(&state.to_lowercase().as_str()));
            return label(parts[0], extra_self);
        }
        // Commas in a sentence are a message or a description, not a tile.
        return None;
    }

    // Byte offsets found in the lowercased text only hold when lowercasing kept every length.
    if lower.len() != text.len() {
        return None;
    }
    for prefix in SPEAKING_PREFIXES {
        if lower.starts_with(prefix) {
            return label(text.get(prefix.len()..)?.trim(), false);
        }
    }
    for suffix in SPEAKING_SUFFIXES {
        if lower.ends_with(suffix) {
            let name = text.get(..text.len() - suffix.len())?.trim();
            // A sentence like "the build is speaking" is not a tile: names start with a capital.
            if name.chars().next().is_some_and(char::is_uppercase) {
                return label(name, false);
            }
        }
    }
    None
}

/// Names shown speaking in one scoped meeting window, split into others and the local user.
#[cfg(any(test, target_os = "macos"))]
pub(super) fn speaking_names(nodes: &[AxNode]) -> (Vec<String>, Vec<String>) {
    let mut others: Vec<String> = Vec::new();
    let mut selves: Vec<String> = Vec::new();
    for node in nodes {
        // Typed text is never a tile.
        if matches!(
            node.role.as_deref(),
            Some("AXTextArea" | "AXTextField" | "AXSearchField" | "AXComboBox")
        ) {
            continue;
        }
        for text in [&node.title, &node.description, &node.value]
            .into_iter()
            .flatten()
        {
            let Some(found) = speaking_label(text) else {
                continue;
            };
            let list = if found.is_self {
                &mut selves
            } else {
                &mut others
            };
            if !list
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&found.name))
            {
                list.push(found.name);
            }
        }
    }
    others.retain(|name| !selves.iter().any(|own| own.eq_ignore_ascii_case(name)));
    (others, selves)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Option<SpeakingLabel> {
        Some(SpeakingLabel {
            name: name.into(),
            is_self: false,
        })
    }

    #[test]
    fn tile_states_name_the_speaker() {
        assert_eq!(speaking_label("Ana Souza, Speaking"), named("Ana Souza"));
        assert_eq!(
            speaking_label("Ana Souza, Muted, Camera off, Speaking"),
            named("Ana Souza")
        );
        assert_eq!(
            speaking_label("Bruno Lima, active speaker"),
            named("Bruno Lima")
        );
        assert_eq!(
            speaking_label("Bruno Lima (Guest), Falando"),
            named("Bruno Lima")
        );
        assert_eq!(
            speaking_label("Bruno  Lima is speaking"),
            named("Bruno Lima")
        );
        assert_eq!(speaking_label("Speaking: Carla"), named("Carla"));
        assert_eq!(
            speaking_label("Active speaker: Carla Dias"),
            named("Carla Dias")
        );
        assert_eq!(speaking_label("Dan (speaking)"), named("Dan"));
    }

    #[test]
    fn the_local_users_tile_is_marked() {
        assert_eq!(
            speaking_label("Alex Rivera (You), Speaking"),
            Some(SpeakingLabel {
                name: "Alex Rivera".into(),
                is_self: true
            })
        );
        assert_eq!(
            speaking_label("Alex Rivera, You, Speaking").map(|label| label.is_self),
            Some(true)
        );
    }

    #[test]
    fn other_labels_are_not_speakers() {
        for text in [
            "Ana Souza",
            "Ana Souza, Muted",
            "Ana Souza, not speaking",
            "No one is speaking",
            "Speaking",
            "Speaker view",
            "Mute, Speaking",
            "Someone, Speaking",
            "I think the new plan is speaking to everyone",
            "the build is speaking",
            "Hi all, Ana is speaking next, then Bruno",
            "Speaker 1, Speaking",
            "",
        ] {
            assert_eq!(speaking_label(text), None, "{text:?}");
        }
    }

    fn node(role: &str, description: &str) -> AxNode {
        AxNode {
            index: 0,
            tree_path: vec![],
            element_hash: None,
            role: Some(role.into()),
            identifier: None,
            title: None,
            value: None,
            description: Some(description.into()),
            placeholder: None,
            enabled: None,
            settable_value: false,
            bounds: None,
            text: description.into(),
            within_zoom_meeting_scope: false,
            within_zoom_chat_scope: false,
            within_slack_huddle_scope: false,
        }
    }

    #[test]
    fn a_window_lists_each_speaker_once_and_never_typed_text() {
        let nodes = vec![
            node("AXGroup", "Ana Souza, Speaking"),
            node("AXButton", "ana souza, Muted, Speaking"),
            node("AXGroup", "Bruno, Speaking"),
            node("AXGroup", "Alex (You), Speaking"),
            node("AXTextArea", "Carla is speaking"),
            node("AXGroup", "Dan, Muted"),
        ];
        let (others, selves) = speaking_names(&nodes);
        assert_eq!(others, vec!["Ana Souza".to_owned(), "Bruno".to_owned()]);
        assert_eq!(selves, vec!["Alex".to_owned()]);
    }
}

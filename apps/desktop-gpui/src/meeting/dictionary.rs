//! Unlocked fork: the user's dictionary applied to finished transcripts. Local engines
//! (Parakeet via Soniqo, Apple Speech) ignore keywords, so registered terms come out spelled
//! by ear; `anlg_transcript::dictionary` snaps them back without any model or network call.
//! Corrected meeting words keep the engine's text under `metadata.dictionary_original`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use anlg_transcript::dictionary::{self as fix, Correction, Dictionary, WordGuard};
use anlg_transcript::{StoredSpeakerHint, StoredTranscriptWord};
use serde_json::Value;

use super::config::Preferences;
use super::model::Word;

pub const SETTING: &str = "personalization_dictionary_terms";

pub fn terms(preferences: &Preferences) -> Vec<String> {
    preferences.strings(SETTING).unwrap_or_default()
}

/// Knows the words of the spoken languages (and English) through the system spell checker.
pub struct SpellGuard {
    languages: Vec<String>,
}

impl SpellGuard {
    pub fn new(languages: &[anlg_language::Language]) -> Self {
        let mut codes: Vec<String> = languages
            .iter()
            .map(
                |language| match (language.iso639_code(), language.region()) {
                    (code, Some(region)) => format!("{code}_{}", region.to_uppercase()),
                    ("pt", None) => "pt_BR".into(),
                    (code, None) => code.into(),
                },
            )
            .collect();
        if codes.is_empty() {
            codes.push("pt_BR".into());
        }
        codes.push("en".into());
        let mut seen = std::collections::HashSet::new();
        codes.retain(|code| seen.insert(code.clone()));
        Self { languages: codes }
    }

    pub fn from_preferences(preferences: &Preferences) -> Self {
        Self::new(&preferences.languages().unwrap_or_default())
    }
}

impl WordGuard for SpellGuard {
    fn is_word(&self, word: &str) -> bool {
        static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
        let key = format!("{}\u{0}{word}", self.languages.join(","));
        let cache = CACHE.get_or_init(Default::default);
        if let Some(known) = cache.lock().ok().and_then(|cache| cache.get(&key).copied()) {
            return known;
        }
        let known = self
            .languages
            .iter()
            .any(|language| spelled(word, language));
        if let Ok(mut cache) = cache.lock() {
            if cache.len() > 20_000 {
                cache.clear();
            }
            cache.insert(key, known);
        }
        known
    }
}

#[cfg(target_os = "macos")]
fn spelled(word: &str, language: &str) -> bool {
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSNotFound, NSString};

    static AVAILABLE: OnceLock<Vec<String>> = OnceLock::new();
    let checker = NSSpellChecker::sharedSpellChecker();
    let available = AVAILABLE.get_or_init(|| {
        checker
            .availableLanguages()
            .iter()
            .map(|language| language.to_string())
            .collect()
    });
    let is_available = |code: &str| available.iter().any(|available| available == code);
    let language = if is_available(language) {
        language
    } else {
        match language.split('_').next() {
            Some(base) if is_available(base) => base,
            _ => return false,
        }
    };
    // SAFETY: the word count pointer may be null.
    let range = unsafe {
        checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
            &NSString::from_str(word),
            0,
            Some(&NSString::from_str(language)),
            false,
            0,
            std::ptr::null_mut(),
        )
    };
    range.location == NSNotFound as usize
}

/// Without a spell checker every word counts as real, so only exact spellings and joins of
/// non-words are fixed.
#[cfg(not(target_os = "macos"))]
fn spelled(_: &str, _: &str) -> bool {
    true
}

fn log(corrections: &[Correction]) {
    for correction in corrections {
        tracing::debug!(
            original = %correction.original,
            term = %correction.term,
            "dictionary_correction"
        );
    }
}

/// Dictated text with the dictionary applied.
pub fn correct_text(text: &str, dictionary: &Dictionary, guard: &dyn WordGuard) -> String {
    if dictionary.is_empty() {
        return text.to_owned();
    }
    let (text, corrections) = fix::correct_text(text, dictionary, guard);
    log(&corrections);
    text
}

/// Corrections for words in spoken order, never joining words of different channels.
fn corrections<W>(
    words: &[W],
    channel: impl Fn(&W) -> i64,
    text: impl Fn(&W) -> &str,
    dictionary: &Dictionary,
    guard: &dyn WordGuard,
) -> Vec<Correction> {
    let mut all = Vec::new();
    if dictionary.is_empty() {
        return all;
    }
    let mut start = 0;
    while start < words.len() {
        let current = channel(&words[start]);
        let end = words[start..]
            .iter()
            .position(|word| channel(word) != current)
            .map_or(words.len(), |length| start + length);
        let tokens: Vec<&str> = words[start..end].iter().map(&text).collect();
        all.extend(
            fix::correct(&tokens, dictionary, guard)
                .into_iter()
                .map(|correction| Correction {
                    start: correction.start + start,
                    end: correction.end + start,
                    ..correction
                }),
        );
        start = end;
    }
    log(&all);
    all
}

/// A batch transcript's words before they are saved; hints of folded words go with them.
pub fn correct_stored(
    words: &mut Vec<StoredTranscriptWord>,
    hints: &mut Vec<StoredSpeakerHint>,
    dictionary: &Dictionary,
    guard: &dyn WordGuard,
) {
    let found = corrections(
        words,
        |word| word.channel.unwrap_or_default() as i64,
        |word| word.text.as_deref().unwrap_or_default(),
        dictionary,
        guard,
    );
    let mut folded_ids = Vec::new();
    fix::apply(words, &found, |word, folded, correction| {
        word.text = Some(correction.text.clone());
        if let Some(end) = folded.last().and_then(|last| last.end_ms) {
            word.end_ms = Some(end);
        }
        word.metadata = Some(fix::metadata_with_original(
            word.metadata.as_ref(),
            &correction.original,
        ));
        folded_ids.extend(folded.into_iter().map(|word| word.id));
    });
    hints.retain(|hint| {
        hint.word_id
            .as_ref()
            .is_none_or(|id| !folded_ids.contains(id))
    });
}

/// A recovered chunk's words before they replace the transcript's.
pub fn correct_recovery(
    words: &mut Vec<Word>,
    hints: &mut Vec<Value>,
    dictionary: &Dictionary,
    guard: &dyn WordGuard,
) {
    let found = corrections(
        words,
        |word| word.channel as i64,
        |word| word.text.as_str(),
        dictionary,
        guard,
    );
    let mut folded_ids = Vec::new();
    fix::apply(words, &found, |word, folded, correction| {
        word.text = correction.text.clone();
        if let Some(last) = folded.last() {
            word.end_ms = last.end_ms;
        }
        let metadata =
            fix::metadata_with_original(word.extra.get("metadata"), &correction.original);
        word.extra.insert("metadata".into(), metadata);
        folded_ids.extend(folded.into_iter().map(|word| word.id));
    });
    hints.retain(|hint| {
        hint["word_id"]
            .as_str()
            .is_none_or(|id| !folded_ids.iter().any(|folded| folded == id))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashSet};

    fn dictionary() -> Dictionary {
        Dictionary::new(["Cardioline", "ChatGPT", "Vireo ARK"])
    }

    fn guard() -> HashSet<&'static str> {
        ["o", "line", "chat", "vireo", "arc"].into_iter().collect()
    }

    fn stored(id: &str, text: &str, start: f64, end: f64, channel: f64) -> StoredTranscriptWord {
        StoredTranscriptWord {
            id: id.into(),
            text: Some(text.into()),
            start_ms: Some(start),
            end_ms: Some(end),
            channel: Some(channel),
            speaker: None,
            metadata: Some(Value::String(
                r#"{"timing":{"source":"provider_word"}}"#.into(),
            )),
        }
    }

    #[test]
    fn stored_words_merge_and_keep_the_original() {
        let mut words = vec![
            stored("a", " o", 0., 100., 0.),
            stored("b", " cárdio", 100., 400., 0.),
            stored("c", " line.", 450., 800., 0.),
            stored("d", " chat", 0., 300., 1.),
            stored("e", " GP", 300., 500., 1.),
        ];
        let hint = |id: &str| StoredSpeakerHint {
            id: format!("h{id}"),
            word_id: Some(id.into()),
            hint_type: "provider_speaker_index".into(),
            value: Value::Null,
        };
        let mut hints = vec![hint("b"), hint("c"), hint("d"), hint("e")];
        correct_stored(&mut words, &mut hints, &dictionary(), &guard());
        let texts: Vec<_> = words.iter().map(|w| w.text.clone().unwrap()).collect();
        assert_eq!(texts, [" o", " Cardioline.", " ChatGPT"]);
        assert_eq!(
            (words[1].start_ms, words[1].end_ms),
            (Some(100.), Some(800.))
        );
        assert_eq!((words[2].start_ms, words[2].end_ms), (Some(0.), Some(500.)));
        let metadata: Value =
            serde_json::from_str(words[1].metadata.as_ref().unwrap().as_str().unwrap()).unwrap();
        assert_eq!(metadata["dictionary_original"], "cárdio line.");
        assert_eq!(metadata["timing"]["source"], "provider_word");
        let kept: Vec<_> = hints.iter().map(|hint| hint.id.as_str()).collect();
        assert_eq!(kept, ["hb", "hd"]);
    }

    #[test]
    fn channels_never_join() {
        let mut words = vec![
            stored("a", " cárdio", 0., 1., 0.),
            stored("b", " line", 0., 1., 1.),
        ];
        correct_stored(&mut words, &mut Vec::new(), &dictionary(), &guard());
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn recovery_words_merge() {
        let word = |id: &str, text: &str, start, end| Word {
            id: id.into(),
            text: text.into(),
            start_ms: start,
            end_ms: end,
            channel: 0,
            extra: BTreeMap::new(),
        };
        let mut words = vec![word("a", "Vireo ", 0, 300), word("b", "arc ", 300, 600)];
        let mut hints = vec![serde_json::json!({"id": "x", "word_id": "b"})];
        correct_recovery(&mut words, &mut hints, &dictionary(), &guard());
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].text, "Vireo ARK ");
        assert_eq!((words[0].start_ms, words[0].end_ms), (0, 600));
        let metadata: Value =
            serde_json::from_str(words[0].extra["metadata"].as_str().unwrap()).unwrap();
        assert_eq!(metadata["dictionary_original"], "Vireo arc");
        assert!(hints.is_empty());
    }

    #[test]
    fn dictated_text() {
        assert_eq!(
            correct_text("pergunta pro chat GP", &dictionary(), &guard()),
            "pergunta pro ChatGPT"
        );
        assert_eq!(
            correct_text("nada", &Dictionary::default(), &guard()),
            "nada"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_spell_checker_guards_real_words() {
        let guard = SpellGuard::new(&["pt".parse().unwrap()]);
        for word in ["carros", "arquivo", "mapa", "arc"] {
            assert!(guard.is_word(word), "{word}");
        }
        for word in ["cardius", "felipe", "chatgpt"] {
            assert!(!guard.is_word(word), "{word}");
        }
        assert_eq!(
            correct_text(
                "a cárdius e os carros do Felipe",
                &Dictionary::new(["Cardios", "Filipe"]),
                &guard
            ),
            "a Cardios e os carros do Filipe"
        );
    }

    #[test]
    fn spell_guard_languages() {
        let guard = SpellGuard::new(&["pt".parse().unwrap(), "en-US".parse().unwrap()]);
        assert_eq!(guard.languages, ["pt_BR", "en_US", "en"]);
        assert_eq!(SpellGuard::new(&[]).languages, ["pt_BR", "en"]);
    }
}

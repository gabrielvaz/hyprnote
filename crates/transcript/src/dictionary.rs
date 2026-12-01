//! Unlocked fork: deterministic dictionary correction. Speech engines that ignore keywords
//! (on-device Parakeet, Apple Speech) spell registered terms phonetically ("cárdio line",
//! "chat GP", "Vireo arc"); this snaps near misses of one to three transcript tokens back to the
//! user's spelling. It is pure: the caller supplies a [`WordGuard`] that knows which words are
//! valid in the spoken languages, so real words are never rewritten into terms.

use serde_json::Value;

/// Key under a word's metadata that keeps the text the engine produced.
pub const ORIGINAL_KEY: &str = "dictionary_original";

/// The longest run of transcript tokens that may collapse into one term.
const MAX_WINDOW: usize = 3;

/// Whether a lowercase word is valid in one of the spoken languages.
pub trait WordGuard {
    fn is_word(&self, word: &str) -> bool;
}

/// A guard that knows no words: only use it where every token may be corrected.
pub struct NoGuard;

impl WordGuard for NoGuard {
    fn is_word(&self, _: &str) -> bool {
        false
    }
}

impl<S: std::hash::BuildHasher> WordGuard for std::collections::HashSet<&str, S> {
    fn is_word(&self, word: &str) -> bool {
        self.contains(word)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// All caps ("MAPA", "ARK"): case is only fixed when the token is not a common word.
    Acronym,
    /// One capitalized word without digits ("Filipe", "Cardioline"): a stricter threshold.
    Name,
    /// All lowercase ("marketing"): the token keeps its own sentence casing.
    Lower,
    Other,
}

#[derive(Debug, Clone)]
struct Term {
    text: String,
    norm: String,
    phonetic: String,
    words: usize,
    kind: Kind,
    max_distance: usize,
}

impl Term {
    fn new(text: &str) -> Option<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let norm = normalize(&text);
        if norm.is_empty() {
            return None;
        }
        let single = !text.contains(' ');
        let letters = text.chars().filter(|c| c.is_alphabetic());
        let kind =
            if single && letters.clone().count() >= 2 && letters.clone().all(char::is_uppercase) {
                Kind::Acronym
            } else if single
                && text.chars().next().is_some_and(char::is_uppercase)
                && !text.chars().any(|c| c.is_ascii_digit())
            {
                Kind::Name
            } else if letters.clone().all(char::is_lowercase) {
                Kind::Lower
            } else {
                Kind::Other
            };
        let length = norm.chars().count();
        let max_distance = match (length, kind) {
            (0..=3, _) => 0,
            (_, Kind::Name) => 1,
            (4..=6, _) => 1,
            (7..=11, _) => 2,
            _ => 3,
        };
        Some(Self {
            phonetic: phonetic(&text),
            words: text.split(' ').count(),
            text,
            norm,
            kind,
            max_distance,
        })
    }
}

/// The registered spellings, ready for matching.
#[derive(Debug, Clone, Default)]
pub struct Dictionary {
    terms: Vec<Term>,
}

impl Dictionary {
    pub fn new<S: AsRef<str>>(terms: impl IntoIterator<Item = S>) -> Self {
        let mut seen = std::collections::HashSet::new();
        let terms = terms
            .into_iter()
            .filter_map(|term| Term::new(term.as_ref()))
            .filter(|term| seen.insert(term.text.clone()))
            .collect();
        Self { terms }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }
}

/// Tokens `start..end` become one token with `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    pub start: usize,
    pub end: usize,
    /// The replacement token, keeping the first token's leading and the last token's trailing
    /// whitespace and punctuation.
    pub text: String,
    /// The replaced tokens as the engine wrote them, trimmed.
    pub original: String,
    pub term: String,
}

/// Lowercase, without diacritics, punctuation or spaces.
pub fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(fold)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        c => c,
    }
}

/// A rough sound key shared by Portuguese and English spellings: c/k/q sound alike, ç/s/z,
/// ph/f, w/v, y/i, silent h, and doubled letters count once.
pub fn phonetic(value: &str) -> String {
    let lower: Vec<char> = value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ç' { 's' } else { fold(c) })
        .filter(|c| c.is_alphanumeric())
        .collect();
    let mut out = Vec::with_capacity(lower.len());
    let mut index = 0;
    while index < lower.len() {
        let c = lower[index];
        let next = lower.get(index + 1).copied();
        let (sound, step) = match (c, next) {
            ('p', Some('h')) => (Some('f'), 2),
            ('c' | 's', Some('h')) => (Some('x'), 2),
            ('l' | 'n' | 't', Some('h')) => (Some(c), 2),
            ('q', Some('u')) => (Some('k'), 2),
            ('c', Some('e' | 'i' | 'y')) => (Some('s'), 1),
            ('c' | 'q' | 'k', _) => (Some('k'), 1),
            ('z', _) => (Some('s'), 1),
            ('w', _) => (Some('v'), 1),
            ('y', _) => (Some('i'), 1),
            ('h', _) => (None, 1),
            (c, _) => (Some(c), 1),
        };
        if let Some(sound) = sound
            && out.last() != Some(&sound)
        {
            out.push(sound);
        }
        index += step;
    }
    out.into_iter().collect()
}

/// Optimal string alignment distance: insertions, deletions, substitutions and adjacent
/// transpositions each cost one.
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let width = b.len() + 1;
    let mut table = vec![0usize; (a.len() + 1) * width];
    for i in 0..=a.len() {
        table[i * width] = i;
    }
    for (j, cell) in table.iter_mut().enumerate().take(width) {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (table[(i - 1) * width + j] + 1)
                .min(table[i * width + j - 1] + 1)
                .min(table[(i - 1) * width + j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(table[(i - 2) * width + j - 2] + 1);
            }
            table[i * width + j] = best;
        }
    }
    table[a.len() * width + b.len()]
}

/// A token split into leading punctuation/whitespace, the word, and trailing punctuation.
struct Parts<'a> {
    lead: &'a str,
    core: &'a str,
    trail: &'a str,
}

fn parts(token: &str) -> Parts<'_> {
    let start = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(at, _)| at);
    let Some(start) = start else {
        return Parts {
            lead: token,
            core: "",
            trail: "",
        };
    };
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(at, c)| at + c.len_utf8())
        .unwrap_or(token.len());
    Parts {
        lead: &token[..start],
        core: &token[start..end],
        trail: &token[end..],
    }
}

struct Candidate<'a> {
    term: &'a Term,
    size: usize,
    distance: usize,
}

/// The corrections for `tokens` (each one transcript word, possibly with whitespace and
/// punctuation around it), in order and never overlapping.
pub fn correct(tokens: &[&str], dictionary: &Dictionary, guard: &dyn WordGuard) -> Vec<Correction> {
    let mut corrections = Vec::new();
    if dictionary.is_empty() {
        return corrections;
    }
    let parts: Vec<Parts<'_>> = tokens.iter().map(|token| parts(token)).collect();
    let mut index = 0;
    while index < tokens.len() {
        match best_at(&parts, index, dictionary, guard) {
            Some(candidate) => {
                let end = index + candidate.size;
                if let Some(correction) = build(tokens, &parts, index, end, candidate.term) {
                    corrections.push(correction);
                }
                index = end;
            }
            None => index += 1,
        }
    }
    corrections
}

fn best_at<'a>(
    parts: &[Parts<'_>],
    start: usize,
    dictionary: &'a Dictionary,
    guard: &dyn WordGuard,
) -> Option<Candidate<'a>> {
    let mut best: Option<Candidate<'a>> = None;
    let mut ambiguous = false;
    for size in 1..=MAX_WINDOW.min(parts.len() - start) {
        let window = &parts[start..start + size];
        if !joinable(window) {
            break;
        }
        let joined: String = window.iter().map(|part| part.core).collect();
        let norm = normalize(&joined);
        if norm.is_empty() {
            break;
        }
        let sound = phonetic(&joined);
        let length = norm.chars().count();
        // A window that already spells a registered term is never swapped for another one.
        let registered = dictionary.terms.iter().any(|term| term.norm == norm);
        for term in &dictionary.terms {
            if length.abs_diff(term.norm.chars().count()) > term.max_distance {
                continue;
            }
            let exact = norm == term.norm;
            let distance = if exact {
                0
            } else {
                distance(&norm, &term.norm).min(distance(&sound, &term.phonetic))
            };
            if distance > term.max_distance || (!exact && term.max_distance == 0) {
                continue;
            }
            let allowed = if exact {
                exact_allowed(window, term, guard)
            } else {
                fuzzy_allowed(window, &sound, term, registered, distance, guard)
            };
            if !allowed {
                continue;
            }
            match &best {
                Some(current) if (current.distance, current.size) < (distance, size) => {
                    continue;
                }
                Some(current) if (current.distance, current.size) == (distance, size) => {
                    if current.term.text != term.text {
                        ambiguous = true;
                    }
                }
                _ => {
                    ambiguous = false;
                    best = Some(Candidate {
                        term,
                        size,
                        distance,
                    });
                }
            }
        }
    }
    if ambiguous { None } else { best }
}

/// Tokens join only inside a phrase: no punctuation between them.
fn joinable(window: &[Parts<'_>]) -> bool {
    let last = window.len() - 1;
    window.iter().enumerate().all(|(index, part)| {
        !part.core.is_empty()
            && (index == last || part.trail.trim().is_empty())
            && (index == 0 || part.lead.trim().is_empty())
    })
}

fn fuzzy_allowed(
    window: &[Parts<'_>],
    sound: &str,
    term: &Term,
    registered: bool,
    distance: usize,
    guard: &dyn WordGuard,
) -> bool {
    if registered || sound.chars().next() != term.phonetic.chars().next() {
        return false;
    }
    // Without accents too: "cárdio" is the English "cardio".
    let is_word = |part: &Parts<'_>| {
        let lower = part.core.to_lowercase();
        let plain = normalize(&lower);
        guard.is_word(&lower) || (plain != lower && guard.is_word(&plain))
    };
    if window.len() == 1 {
        // A real word is what the speaker said ("carros", "luas"), not a misheard term.
        !is_word(&window[0])
    } else {
        // Joining is strong evidence on its own, but a phrase of real words only becomes a
        // phrase term of as many words with one letter off ("Vireo arc"), never one word
        // ("car dos" is not "Cardios").
        !window.iter().all(is_word) || (distance <= 1 && term.words == window.len())
    }
}

fn exact_allowed(window: &[Parts<'_>], term: &Term, guard: &dyn WordGuard) -> bool {
    if window.len() > 1 {
        return true;
    }
    let core = window[0].core;
    match term.kind {
        // "mapa" is a map, not the MAPA exam; "ark" stays a word too.
        Kind::Acronym => {
            core.chars()
                .filter(|c| c.is_alphabetic())
                .all(char::is_uppercase)
                || !guard.is_word(&core.to_lowercase())
        }
        // Lowercase terms leave a single word's casing to the sentence.
        Kind::Lower => core.to_lowercase() != term.text,
        Kind::Name | Kind::Other => true,
    }
}

fn build(
    tokens: &[&str],
    parts: &[Parts<'_>],
    start: usize,
    end: usize,
    term: &Term,
) -> Option<Correction> {
    let first = &parts[start];
    let last = &parts[end - 1];
    let mut replacement = term.text.clone();
    if term.kind == Kind::Lower && first.core.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = replacement.chars();
        replacement = chars
            .next()
            .map(|c| c.to_uppercase().chain(chars).collect())
            .unwrap_or_default();
    }
    if end - start == 1 && first.core == replacement {
        return None;
    }
    Some(Correction {
        start,
        end,
        text: format!("{}{}{}", first.lead, replacement, last.trail),
        original: tokens[start..end].concat().trim().to_owned(),
        term: term.text.clone(),
    })
}

/// Applies `corrections` (from [`correct`] on these words) to `words`: the first word of each
/// window is handed to `merge` with the words folded into it, which are removed.
pub fn apply<W>(
    words: &mut Vec<W>,
    corrections: &[Correction],
    mut merge: impl FnMut(&mut W, Vec<W>, &Correction),
) {
    for correction in corrections.iter().rev() {
        if correction.end > words.len() || correction.start >= correction.end {
            continue;
        }
        let folded: Vec<W> = words.drain(correction.start + 1..correction.end).collect();
        merge(&mut words[correction.start], folded, correction);
    }
}

/// `text` with its dictionary corrections applied; whitespace between words is kept.
pub fn correct_text(
    text: &str,
    dictionary: &Dictionary,
    guard: &dyn WordGuard,
) -> (String, Vec<Correction>) {
    let mut tokens: Vec<&str> = Vec::new();
    let mut start = 0;
    let mut in_word = false;
    for (at, c) in text.char_indices() {
        if c.is_whitespace() {
            if in_word {
                tokens.push(&text[start..at]);
                start = at;
                in_word = false;
            }
        } else {
            in_word = true;
        }
    }
    if start < text.len() {
        tokens.push(&text[start..]);
    }
    let corrections = correct(&tokens, dictionary, guard);
    if corrections.is_empty() {
        return (text.to_owned(), corrections);
    }
    let mut owned: Vec<String> = tokens.iter().map(|token| (*token).to_owned()).collect();
    apply(&mut owned, &corrections, |word, _, correction| {
        *word = correction.text.clone();
    });
    (owned.concat(), corrections)
}

/// A word's metadata with the engine's text kept under [`ORIGINAL_KEY`], in the shape it came
/// in (stored words keep metadata as a JSON string). An earlier original is never replaced.
pub fn metadata_with_original(metadata: Option<&Value>, original: &str) -> Value {
    let (mut object, as_string) = match metadata {
        Some(Value::String(json)) => (
            serde_json::from_str::<Value>(json)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| Value::Object(Default::default())),
            true,
        ),
        Some(Value::Object(map)) => (Value::Object(map.clone()), false),
        _ => (Value::Object(Default::default()), true),
    };
    if let Some(map) = object.as_object_mut() {
        map.entry(ORIGINAL_KEY)
            .or_insert_with(|| Value::String(original.to_owned()));
    }
    if as_string {
        Value::String(object.to_string())
    } else {
        object
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const TERMS: &[&str] = &[
        "Cardioline",
        "Cardios",
        "Vireo ARK",
        "ARK",
        "Claude",
        "Luis",
        "Filipe",
        "marketing",
        "MAPA",
        "ChatGPT",
    ];

    /// What the macOS spell checker says for pt-BR and English, lowercase.
    fn words() -> HashSet<&'static str> {
        [
            "mapa",
            "carros",
            "arquivo",
            "arc",
            "ark",
            "line",
            "chat",
            "claude",
            "marketing",
            "luas",
            "vireo",
            "cardio",
            "o",
            "de",
            "a",
            "e",
            "com",
            "exame",
            "no",
            "the",
            "and",
            "car",
            "dos",
            "filme",
            "lindo",
            "an",
            "of",
            "light",
        ]
        .into_iter()
        .collect()
    }

    fn fix(text: &str) -> String {
        fix_with(text, TERMS)
    }

    fn fix_with(text: &str, terms: &[&str]) -> String {
        correct_text(text, &Dictionary::new(terms), &words()).0
    }

    #[test]
    fn normalization_and_sound() {
        assert_eq!(normalize("Cárdio-Line!"), "cardioline");
        assert_eq!(phonetic("ark"), phonetic("arc"));
        assert_eq!(phonetic("Phelipe"), phonetic("Felipe"));
        assert_eq!(phonetic("caça"), "kasa");
        assert_eq!(phonetic("Willy"), "vili");
        assert_eq!(distance("cardios", "cardius"), 1);
        assert_eq!(distance("ab", "ba"), 1);
        assert_eq!(distance("", "abc"), 3);
    }

    #[test]
    fn split_terms_join_back() {
        assert_eq!(
            fix("Usamos o cárdio line no exame."),
            "Usamos o Cardioline no exame."
        );
        assert_eq!(fix("pergunta pro chat GP"), "pergunta pro ChatGPT");
        assert_eq!(
            fix("pergunta pro chat gpt agora"),
            "pergunta pro ChatGPT agora"
        );
        assert_eq!(fix("o Vireo arc está pronto"), "o Vireo ARK está pronto");
        assert_eq!(fix("o vireo ark, hoje"), "o Vireo ARK, hoje");
        assert_eq!(fix("time de market ing"), "time de marketing");
    }

    #[test]
    fn near_misses_snap_to_terms() {
        assert_eq!(fix("a cárdius vendeu"), "a Cardios vendeu");
        assert_eq!(fix("A Kardios vendeu"), "A Cardios vendeu");
        assert_eq!(fix("o Cardiolyne chegou"), "o Cardioline chegou");
        assert_eq!(fix("falei com o claude"), "falei com o Claude");
        assert_eq!(fix("o chatgpt respondeu"), "o ChatGPT respondeu");
        assert_eq!(fix("o markting cresceu"), "o marketing cresceu");
    }

    #[test]
    fn names_are_strict() {
        assert_eq!(fix("o Felipe ligou"), "o Filipe ligou");
        assert_eq!(fix("o Luiz ligou"), "o Luis ligou");
        // Two letters off, or another first letter, is another person.
        assert_eq!(fix("o Felipa ligou"), "o Felipa ligou");
        assert_eq!(fix("o Kilipe ligou"), "o Kilipe ligou");
        // Real words that look like names stay.
        assert_eq!(fix("Luas cheias"), "Luas cheias");
        // Both spellings registered: never swap one for the other.
        assert_eq!(
            fix_with("o Felipe e o Filipe", &["Felipe", "Filipe"]),
            "o Felipe e o Filipe"
        );
    }

    #[test]
    fn common_words_are_left_alone() {
        assert_eq!(fix("os carros chegaram"), "os carros chegaram");
        assert_eq!(fix("salvei o arquivo"), "salvei o arquivo");
        assert_eq!(fix("olha o mapa da cidade"), "olha o mapa da cidade");
        assert_eq!(fix("Mapa da cidade"), "Mapa da cidade");
        assert_eq!(fix("an arc of light"), "an arc of light");
        assert_eq!(fix("Noah's ark"), "Noah's ark");
        assert_eq!(fix("the line and the chat"), "the line and the chat");
        // Sentence casing of a lowercase term is kept.
        assert_eq!(fix("Marketing cresceu"), "Marketing cresceu");
        // A real word and its neighbour do not join into a term.
        assert_eq!(fix("o car dos meninos"), "o car dos meninos");
    }

    #[test]
    fn acronyms_fix_case_only_when_not_a_word() {
        assert_eq!(fix("o exame MAPA"), "o exame MAPA");
        assert_eq!(fix_with("rodei o gpt hoje", &["GPT"]), "rodei o GPT hoje");
        // Short terms never match fuzzily.
        assert_eq!(fix_with("o gpd", &["GPT"]), "o gpd");
    }

    #[test]
    fn punctuation_and_spacing_are_kept() {
        assert_eq!(fix("(cárdio line), e"), "(Cardioline), e");
        assert_eq!(fix("“chat gpt”?"), "“ChatGPT”?");
        assert_eq!(
            fix("  dois  espaços  claude  "),
            "  dois  espaços  Claude  "
        );
        // A sentence break never joins words.
        assert_eq!(fix("o cárdio. Line"), "o cárdio. Line");
    }

    #[test]
    fn corrections_keep_the_original() {
        let (text, corrections) = correct_text("o cárdio line,", &Dictionary::new(TERMS), &words());
        assert_eq!(text, "o Cardioline,");
        assert_eq!(
            corrections,
            vec![Correction {
                start: 1,
                end: 3,
                text: " Cardioline,".into(),
                original: "cárdio line,".into(),
                term: "Cardioline".into(),
            }]
        );
        assert!(
            correct_text("nada aqui", &Dictionary::new(TERMS), &words())
                .1
                .is_empty()
        );
        assert!(correct(&["x"], &Dictionary::new::<&str>([]), &NoGuard).is_empty());
    }

    #[test]
    fn a_realistic_sentence() {
        assert_eq!(
            fix(
                "Ontem o Felipe mostrou o cárdio line e o Vireo arc pro cliente da cárdius, \
                 e pediu pro chat GP um resumo do mapa de vendas."
            ),
            "Ontem o Filipe mostrou o Cardioline e o Vireo ARK pro cliente da Cardios, \
                 e pediu pro ChatGPT um resumo do mapa de vendas."
        );
    }

    #[test]
    fn long_terms_allow_more_and_ties_change_nothing() {
        let terms = ["Eletrocardiografia digital"];
        assert_eq!(
            fix_with("laudo de eletro cardiografia digitau", &terms),
            "laudo de Eletrocardiografia digital"
        );
        // Equally close to two terms: left as spoken.
        assert_eq!(fix_with("o Marta", &["Marto", "Marti"]), "o Marta");
    }

    #[derive(Debug, PartialEq)]
    struct Word {
        text: String,
        start: u32,
        end: u32,
        original: Option<String>,
    }

    #[test]
    fn merged_words_span_the_whole_window() {
        let mut timed: Vec<Word> = [(" pro", 0, 5), (" cárdio", 10, 20), (" line.", 21, 30)]
            .into_iter()
            .map(|(text, start, end)| Word {
                text: text.into(),
                start,
                end,
                original: None,
            })
            .collect();
        let tokens: Vec<&str> = timed.iter().map(|word| word.text.as_str()).collect();
        let corrections = correct(&tokens, &Dictionary::new(TERMS), &words());
        apply(&mut timed, &corrections, |word, folded, correction| {
            word.text = correction.text.clone();
            if let Some(last) = folded.last() {
                word.end = last.end;
            }
            word.original = Some(correction.original.clone());
        });
        assert_eq!(
            timed,
            vec![
                Word {
                    text: " pro".into(),
                    start: 0,
                    end: 5,
                    original: None
                },
                Word {
                    text: " Cardioline.".into(),
                    start: 10,
                    end: 30,
                    original: Some("cárdio line.".into())
                },
            ]
        );
    }

    #[test]
    fn metadata_keeps_its_shape_and_first_original() {
        let string = Value::String(r#"{"timing":{"source":"provider_word"}}"#.into());
        let updated = metadata_with_original(Some(&string), "cárdio line");
        let parsed: Value = serde_json::from_str(updated.as_str().unwrap()).unwrap();
        assert_eq!(parsed["timing"]["source"], "provider_word");
        assert_eq!(parsed[ORIGINAL_KEY], "cárdio line");
        let again = metadata_with_original(Some(&updated), "Cardioline");
        let parsed: Value = serde_json::from_str(again.as_str().unwrap()).unwrap();
        assert_eq!(parsed[ORIGINAL_KEY], "cárdio line");
        let object = serde_json::json!({"a": 1});
        assert_eq!(
            metadata_with_original(Some(&object), "x"),
            serde_json::json!({"a": 1, ORIGINAL_KEY: "x"})
        );
        assert!(metadata_with_original(None, "x").is_string());
    }
}

//! Unlocked fork: a provisional title for an untitled note when its recording starts.
//!
//! 1. The meeting's own name, read from the meeting app's call window title
//!    ("Quarterly roadmap - design to marketing hand-off | Microsoft Teams" gives
//!    "Quarterly roadmap - design to marketing hand-off"). It is kept like a calendar title.
//! 2. Otherwise "<App> · <weekday> <date> · <time>" in the main language, e.g.
//!    "Teams · seg 30/11 · 13:24". The AI auto-title treats it as a placeholder.
//!
//! The fallback is recognized by its shape ([`is_fallback`]) rather than a stored marker: it
//! needs no schema change, survives sync and export, and a user who edits the title breaks
//! the shape, so their edit is kept.

use chrono::{Datelike, NaiveDateTime, Timelike};

use super::apps::{BROWSER_APP_IDS, Inspection, MeetingPlatform, MicApp};

/// Titles the app gives a note it created without one.
const PLACEHOLDERS: [&str; 7] = [
    "untitled",
    "untitled note",
    "untitled meeting",
    "untitled event",
    "new note",
    "new meeting",
    "note",
];

/// Whether `title` is empty or a placeholder the app gave an untitled note.
pub fn is_untitled(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    title.is_empty() || PLACEHOLDERS.contains(&title.as_str())
}

const SEPARATOR: &str = " · ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Pt,
    It,
}

impl Lang {
    /// The main language setting (`ai_language`, e.g. "pt-BR"); unknown ones read as English.
    pub fn from_code(code: &str) -> Self {
        let base = code
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match base.as_str() {
            "pt" => Self::Pt,
            "it" => Self::It,
            _ => Self::En,
        }
    }

    fn weekdays(self) -> [&'static str; 7] {
        match self {
            Self::En => ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
            Self::Pt => ["seg", "ter", "qua", "qui", "sex", "sáb", "dom"],
            Self::It => ["lun", "mar", "mer", "gio", "ven", "sab", "dom"],
        }
    }

    fn meeting(self) -> &'static str {
        match self {
            Self::En => "Meeting",
            Self::Pt => "Reunião",
            Self::It => "Riunione",
        }
    }
}

/// "Teams · seg 30/11 · 13:24", "Teams · Mon 11/30 · 1:24 PM", "Teams · lun 30/11 · 13:24";
/// "Reunião · seg 30/11 · 13:24" when no app is known.
pub fn fallback_title(app: Option<&str>, language: &str, at: NaiveDateTime) -> String {
    let lang = Lang::from_code(language);
    let app = app
        .map(str::trim)
        .filter(|app| !app.is_empty())
        .unwrap_or(lang.meeting());
    let weekday = lang.weekdays()[at.weekday().num_days_from_monday() as usize];
    let (day, month) = (at.day(), at.month());
    let (hour, minute) = (at.hour(), at.minute());
    let (date, time) = match lang {
        Lang::En => {
            let (pm, hour12) = at.hour12();
            let suffix = if pm { "PM" } else { "AM" };
            (
                format!("{month}/{day}"),
                format!("{hour12}:{minute:02} {suffix}"),
            )
        }
        Lang::Pt | Lang::It => (
            format!("{day:02}/{month:02}"),
            format!("{hour:02}:{minute:02}"),
        ),
    };
    format!("{app}{SEPARATOR}{weekday} {date}{SEPARATOR}{time}")
}

fn is_day_month(value: &str) -> bool {
    let mut parts = value.split('/');
    let number = |part: Option<&str>| {
        part.is_some_and(|part| {
            (1..=2).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit())
        })
    };
    number(parts.next()) && number(parts.next()) && parts.next().is_none()
}

fn is_clock(value: &str) -> bool {
    let value = value
        .strip_suffix(" AM")
        .or_else(|| value.strip_suffix(" PM"))
        .unwrap_or(value);
    let Some((hour, minute)) = value.split_once(':') else {
        return false;
    };
    (1..=2).contains(&hour.len())
        && minute.len() == 2
        && hour
            .chars()
            .chain(minute.chars())
            .all(|c| c.is_ascii_digit())
}

/// Whether `title` is a fallback title from [`fallback_title`], in any supported language.
pub fn is_fallback(title: &str) -> bool {
    let parts: Vec<&str> = title.trim().split(SEPARATOR).collect();
    let [app, day, time] = parts.as_slice() else {
        return false;
    };
    let Some((weekday, date)) = day.split_once(' ') else {
        return false;
    };
    !app.trim().is_empty()
        && [Lang::En, Lang::Pt, Lang::It]
            .iter()
            .any(|lang| lang.weekdays().contains(&weekday))
        && is_day_month(date)
        && is_clock(time)
}

/// Window title names that only say which app or screen it is.
const GENERIC: &[&str] = &[
    "microsoft teams",
    "teams",
    "meeting",
    "meetings",
    "meet now",
    "reunião",
    "reuniao",
    "reunião agora",
    "riunione",
    "riunione immediata",
    "zoom",
    "zoom meeting",
    "zoom workplace",
    "zoom webinar",
    "google meet",
    "meet",
    "chat",
    "calendar",
    "calendário",
    "calendario",
    "activity",
    "atividade",
    "attività",
    "calls",
    "chamadas",
    "chiamate",
    "untitled",
    "new tab",
    "nova guia",
    "nova aba",
    "nuova scheda",
    "slack",
    "huddle",
    "webex",
    "discord",
    "facetime",
    "whatsapp",
];

/// App and browser names that window titles carry around the meeting's name.
const APP_NAMES: &[&str] = &[
    "Microsoft Teams",
    "Microsoft Teams (work or school)",
    "Teams",
    "Zoom Workplace",
    "Zoom Meeting",
    "Zoom",
    "Google Meet",
    "Webex",
    "Slack",
    "Discord",
    "Google Chrome",
    "Chrome",
    "Microsoft Edge",
    "Edge",
    "Safari",
    "Mozilla Firefox",
    "Firefox",
    "Brave",
    "Arc",
    "Vivaldi",
    "Opera",
];
/// Browsers also add a profile name after their own; the title is cut at the browser name.
const BROWSER_NAMES: &[&str] = &[
    "Google Chrome",
    "Microsoft Edge",
    "Mozilla Firefox",
    "Safari",
    "Brave",
    "Vivaldi",
];
const SEPARATORS: &[&str] = &[" | ", " - ", " – ", " — "];
const MEET_PREFIXES: &[&str] = &["Meet - ", "Meet – ", "Meet — ", "Meet: "];
const MAX_CHARS: usize = 120;

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

fn strip_suffix_ci<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let start = value.len().checked_sub(suffix.len())?;
    let tail = value.get(start..)?;
    tail.eq_ignore_ascii_case(suffix).then(|| &value[..start])
}

fn rfind_ci(value: &str, needle: &str) -> Option<usize> {
    (0..=value.len().checked_sub(needle.len())?)
        .rev()
        .find(|&index| {
            value
                .get(index..index + needle.len())
                .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
        })
}

fn is_meet_code(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 3
        && parts
            .iter()
            .zip([3, 4, 3])
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_lowercase()))
}

fn is_url(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    if value.contains("://") || value.to_ascii_lowercase().starts_with("www.") {
        return true;
    }
    let host = value.split('/').next().unwrap_or_default();
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Whether a cleaned window title says nothing about the meeting itself.
pub fn is_generic(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    lower.chars().count() < 3
        || !lower.chars().any(char::is_alphanumeric)
        || GENERIC.contains(&lower.as_str())
        || is_untitled(&lower)
        || is_meet_code(&lower)
        || is_url(&lower)
}

/// The meeting's name in a meeting app's window title, without app and browser names, or
/// `None` when what is left is generic.
pub fn clean_window_title(raw: &str) -> Option<String> {
    // Bidi marks and zero-width characters (Edge puts one in its name) go first.
    let visible: String = raw
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
            )
        })
        .collect();
    let mut title = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    for browser in BROWSER_NAMES {
        for separator in SEPARATORS {
            if let Some(index) = rfind_ci(&title, &format!("{separator}{browser}")) {
                title.truncate(index);
            }
        }
    }
    loop {
        let before = title.clone();
        for name in APP_NAMES {
            for separator in SEPARATORS {
                if let Some(rest) = strip_suffix_ci(&title, &format!("{separator}{name}")) {
                    title = rest.trim().to_owned();
                }
                if let Some(rest) = strip_prefix_ci(&title, &format!("{name}{separator}")) {
                    title = rest.trim().to_owned();
                }
            }
        }
        for prefix in MEET_PREFIXES {
            if let Some(rest) = strip_prefix_ci(&title, prefix) {
                title = rest.trim().to_owned();
            }
        }
        title = title
            .trim_matches(|c: char| c.is_whitespace() || matches!(c, '|' | '-' | '–' | '—' | '·'))
            .to_owned();
        if title == before {
            break;
        }
    }
    if is_generic(&title) {
        return None;
    }
    if title.chars().count() > MAX_CHARS {
        title = title
            .chars()
            .take(MAX_CHARS)
            .collect::<String>()
            .trim_end()
            .to_owned();
    }
    Some(title)
}

/// The short name of a meeting platform, for the fallback title.
pub fn platform_name(platform: &MeetingPlatform) -> Option<&'static str> {
    Some(match platform {
        MeetingPlatform::Zoom => "Zoom",
        MeetingPlatform::GoogleMeet => "Google Meet",
        MeetingPlatform::MicrosoftTeams => "Teams",
        MeetingPlatform::Slack => "Slack",
        MeetingPlatform::Discord => "Discord",
        MeetingPlatform::Webex => "Webex",
        MeetingPlatform::Unknown => return None,
    })
}

fn is_browser(id: &str) -> bool {
    BROWSER_APP_IDS.contains(&id)
}

fn short_app_name(name: String) -> String {
    match name.as_str() {
        "Microsoft Teams" | "Microsoft Teams (work or school)" | "Microsoft Teams classic" => {
            "Teams".into()
        }
        "zoom.us" | "Zoom Workplace" => "Zoom".into(),
        _ => name,
    }
}

/// Meeting windows worth reading: on a call or belonging to an app that triggered the
/// capture, the capture's own apps first.
fn candidates<'a>(inspections: &'a [Inspection], triggers: &[String]) -> Vec<&'a Inspection> {
    let mut found: Vec<&Inspection> = inspections
        .iter()
        .filter(|inspection| inspection.active_call || triggers.contains(&inspection.app.id))
        .collect();
    found.sort_by_key(|inspection| {
        (
            !triggers.contains(&inspection.app.id),
            !inspection.active_call,
            inspection.platform == MeetingPlatform::Unknown,
        )
    });
    found
}

/// Option 1: the meeting's name from the call window's title.
pub fn meeting_window_title(inspections: &[Inspection], triggers: &[String]) -> Option<String> {
    candidates(inspections, triggers)
        .into_iter()
        .find_map(|inspection| {
            inspection
                .window_title
                .as_deref()
                .and_then(clean_window_title)
        })
}

/// The meeting app's display name for the fallback title: the platform seen on a call
/// window, else the app that triggered the capture (browsers say nothing on their own).
pub fn meeting_app_name(
    inspections: &[Inspection],
    triggers: &[String],
    mic: &[MicApp],
) -> Option<String> {
    if let Some(name) = candidates(inspections, triggers)
        .into_iter()
        .find_map(|inspection| platform_name(&inspection.platform))
    {
        return Some(name.into());
    }
    triggers.iter().filter(|id| !is_browser(id)).find_map(|id| {
        let app = mic
            .iter()
            .find(|app| &app.id == id)
            .cloned()
            .unwrap_or_else(|| MicApp::new(id.clone(), String::new()));
        let name = crate::meeting::automation::apps::display_name(&app);
        let name = name.trim();
        (!name.is_empty()).then(|| short_app_name(name.to_owned()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::schedule::apps::{MeetingApp, MeetingSurface};
    use chrono::NaiveDate;

    fn at(hour: u32, minute: u32) -> NaiveDateTime {
        // Monday, 30 November 2026.
        NaiveDate::from_ymd_opt(2026, 11, 30)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    }

    fn inspection(
        id: &str,
        platform: MeetingPlatform,
        active_call: bool,
        title: Option<&str>,
    ) -> Inspection {
        Inspection {
            active_call,
            app: MeetingApp {
                id: id.into(),
                name: id.into(),
            },
            pid: 1,
            platform,
            surface: MeetingSurface::Native,
            accessibility_trusted: true,
            window_title: title.map(Into::into),
            remote_screen_share: false,
            local_screen_share: false,
            local_share_bounds: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn cleans_window_titles() {
        let cases = [
            (
                "Quarterly roadmap - design to marketing hand-off | Microsoft Teams",
                "Quarterly roadmap - design to marketing hand-off",
            ),
            (
                "Quarterly roadmap - design to marketing hand-off",
                "Quarterly roadmap - design to marketing hand-off",
            ),
            ("Weekly sync - Microsoft Teams", "Weekly sync"),
            ("Microsoft Teams - Weekly sync", "Weekly sync"),
            ("Pricing review – Zoom", "Pricing review"),
            ("Meet - Product review - Google Chrome", "Product review"),
            ("Meet – Revisão de vendas — Safari", "Revisão de vendas"),
            ("Meet – Planning - Google Chrome - Alex (Work)", "Planning"),
            ("Kickoff Atlas - Microsoft\u{200B} Edge", "Kickoff Atlas"),
            (
                "  Riunione   budget Q4  |  Microsoft Teams ",
                "Riunione budget Q4",
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                clean_window_title(raw).as_deref(),
                Some(expected),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn rejects_generic_window_titles() {
        for raw in [
            "",
            "Microsoft Teams",
            "Teams",
            "Meeting | Microsoft Teams",
            "Meet now | Microsoft Teams",
            "Reunião | Microsoft Teams",
            "Riunione | Microsoft Teams",
            "Chat | Microsoft Teams",
            "Calendar | Microsoft Teams",
            "Zoom",
            "Zoom Meeting",
            "Zoom Workplace",
            "Google Meet",
            "Meet - abc-defg-hij - Google Chrome",
            "Meet – abc-defg-hij",
            "abc-defg-hij",
            "Untitled",
            "Untitled note",
            "ab",
            "-- | --",
            "https://meet.google.com/abc-defg-hij - Google Chrome",
            "meet.google.com/abc-defg-hij",
            "teams.microsoft.com",
        ] {
            assert_eq!(clean_window_title(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn formats_fallback_titles() {
        assert_eq!(
            fallback_title(Some("Teams"), "pt-BR", at(13, 24)),
            "Teams · seg 30/11 · 13:24"
        );
        assert_eq!(
            fallback_title(Some("Teams"), "en", at(13, 24)),
            "Teams · Mon 11/30 · 1:24 PM"
        );
        assert_eq!(
            fallback_title(Some("Teams"), "it", at(13, 24)),
            "Teams · lun 30/11 · 13:24"
        );
        assert_eq!(
            fallback_title(None, "pt-BR", at(9, 5)),
            "Reunião · seg 30/11 · 09:05"
        );
        assert_eq!(
            fallback_title(Some("  "), "it-IT", at(0, 0)),
            "Riunione · lun 30/11 · 00:00"
        );
        assert_eq!(
            fallback_title(None, "", at(0, 7)),
            "Meeting · Mon 11/30 · 12:07 AM"
        );
        assert_eq!(
            fallback_title(Some("Google Meet"), "de", at(18, 0)),
            "Google Meet · Mon 11/30 · 6:00 PM"
        );
        let saturday = NaiveDate::from_ymd_opt(2026, 12, 5)
            .unwrap()
            .and_hms_opt(8, 30, 0)
            .unwrap();
        assert_eq!(
            fallback_title(Some("Zoom"), "pt", saturday),
            "Zoom · sáb 05/12 · 08:30"
        );
    }

    #[test]
    fn recognizes_fallback_titles() {
        for title in [
            "Teams · seg 30/11 · 13:24",
            "Teams · Mon 11/30 · 1:24 PM",
            "Teams · lun 30/11 · 13:24",
            "Reunião · sáb 05/12 · 08:30",
            "Meeting · Sun 1/3 · 12:07 AM",
            "Google Meet · gio 03/12 · 18:00",
        ] {
            assert!(is_fallback(title), "{title:?}");
        }
        for title in [
            "Quarterly roadmap - design to marketing hand-off",
            "Weekly sync",
            "Teams · seg 30/11",
            "Teams - seg 30/11 - 13:24",
            "Teams · Montag 30/11 · 13:24",
            "Teams · seg 30/11 · 13h24",
            " · seg 30/11 · 13:24",
            "Untitled",
        ] {
            assert!(!is_fallback(title), "{title:?}");
        }
        for lang in ["pt-BR", "en", "it"] {
            for (app, hour) in [(Some("WhatsApp"), 0), (None, 12), (Some("Slack"), 23)] {
                assert!(is_fallback(&fallback_title(app, lang, at(hour, 59))));
            }
        }
    }

    #[test]
    fn untitled_placeholders() {
        for title in [
            "",
            "  ",
            "Untitled",
            "untitled note",
            "Untitled meeting",
            "New note",
        ] {
            assert!(is_untitled(title), "{title:?}");
        }
        for title in [
            "Weekly sync",
            "Teams · seg 30/11 · 13:24",
            "Untitled project kickoff",
        ] {
            assert!(!is_untitled(title), "{title:?}");
        }
    }

    #[test]
    fn picks_the_call_window_and_its_app() {
        let triggers = vec!["com.microsoft.teams2".to_owned()];
        let inspections = vec![
            inspection(
                "us.zoom.xos",
                MeetingPlatform::Zoom,
                false,
                Some("Zoom Workplace"),
            ),
            inspection(
                "com.microsoft.teams2",
                MeetingPlatform::MicrosoftTeams,
                true,
                Some("Quarterly roadmap - design to marketing hand-off | Microsoft Teams"),
            ),
        ];
        assert_eq!(
            meeting_window_title(&inspections, &triggers).as_deref(),
            Some("Quarterly roadmap - design to marketing hand-off")
        );
        assert_eq!(
            meeting_app_name(&inspections, &triggers, &[]).as_deref(),
            Some("Teams")
        );

        // The AX tree is not ready yet: no usable title, the platform still names the app.
        let not_ready = vec![inspection(
            "com.microsoft.teams2",
            MeetingPlatform::MicrosoftTeams,
            true,
            Some("Microsoft Teams"),
        )];
        assert_eq!(meeting_window_title(&not_ready, &triggers), None);
        assert_eq!(
            meeting_app_name(&not_ready, &triggers, &[]).as_deref(),
            Some("Teams")
        );

        // A window that is neither on a call nor the capture's app says nothing.
        let idle = vec![inspection(
            "us.zoom.xos",
            MeetingPlatform::Zoom,
            false,
            Some("Design review"),
        )];
        assert_eq!(meeting_window_title(&idle, &[]), None);
        assert_eq!(meeting_app_name(&idle, &[], &[]), None);
    }

    #[test]
    fn names_the_trigger_app_without_a_window() {
        let mic = vec![MicApp::new("net.whatsapp.WhatsApp", "WhatsApp")];
        assert_eq!(
            meeting_app_name(&[], &["net.whatsapp.WhatsApp".to_owned()], &mic).as_deref(),
            Some("WhatsApp")
        );
        // A browser on the microphone does not tell which meeting service it is.
        assert_eq!(
            meeting_app_name(&[], &["com.google.Chrome".to_owned()], &[]),
            None
        );
    }
}

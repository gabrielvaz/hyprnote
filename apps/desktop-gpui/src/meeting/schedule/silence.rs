//! Unlocked fork: a recording where nobody has spoken for a while (everyone muted, the call
//! over but the note still listening) suggests stopping with the same notification as "Did
//! your meeting end?". It only suggests: Stop stops, ignoring it keeps recording, and it asks
//! again after another quiet stretch.

use std::time::{Duration, Instant};

use anlg_notification_interface::{Notification, NotificationActionVariant};
use desktop_runtime::SessionId;

pub const SETTING: &str = "suggest_stop_when_silent";
pub const QUIET_FOR: Duration = Duration::from_secs(5 * 60);
const PROMPT_SECONDS: u64 = 60;
const PREFIX: &str = "silence-stop:";
const SEPARATOR: &str = ":prompt:";

/// The last suggestion per recording, so the next one waits for another quiet stretch.
#[derive(Default)]
pub struct Silence {
    asked: Option<(SessionId, Instant)>,
}

impl Silence {
    /// Whether to suggest stopping `session`, which has been quiet for `quiet_for`.
    pub fn due(&self, session: &SessionId, quiet_for: Duration, now: Instant) -> bool {
        quiet_for >= QUIET_FOR
            && !self.asked.as_ref().is_some_and(|(asked, at)| {
                asked == session && now.duration_since(*at) < QUIET_FOR
            })
    }

    pub fn asked(&mut self, session: SessionId, now: Instant) {
        self.asked = Some((session, now));
    }

    pub fn reset(&mut self) {
        self.asked = None;
    }
}

pub fn key(session: &SessionId) -> String {
    format!("{PREFIX}{}{SEPARATOR}{}", session.0, uuid::Uuid::new_v4())
}

/// The recording a suggestion's key belongs to.
pub fn parse(key: &str) -> Option<SessionId> {
    let value = key.strip_prefix(PREFIX)?;
    let session = value.rfind(SEPARATOR).map_or(value, |index| &value[..index]);
    (!session.is_empty()).then(|| SessionId(session.into()))
}

pub fn prompt(key: String) -> Notification {
    Notification::builder()
        .key(key)
        .title("Still recording?")
        .message(format!(
            "Nobody has spoken for {} minutes. Stop the recording?",
            QUIET_FOR.as_secs() / 60
        ))
        .timeout(Duration::from_secs(PROMPT_SECONDS))
        .action_label("Stop")
        .action_variant(NotificationActionVariant::Destructive)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_after_a_quiet_stretch_and_again_only_after_another() {
        let session = SessionId("s-1".into());
        let start = Instant::now();
        let mut silence = Silence::default();
        assert!(!silence.due(&session, QUIET_FOR - Duration::from_secs(1), start));
        assert!(silence.due(&session, QUIET_FOR, start));
        silence.asked(session.clone(), start);
        let later = start + Duration::from_secs(60);
        assert!(!silence.due(&session, QUIET_FOR + Duration::from_secs(60), later));
        assert!(silence.due(&SessionId("s-2".into()), QUIET_FOR, later));
        assert!(silence.due(&session, QUIET_FOR * 2, start + QUIET_FOR));
    }

    #[test]
    fn keys_carry_their_recording() {
        let session = SessionId("s-1".into());
        assert_eq!(parse(&key(&session)), Some(session));
        assert_eq!(parse("auto-stop-ended:s-1:prompt:x"), None);
    }
}

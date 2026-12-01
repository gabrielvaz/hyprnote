//! Unlocked fork: each note's Notion delivery status, for the note header's indicator.
//!
//! The last outcome per note (sent with its page URL, or failed with the error) is stored in
//! `app_settings` under `notion_delivery:<session id>`, like `auto_enhance_pending:<id>`, so it
//! survives restarts without touching synced session rows. A send in progress lives only in
//! memory. Automatic deliveries (the Notion starter and workflow steps) and the header's
//! manual "Send to Notion" both report here, and [`NotionDeliveries`] relays every change to
//! open notes.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
};

use desktop_runtime::{Reply, Result, RuntimeHandle, Services, SessionId};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded},
};
use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::mutations::{decode_json_text, failure};

/// The per-note setting key prefix.
pub const SETTING_PREFIX: &str = "notion_delivery:";
const STARTER_ENABLED: &str = "automation_notion_update_enabled";
const STARTER_TARGET: &str = "automation_notion_update_page";
const STARTER_PROCESSED: &str = "automation_notion_update_processed";
const PENDING_SUMMARY_PREFIX: &str = "auto_enhance_pending:";

pub fn setting_id(session: &str) -> String {
    format!("{SETTING_PREFIX}{session}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Sent,
    Failed,
}

/// A note's last finished Notion delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub status: Status,
    /// The page created by the last successful send; a later failure keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// When this outcome was recorded, RFC 3339 UTC.
    pub at: String,
    /// When the last successful send happened; a later failure keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether the outcome came from the header's manual send.
    #[serde(default)]
    pub manual: bool,
}

impl Delivery {
    /// The record after a send finished, given the note's previous record.
    pub fn after(
        previous: Option<&Delivery>,
        outcome: std::result::Result<String, String>,
        at: String,
        manual: bool,
    ) -> Self {
        match outcome {
            Ok(url) => Self {
                status: Status::Sent,
                url: Some(url),
                sent_at: Some(at.clone()),
                at,
                error: None,
                manual,
            },
            Err(error) => Self {
                status: Status::Failed,
                url: previous.and_then(|record| record.url.clone()),
                sent_at: previous.and_then(|record| record.sent_at.clone()),
                at,
                error: Some(error),
                manual,
            },
        }
    }

    /// Reads a stored `value_json`, plain or string-encoded JSON.
    pub fn parse(value_json: &str) -> Option<Self> {
        serde_json::from_value(decode_json_text(value_json).ok()?).ok()
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "null".into())
    }
}

/// Whether and where the Notion automation can deliver.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// A Notion integration token is saved.
    pub token: bool,
    /// The direct Notion target (`page:<id>` or `database:<id>`) a manual send uses.
    pub target: Option<String>,
    /// An enabled automation delivers notes to Notion on its own.
    pub automatic: bool,
}

impl Config {
    pub fn configured(&self) -> bool {
        self.token && self.target.is_some()
    }

    /// Reads the Notion starter and workflow settings from `app_settings` rows
    /// (`id`, `value_json`). The starter's target wins over a workflow's.
    pub fn from_settings(rows: &[Value], token: bool) -> Self {
        let setting = |key: &str| {
            rows.iter()
                .find(|row| row["id"] == key)
                .and_then(|row| decode_json_text(row["value_json"].as_str()?).ok())
                .unwrap_or(Value::Null)
        };
        let direct = |target: &Value| {
            target["id"]
                .as_str()
                .filter(|id| id.starts_with("page:") || id.starts_with("database:"))
                .map(str::to_owned)
        };
        let starter_target = direct(&setting(STARTER_TARGET));
        let starter_on = setting(STARTER_ENABLED) == true && starter_target.is_some();
        let workflows = setting("automation_workflows");
        let mut workflow_target = None;
        let mut workflow_on = false;
        for workflow in workflows.as_array().into_iter().flatten() {
            for step in workflow["steps"].as_array().into_iter().flatten() {
                if step["type"] != "notion_update" {
                    continue;
                }
                if let Some(target) = direct(&step["target"]) {
                    workflow_on |= workflow["enabled"] == true;
                    workflow_target.get_or_insert(target);
                }
            }
        }
        Self {
            token,
            target: starter_target.or(workflow_target),
            automatic: starter_on || workflow_on,
        }
    }
}

/// What the note header's Notion indicator shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Indicator {
    /// Never sent: a muted icon offering "Send to Notion".
    NotSent,
    /// An automation will send the note once its summary is ready.
    Waiting,
    Sending,
    /// Sent at `at`; clicking opens `url`.
    Sent {
        url: Option<String>,
        at: String,
    },
    Failed {
        error: String,
    },
}

/// The indicator for a note, or `None` when Notion is not set up and the indicator hides.
pub fn indicator(
    config: &Config,
    record: Option<&Delivery>,
    sending: bool,
    summary_pending: bool,
) -> Option<Indicator> {
    if !config.configured() {
        return None;
    }
    Some(if sending {
        Indicator::Sending
    } else {
        match record {
            Some(record) if record.status == Status::Sent => Indicator::Sent {
                url: record.url.clone(),
                at: record.at.clone(),
            },
            Some(record) => Indicator::Failed {
                error: record
                    .error
                    .clone()
                    .unwrap_or_else(|| "The Notion delivery failed".into()),
            },
            None if config.automatic && summary_pending => Indicator::Waiting,
            None => Indicator::NotSent,
        }
    })
}

/// A delivery change, sent from service jobs to the GPUI side.
#[derive(Clone, Debug)]
enum Update {
    Sending(String),
    Finished(String, Option<Delivery>),
}

fn channel() -> &'static (
    UnboundedSender<Update>,
    Mutex<Option<UnboundedReceiver<Update>>>,
) {
    static CHANNEL: OnceLock<(
        UnboundedSender<Update>,
        Mutex<Option<UnboundedReceiver<Update>>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (sender, receiver) = unbounded();
        (sender, Mutex::new(Some(receiver)))
    })
}

fn publish(update: Update) {
    let _ = channel().0.unbounded_send(update);
}

/// Marks the note's send as started.
pub fn sending(session: &str) {
    publish(Update::Sending(session.to_owned()));
}

/// Records a finished send: stores the new record and tells open notes. A storage failure is
/// logged and still shown, so it never changes the automation's own result.
pub async fn record(
    database: &Services,
    session: &str,
    outcome: std::result::Result<String, String>,
    manual: bool,
) -> Option<Delivery> {
    let key = setting_id(session);
    let stored = async {
        database
            .submit(move |services| async move {
                let rows = services
                    .executor
                    .execute(
                        "SELECT value_json FROM app_settings WHERE id=?".into(),
                        vec![json!(key)],
                    )
                    .await
                    .map_err(failure)?;
                let previous = rows
                    .first()
                    .and_then(|row| Delivery::parse(row["value_json"].as_str()?));
                let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let delivery = Delivery::after(previous.as_ref(), outcome, at, manual);
                super::mutations::transaction(
                    &services.executor,
                    vec![super::mutations::statement(
                        format!(
                            "INSERT INTO app_settings(id,value_json) VALUES (?,?) ON CONFLICT(id) DO UPDATE SET value_json=excluded.value_json,updated_at={}",
                            super::mutations::NOW
                        ),
                        vec![json!(key), json!(delivery.encode())],
                        Some(1),
                    )],
                )
                .await?;
                Ok(delivery)
            })?
            .receive()
            .await
    }
    .await;
    let delivery = match stored {
        Ok(delivery) => Some(delivery),
        Err(error) => {
            tracing::warn!(%error, "could not store the Notion delivery status");
            None
        }
    };
    publish(Update::Finished(session.to_owned(), delivery.clone()));
    delivery
}

/// What a note needs to show its indicator.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub config: Config,
    pub record: Option<Delivery>,
    /// An automatic summary is queued for the note (`auto_enhance_pending:<id>`).
    pub summary_pending: bool,
}

/// Loads the Notion setup and the note's stored status.
pub fn load(runtime: &RuntimeHandle, session: SessionId) -> Result<Reply<Snapshot>> {
    runtime.service(move |database| async move {
        let mut snapshot: Snapshot = database
            .submit(move |services| async move {
                let rows = services
                    .executor
                    .execute(
                        "SELECT id, value_json FROM app_settings WHERE id IN (?,?,'automation_workflows',?,?)"
                            .into(),
                        vec![
                            json!(STARTER_ENABLED),
                            json!(STARTER_TARGET),
                            json!(setting_id(&session.0)),
                            json!(format!("{PENDING_SUMMARY_PREFIX}{}", session.0)),
                        ],
                    )
                    .await
                    .map_err(failure)?;
                let key = setting_id(&session.0);
                let pending = format!("{PENDING_SUMMARY_PREFIX}{}", session.0);
                Ok(Snapshot {
                    config: Config::from_settings(&rows, false),
                    record: rows
                        .iter()
                        .find(|row| row["id"] == key.as_str())
                        .and_then(|row| Delivery::parse(row["value_json"].as_str()?)),
                    summary_pending: rows.iter().any(|row| row["id"] == pending.as_str()),
                })
            })?
            .receive()
            .await?;
        // The Keychain is read only once a Notion target is chosen, so notes of people who
        // never set up Notion (and tests) never touch it.
        if snapshot.config.target.is_some() {
            snapshot.config.token = super::notion_direct::has_token().await.unwrap_or(false);
        }
        Ok(snapshot)
    })
}

/// The header's "Send to Notion": creates a new page now, even when an automation already
/// delivered the note, and records it. The note is also marked delivered for the Notion
/// starter, so a summary finishing later does not send a second page on its own. Returns the
/// page URL, or the error prefixed with [`super::automation_runner::NOTION_ERROR`].
pub fn send_now(runtime: &RuntimeHandle, session: SessionId) -> Result<Reply<String>> {
    runtime.service(move |database| async move {
        let _guard = super::automation_runner::RunGuard::acquire("notion_update", &session)
            .map_err(|_| failure("A Notion delivery is already running for this note"))?;
        let id = session.0.to_string();
        sending(&id);
        let result = async {
            let (config, export) = {
                let session = session.clone();
                database
                    .submit(move |services| async move {
                        let rows = services
                            .executor
                            .execute(
                                "SELECT id, value_json FROM app_settings WHERE id IN (?,?,'automation_workflows')"
                                    .into(),
                                vec![json!(STARTER_ENABLED), json!(STARTER_TARGET)],
                            )
                            .await
                            .map_err(failure)?;
                        let export = anlg_agent_access::get_meeting_export(
                            services.db.pool(),
                            session.0.to_string(),
                        )
                        .await
                        .map_err(failure)?;
                        Ok((Config::from_settings(&rows, true), export))
                    })?
                    .receive()
                    .await?
            };
            let target = config
                .target
                .ok_or_else(|| failure("Choose a Notion page or database in Automations"))?;
            super::notion_direct::prepare(&target).await?;
            let extras = super::notion_memos::load(&database, &id).await;
            super::notion_direct::deliver(&target, &export, &extras).await
        }
        .await;
        record(
            &database,
            &id,
            result.as_ref().map(Clone::clone).map_err(ToString::to_string),
            true,
        )
        .await;
        match result {
            Ok(url) => {
                let _ = mark_starter_delivered(&database, session).await;
                Ok(url)
            }
            Err(error) => Err(failure(format!(
                "{}{error}",
                super::automation_runner::NOTION_ERROR
            ))),
        }
    })
}

/// Adds the note to the Notion starter's delivered list, if it is not there yet.
async fn mark_starter_delivered(database: &Services, session: SessionId) -> Result<()> {
    database
        .submit(move |services| async move {
            let rows = services
                .executor
                .execute(
                    "SELECT value_json FROM app_settings WHERE id=?".into(),
                    vec![json!(STARTER_PROCESSED)],
                )
                .await
                .map_err(failure)?;
            let mut seen = rows
                .first()
                .and_then(|row| decode_json_text(row["value_json"].as_str()?).ok())
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default();
            if seen.iter().any(|id| id.as_str() == Some(&session.0)) {
                return Ok(());
            }
            seen.push(json!(session.0));
            if seen.len() > 50 {
                seen.drain(..seen.len() - 50);
            }
            super::automations::set_settings(
                &services.executor,
                vec![(STARTER_PROCESSED, json!(Value::Array(seen).to_string()))],
            )
            .await
        })?
        .receive()
        .await
}

/// The app's Notion delivery state: the setup, the notes' loaded records and the sends in
/// progress. Open notes observe it.
#[derive(Default)]
pub struct NotionDeliveries {
    pub config: Option<Config>,
    records: HashMap<String, Delivery>,
    sending: HashSet<String>,
    _listen: Option<Task<()>>,
}

struct NotionDeliveriesGlobal(Entity<NotionDeliveries>);

impl Global for NotionDeliveriesGlobal {}

impl NotionDeliveries {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<NotionDeliveriesGlobal>() {
            return global.0.clone();
        }
        let entity = cx.new(|cx: &mut Context<Self>| {
            let receiver = channel().1.lock().ok().and_then(|mut slot| slot.take());
            Self {
                _listen: receiver.map(|mut receiver| {
                    cx.spawn(async move |this, cx| {
                        while let Some(update) = receiver.next().await {
                            if this
                                .update(cx, |this, cx| {
                                    this.apply(update);
                                    cx.notify();
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                }),
                ..Self::default()
            }
        });
        cx.set_global(NotionDeliveriesGlobal(entity.clone()));
        entity
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Sending(session) => {
                self.sending.insert(session);
            }
            Update::Finished(session, delivery) => {
                self.sending.remove(&session);
                if let Some(delivery) = delivery {
                    self.records.insert(session, delivery);
                }
            }
        }
    }

    /// Takes a note's freshly loaded snapshot; a newer in-memory record wins.
    pub fn loaded(&mut self, session: &str, snapshot: &Snapshot) {
        self.config = Some(snapshot.config.clone());
        if let Some(record) = &snapshot.record {
            let newer = self
                .records
                .get(session)
                .is_some_and(|current| current.at > record.at);
            if !newer {
                self.records.insert(session.to_owned(), record.clone());
            }
        }
    }

    pub fn record(&self, session: &str) -> Option<&Delivery> {
        self.records.get(session)
    }

    pub fn is_sending(&self, session: &str) -> bool {
        self.sending.contains(session)
    }

    pub fn indicator(&self, session: &str, summary_pending: bool) -> Option<Indicator> {
        indicator(
            self.config.as_ref()?,
            self.record(session),
            self.is_sending(session),
            summary_pending,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            token: true,
            target: Some("database:abc".into()),
            automatic: true,
        }
    }

    #[test]
    fn records_round_trip_and_read_string_encoded_json() {
        let sent = Delivery::after(
            None,
            Ok("https://app.notion.com/p/Page-1".into()),
            "2026-11-30T19:49:23.998Z".into(),
            false,
        );
        assert_eq!(Delivery::parse(&sent.encode()), Some(sent.clone()));
        assert_eq!(
            Delivery::parse(&json!(sent.encode()).to_string()),
            Some(sent.clone())
        );
        let stored: Value = serde_json::from_str(&sent.encode()).unwrap();
        assert_eq!(stored["status"], "sent");
        assert!(stored.get("error").is_none());
        assert_eq!(Delivery::parse("not json"), None);
        assert_eq!(Delivery::parse(r#"{"status":"lost","at":"x"}"#), None);
    }

    #[test]
    fn a_failure_keeps_the_last_page_and_a_success_clears_the_error() {
        let sent = Delivery::after(None, Ok("https://notion.so/a".into()), "t1".into(), false);
        let failed = Delivery::after(
            Some(&sent),
            Err("Notion rejected this token".into()),
            "t2".into(),
            true,
        );
        assert_eq!(failed.status, Status::Failed);
        assert_eq!(failed.url.as_deref(), Some("https://notion.so/a"));
        assert_eq!(failed.sent_at.as_deref(), Some("t1"));
        assert_eq!(failed.error.as_deref(), Some("Notion rejected this token"));
        assert!(failed.manual);
        let resent = Delivery::after(
            Some(&failed),
            Ok("https://notion.so/b".into()),
            "t3".into(),
            true,
        );
        assert_eq!(resent.status, Status::Sent);
        assert_eq!(resent.url.as_deref(), Some("https://notion.so/b"));
        assert_eq!(resent.error, None);
    }

    #[test]
    fn indicator_states() {
        let config = config();
        assert_eq!(
            indicator(&config, None, false, false),
            Some(Indicator::NotSent)
        );
        assert_eq!(
            indicator(&config, None, false, true),
            Some(Indicator::Waiting)
        );
        let manual_only = Config {
            automatic: false,
            ..config.clone()
        };
        assert_eq!(
            indicator(&manual_only, None, false, true),
            Some(Indicator::NotSent)
        );
        assert_eq!(
            indicator(&config, None, true, true),
            Some(Indicator::Sending)
        );
        let sent = Delivery::after(None, Ok("https://notion.so/a".into()), "t1".into(), false);
        assert_eq!(
            indicator(&config, Some(&sent), false, true),
            Some(Indicator::Sent {
                url: Some("https://notion.so/a".into()),
                at: "t1".into()
            })
        );
        assert_eq!(
            indicator(&config, Some(&sent), true, false),
            Some(Indicator::Sending)
        );
        let failed = Delivery::after(Some(&sent), Err("Timed out".into()), "t2".into(), false);
        assert_eq!(
            indicator(&config, Some(&failed), false, false),
            Some(Indicator::Failed {
                error: "Timed out".into()
            })
        );
        for hidden in [
            Config {
                token: false,
                ..config.clone()
            },
            Config {
                target: None,
                ..config.clone()
            },
        ] {
            assert_eq!(indicator(&hidden, Some(&sent), true, true), None);
        }
    }

    #[test]
    fn config_reads_the_starter_and_workflows() {
        let row = |id: &str, value: Value| json!({"id": id, "value_json": value.to_string()});
        let starter = [
            row(STARTER_ENABLED, json!(true)),
            row(
                STARTER_TARGET,
                json!(json!({"id": "database:abc", "name": "Meetings · Database"}).to_string()),
            ),
        ];
        assert_eq!(Config::from_settings(&starter, true), config());
        let disabled = [row(STARTER_ENABLED, json!(false)), starter[1].clone()];
        assert_eq!(
            Config::from_settings(&disabled, true),
            Config {
                automatic: false,
                ..config()
            }
        );
        // A hosted-step target (no kind prefix) is not a direct Notion target.
        let hosted = [
            row(STARTER_ENABLED, json!(true)),
            row(
                STARTER_TARGET,
                json!(json!({"id": "abc", "name": "Page"}).to_string()),
            ),
        ];
        assert!(!Config::from_settings(&hosted, true).configured());
        let workflows = [row(
            "automation_workflows",
            json!([
                {"id": "w", "enabled": true, "steps": [
                    {"type": "slack_recap", "target": {"id": "c", "name": "general"}},
                    {"type": "notion_update", "target": {"id": "page:p1", "name": "Notes · Page"}}
                ]}
            ]),
        )];
        assert_eq!(
            Config::from_settings(&workflows, true),
            Config {
                token: true,
                target: Some("page:p1".into()),
                automatic: true
            }
        );
        assert!(!Config::from_settings(&workflows, false).configured());
    }

    #[test]
    fn deliveries_track_sends_and_prefer_newer_records() {
        let mut deliveries = NotionDeliveries::default();
        let snapshot = Snapshot {
            config: config(),
            record: None,
            summary_pending: false,
        };
        deliveries.loaded("s", &snapshot);
        assert_eq!(deliveries.indicator("s", false), Some(Indicator::NotSent));
        deliveries.apply(Update::Sending("s".into()));
        assert_eq!(deliveries.indicator("s", false), Some(Indicator::Sending));
        let sent = Delivery::after(
            None,
            Ok("https://notion.so/a".into()),
            "2026-11-30T20:00:00.000Z".into(),
            true,
        );
        deliveries.apply(Update::Finished("s".into(), Some(sent.clone())));
        assert!(matches!(
            deliveries.indicator("s", false),
            Some(Indicator::Sent { .. })
        ));
        // A slower load with an older stored record does not undo the newer send.
        let older = Delivery::after(
            None,
            Err("x".into()),
            "2026-11-30T19:00:00.000Z".into(),
            false,
        );
        deliveries.loaded(
            "s",
            &Snapshot {
                record: Some(older),
                ..snapshot
            },
        );
        assert_eq!(deliveries.record("s"), Some(&sent));
        // A send whose status could not be stored still ends.
        deliveries.apply(Update::Sending("t".into()));
        deliveries.apply(Update::Finished("t".into(), None));
        assert!(!deliveries.is_sending("t"));
    }
}

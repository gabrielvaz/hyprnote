//! Unlocked fork: the contact that is "me", the person using this library.
//!
//! The chosen contact's id is stored in the `self_contact_id` app setting. On startup
//! [`ensure`] makes sure one exists: a stored choice that still exists wins, then shipping's
//! own self record (the human whose id is the library owner's), then the one contact named
//! like the "Your name" setting, else a new "Me" contact (named from "Your name" when set).
//!
//! The contact's name is the source of truth for the user's name; the `user_display_name`
//! setting mirrors it, and an edit on either side updates the other. Calls attribute the
//! microphone's speech to this contact, recorded meetings list it as a participant, and the
//! meeting app's active speakers never name a remote voice after it.

use desktop_runtime::{Result, RuntimeHandle, ServiceError, Services, SessionId};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

pub const SELF_CONTACT_KEY: &str = "self_contact_id";
pub const USER_NAME_KEY: &str = "user_display_name";
/// `metadata_json.source` of a contact created here, so an unused placeholder can be cleaned up
/// when the user picks someone else.
const PLACEHOLDER_SOURCE: &str = "anarlog_self";
const PARTICIPANT_SOURCE: &str = "self";
const DEFAULT_NAME: &str = "Me";

macro_rules! self_id_sql {
    () => {
        "SELECT h.id FROM humans h WHERE h.deleted_at IS NULL AND h.id = (SELECT json_extract(value_json, '$') FROM app_settings WHERE id = 'self_contact_id' AND json_valid(value_json) AND json_type(value_json) = 'text')"
    };
}

macro_rules! self_name_sql {
    () => {
        concat!(
            "COALESCE((SELECT NULLIF(TRIM(h.name), '') FROM humans h WHERE h.deleted_at IS NULL AND h.id = (SELECT json_extract(value_json, '$') FROM app_settings WHERE id = 'self_contact_id' AND json_valid(value_json) AND json_type(value_json) = 'text')), ",
            "(SELECT NULLIF(TRIM(json_extract(value_json, '$')), '') FROM app_settings WHERE id = 'user_display_name' AND json_valid(value_json) AND json_type(value_json) = 'text'))"
        )
    };
}

/// The self contact's id as one `id` column; no row when none is chosen or it was deleted.
/// Usable as a scalar subquery.
pub const SELF_ID_SQL: &str = self_id_sql!();

/// The user's name as one `name` column: the self contact's name, else the "Your name"
/// setting; NULL when neither is set. Usable as a scalar subquery.
pub const SELF_NAME_SQL: &str = concat!("SELECT ", self_name_sql!(), " AS name");

/// The self contact's `id` and the user's `name` (see [`SELF_NAME_SQL`]) in one row.
pub const SELF_SQL: &str = concat!(
    "SELECT (",
    self_id_sql!(),
    ") AS id, ",
    self_name_sql!(),
    " AS name"
);

/// Shipping's `useOwnerUserId`: the local library's owner.
const OWNER_SQL: &str = "SELECT user_id FROM (
    SELECT owner_user_id AS user_id, updated_at, 0 AS source_priority FROM sessions
      WHERE owner_user_id <> '' AND deleted_at IS NULL
    UNION ALL SELECT id AS user_id, updated_at, 1 FROM humans
      WHERE id = owner_user_id AND id <> '' AND deleted_at IS NULL
    UNION ALL SELECT owner_user_id AS user_id, updated_at, 2 FROM chat_groups
      WHERE owner_user_id <> '' AND deleted_at IS NULL
  ) ORDER BY source_priority, updated_at DESC, user_id LIMIT 1";

/// One stored person, as [`choose`] weighs them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub deleted: bool,
}

/// Who is "me", and whether that needs a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The stored choice still exists.
    Keep(String),
    /// An existing contact becomes the stored choice.
    Adopt(String),
    /// A new contact is created and stored.
    Create { id: String, name: String },
}

impl Choice {
    pub fn id(&self) -> &str {
        match self {
            Self::Keep(id) | Self::Adopt(id) | Self::Create { id, .. } => id,
        }
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let a = a.trim();
    !a.is_empty() && a.to_lowercase() == b.trim().to_lowercase()
}

/// Picks the self contact: the stored choice, then shipping's owner record, then the only
/// contact named like "Your name", else a new contact. A new contact takes the owner's id when
/// no row (deleted or not) has it, so shipping's own self lookups find it too.
pub fn choose(
    stored: Option<&str>,
    owner: &str,
    user_name: &str,
    people: &[Person],
    new_id: impl FnOnce() -> String,
) -> Choice {
    let live = |id: &str| {
        people
            .iter()
            .any(|person| person.id == id && !person.deleted)
    };
    if let Some(id) = stored.map(str::trim).filter(|id| !id.is_empty())
        && live(id)
    {
        return Choice::Keep(id.to_owned());
    }
    let owner = owner.trim();
    if !owner.is_empty() && live(owner) {
        return Choice::Adopt(owner.to_owned());
    }
    let named: Vec<&Person> = people
        .iter()
        .filter(|person| !person.deleted && same_name(&person.name, user_name))
        .collect();
    if let [person] = named[..] {
        return Choice::Adopt(person.id.clone());
    }
    let id = if !owner.is_empty() && !people.iter().any(|person| person.id == owner) {
        owner.to_owned()
    } else {
        new_id()
    };
    let name = match user_name.trim() {
        "" => DEFAULT_NAME.to_owned(),
        name => name.to_owned(),
    };
    Choice::Create { id, name }
}

/// How the self contact's name and the "Your name" setting are brought back in line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameSync {
    /// The contact has no name yet: it takes the setting's.
    Contact(String),
    /// The contact's name wins: the setting mirrors it.
    Setting(String),
}

pub fn sync_names(contact: &str, setting: &str) -> Option<NameSync> {
    let (contact, setting) = (contact.trim(), setting.trim());
    if contact.is_empty() {
        return (!setting.is_empty()).then(|| NameSync::Contact(setting.to_owned()));
    }
    (contact != setting).then(|| NameSync::Setting(contact.to_owned()))
}

fn failure(error: impl std::fmt::Display) -> ServiceError {
    ServiceError::Failed(error.to_string().into())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

async fn text_setting(conn: &mut SqliteConnection, key: &str) -> Result<String> {
    let value: Option<Option<String>> = sqlx::query_scalar(
        "SELECT json_extract(value_json, '$') FROM app_settings WHERE id = ? AND json_valid(value_json) AND json_type(value_json) = 'text'",
    )
    .bind(key)
    .fetch_optional(&mut *conn)
    .await
    .map_err(failure)?;
    Ok(value.flatten().unwrap_or_default())
}

async fn write_setting(conn: &mut SqliteConnection, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO app_settings (id, value_json, updated_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(id) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at
         WHERE app_settings.value_json IS NOT excluded.value_json",
    )
    .bind(key)
    .bind(json!(value).to_string())
    .execute(&mut *conn)
    .await
    .map_err(failure)?;
    Ok(())
}

/// The stored self contact's id when that contact still exists.
pub async fn self_id(conn: &mut SqliteConnection) -> Result<Option<String>> {
    sqlx::query_scalar(SELF_ID_SQL)
        .fetch_optional(&mut *conn)
        .await
        .map_err(failure)
}

async fn contact_name(conn: &mut SqliteConnection, id: &str) -> Result<Option<String>> {
    sqlx::query_scalar("SELECT name FROM humans WHERE id = ? AND deleted_at IS NULL")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(failure)
}

/// Brings the self contact's name and the "Your name" setting back in line.
async fn sync(conn: &mut SqliteConnection, id: &str, now: &str) -> Result<()> {
    let Some(name) = contact_name(conn, id).await? else {
        return Ok(());
    };
    let setting = text_setting(conn, USER_NAME_KEY).await?;
    match sync_names(&name, &setting) {
        Some(NameSync::Contact(name)) => {
            anlg_db_app::update_contact_fields(conn, "humans", &[("name = ?", name)], now, id)
                .await
                .map_err(failure)?;
        }
        Some(NameSync::Setting(name)) => write_setting(conn, USER_NAME_KEY, &name).await?,
        None => {}
    }
    Ok(())
}

/// Makes sure a self contact exists and its name agrees with "Your name"; returns its id.
pub async fn ensure(pool: &SqlitePool) -> Result<String> {
    let now = now();
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await.map_err(failure)?;
    let result = async {
        let conn = &mut *transaction;
        let stored = text_setting(conn, SELF_CONTACT_KEY).await?;
        let user_name = text_setting(conn, USER_NAME_KEY).await?;
        let owner: Option<String> = sqlx::query_scalar(OWNER_SQL)
            .fetch_optional(&mut *conn)
            .await
            .map_err(failure)?;
        let owner = owner
            .map(|owner| owner.trim().to_owned())
            .filter(|owner| !owner.is_empty())
            .unwrap_or_else(|| anlg_db_app::DEFAULT_USER_ID.to_owned());
        let rows: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT id, name, deleted_at IS NOT NULL FROM humans
             WHERE id IN (?1, ?2) OR (deleted_at IS NULL AND ?3 <> '' AND lower(trim(name)) = lower(trim(?3)))",
        )
        .bind(&stored)
        .bind(&owner)
        .bind(&user_name)
        .fetch_all(&mut *conn)
        .await
        .map_err(failure)?;
        let people: Vec<Person> = rows
            .into_iter()
            .map(|(id, name, deleted)| Person { id, name, deleted })
            .collect();
        let choice = choose(Some(&stored), &owner, &user_name, &people, || {
            uuid::Uuid::new_v4().to_string()
        });
        if let Choice::Create { id, name } = &choice {
            anlg_db_app::create_human(conn, id, &owner, name, "", &now)
                .await
                .map_err(failure)?;
            sqlx::query("UPDATE humans SET metadata_json = json_set(CASE WHEN json_valid(metadata_json) THEN metadata_json ELSE '{}' END, '$.source', ?) WHERE id = ?")
                .bind(PLACEHOLDER_SOURCE)
                .bind(id)
                .execute(&mut *conn)
                .await
                .map_err(failure)?;
        }
        if !matches!(choice, Choice::Keep(_)) {
            write_setting(conn, SELF_CONTACT_KEY, choice.id()).await?;
        }
        sync(conn, choice.id(), &now).await?;
        Ok(choice.id().to_owned())
    }
    .await;
    match result {
        Ok(id) => {
            transaction.commit().await.map_err(failure)?;
            Ok(id)
        }
        Err(error) => {
            let _ = transaction.rollback().await;
            Err(error)
        }
    }
}

/// Runs [`ensure`] once the runtime is ready.
pub fn install(runtime: &RuntimeHandle, cx: &mut gpui::App) {
    let runtime = runtime.clone();
    cx.spawn(async move |_| {
        let mut state = runtime.state();
        loop {
            match &*state.borrow_and_update() {
                desktop_runtime::RuntimeState::Ready => break,
                desktop_runtime::RuntimeState::Starting => {}
                _ => return,
            }
            if state.changed().await.is_err() {
                return;
            }
        }
        let reply = runtime.submit(|services| async move { ensure(services.db.pool()).await });
        match async { reply?.receive().await }.await {
            Ok(id) => tracing::debug!(%id, "self contact ready"),
            Err(error) => tracing::warn!(%error, "the self contact could not be prepared"),
        }
    })
    .detach();
}

/// "This is me": `id` becomes the self contact. The previous one is removed when it was an
/// untouched placeholder made by [`ensure`].
pub async fn set_self(conn: &mut SqliteConnection, id: &str, now: &str) -> Result<()> {
    if contact_name(conn, id).await?.is_none() {
        return Err(failure("That contact no longer exists"));
    }
    let previous = self_id(conn).await?;
    write_setting(conn, SELF_CONTACT_KEY, id).await?;
    if let Some(previous) = previous.filter(|previous| previous != id) {
        sqlx::query(
            "UPDATE humans SET deleted_at = ?1, updated_at = ?1
             WHERE id = ?2 AND deleted_at IS NULL
               AND json_valid(metadata_json) AND json_extract(metadata_json, '$.source') = ?3
               AND email = '' AND phone = '' AND job_title = '' AND linkedin_username = '' AND memo = ''
               AND NOT EXISTS (SELECT 1 FROM session_participants p WHERE p.human_id = humans.id AND p.deleted_at IS NULL)",
        )
        .bind(now)
        .bind(&previous)
        .bind(PLACEHOLDER_SOURCE)
        .execute(&mut *conn)
        .await
        .map_err(failure)?;
    }
    // The new self contact's name wins; a nameless one takes "Your name".
    sync(conn, id, now).await
}

/// After `id`'s name was edited: the "Your name" setting follows the self contact's name.
pub async fn mirror_name(conn: &mut SqliteConnection, id: &str, name: &str) -> Result<()> {
    if self_id(conn).await?.as_deref() == Some(id) {
        write_setting(conn, USER_NAME_KEY, name.trim()).await?;
    }
    Ok(())
}

/// After "Your name" was edited in Settings: the self contact takes the new name.
pub fn rename(runtime: &RuntimeHandle, name: String) -> Result<desktop_runtime::Reply<()>> {
    runtime.submit(move |services| async move {
        let mut conn = services.db.pool().acquire().await.map_err(failure)?;
        let Some(id) = self_id(&mut conn).await? else {
            return Ok(());
        };
        if contact_name(&mut conn, &id)
            .await?
            .as_deref()
            .map(str::trim)
            == Some(name.trim())
        {
            return Ok(());
        }
        anlg_db_app::update_contact_fields(
            &mut conn,
            "humans",
            &[("name = ?", name.trim().to_owned())],
            &now(),
            &id,
        )
        .await
        .map_err(failure)?;
        Ok(())
    })
}

/// The statement that lists the self contact among `session`'s participants, unless it is
/// already there or the user removed it.
pub fn participant_statement(session: &SessionId) -> anlg_db_execute::TransactionStatement {
    crate::meeting::store::statement(
        &format!(
            "INSERT INTO session_participants (id, workspace_id, owner_user_id, session_id, human_id, display_name, source)
             SELECT ?, s.workspace_id, s.owner_user_id, s.id, h.id, h.name, ?
             FROM sessions s JOIN humans h ON h.id = ({SELF_ID_SQL}) AND h.deleted_at IS NULL
             WHERE s.id = ? AND s.deleted_at IS NULL
               AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?)))
               AND NOT EXISTS (SELECT 1 FROM session_participants p WHERE p.session_id = s.id AND p.human_id = h.id AND (p.deleted_at IS NULL OR p.source = ?))"
        ),
        vec![
            json!(uuid::Uuid::new_v4().to_string()),
            json!(PARTICIPANT_SOURCE),
            json!(session),
            crate::meeting::access::param(),
            json!(PARTICIPANT_SOURCE),
        ],
        None,
    )
}

/// Lists the self contact among a recorded meeting's participants.
pub async fn add_participant(services: &Services, session: &SessionId) -> Result<()> {
    services
        .executor
        .execute_transaction(vec![participant_statement(session)])
        .await
        .map(|_| ())
        .map_err(failure)
}

/// The self contact's id from rows of a query that selected [`SELF_ID_SQL`] as `column`.
pub fn row_id(row: Option<&Value>, column: &str) -> Option<String> {
    row.and_then(|row| row[column].as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use desktop_runtime::Profile;

    use super::*;

    fn person(id: &str, name: &str) -> Person {
        Person {
            id: id.into(),
            name: name.into(),
            deleted: false,
        }
    }

    fn new_id() -> String {
        "new".into()
    }

    #[test]
    fn a_stored_choice_that_still_exists_is_kept() {
        let people = [person("owner", "Owner"), person("alex", "Alex")];
        assert_eq!(
            choose(Some("alex"), "owner", "", &people, new_id),
            Choice::Keep("alex".into())
        );
    }

    #[test]
    fn a_deleted_choice_falls_back_to_the_owner_record() {
        let mut gone = person("alex", "Alex");
        gone.deleted = true;
        let people = [gone, person("owner", "")];
        assert_eq!(
            choose(Some("alex"), "owner", "Alex", &people, new_id),
            Choice::Adopt("owner".into())
        );
    }

    #[test]
    fn the_only_contact_named_like_your_name_is_adopted() {
        let people = [person("a", "Alex Rivera"), person("b", "Jamie")];
        assert_eq!(
            choose(None, "owner", " alex rivera ", &people, new_id),
            Choice::Adopt("a".into())
        );
        // Two people of that name are ambiguous: a new contact is made instead.
        let twins = [person("a", "Alex"), person("b", "alex")];
        assert_eq!(
            choose(None, "owner", "Alex", &twins, new_id),
            Choice::Create {
                id: "owner".into(),
                name: "Alex".into()
            }
        );
    }

    #[test]
    fn a_new_contact_is_named_me_and_takes_the_owner_id_when_free() {
        assert_eq!(
            choose(None, "owner", "  ", &[], new_id),
            Choice::Create {
                id: "owner".into(),
                name: "Me".into()
            }
        );
        let mut deleted_owner = person("owner", "Old");
        deleted_owner.deleted = true;
        assert_eq!(
            choose(None, "owner", "", &[deleted_owner], new_id),
            Choice::Create {
                id: "new".into(),
                name: "Me".into()
            }
        );
    }

    #[test]
    fn the_contacts_name_wins_and_an_empty_one_takes_the_setting() {
        assert_eq!(sync_names("Alex", "Alex"), None);
        assert_eq!(
            sync_names("Alex Rivera", "Alex"),
            Some(NameSync::Setting("Alex Rivera".into()))
        );
        assert_eq!(
            sync_names(" ", "Alex"),
            Some(NameSync::Contact("Alex".into()))
        );
        assert_eq!(sync_names("", ""), None);
    }

    async fn start() -> (tempfile::TempDir, RuntimeHandle) {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(Profile {
            database: directory.path().join("me.sqlite"),
        })
        .unwrap();
        ready.receive().await.unwrap();
        (directory, runtime)
    }

    async fn rows(runtime: &RuntimeHandle, sql: &str) -> Vec<Value> {
        let sql = sql.to_owned();
        runtime
            .submit(move |services| async move {
                services
                    .executor
                    .execute(sql, vec![])
                    .await
                    .map_err(failure)
            })
            .unwrap()
            .receive()
            .await
            .unwrap()
    }

    async fn ensure_now(runtime: &RuntimeHandle) -> String {
        runtime
            .submit(|services| async move { ensure(services.db.pool()).await })
            .unwrap()
            .receive()
            .await
            .unwrap()
    }

    async fn set(runtime: &RuntimeHandle, id: &'static str) {
        runtime
            .submit(move |services| async move {
                let mut conn = services.db.pool().acquire().await.map_err(failure)?;
                set_self(&mut conn, id, &now()).await
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn startup_creates_me_then_this_is_me_switches_and_names_follow() {
        let (_directory, runtime) = start().await;
        rows(
            &runtime,
            "INSERT INTO sessions (id, owner_user_id, title) VALUES ('s', 'owner', 'Call');
             INSERT INTO humans (id, owner_user_id, name) VALUES ('ana', 'owner', 'Ana Lima')",
        )
        .await;

        let me = ensure_now(&runtime).await;
        assert_eq!(me, "owner");
        let stored = rows(&runtime, SELF_SQL).await;
        assert_eq!(stored[0]["id"], "owner");
        assert_eq!(stored[0]["name"], "Me");
        // Running again changes nothing.
        assert_eq!(ensure_now(&runtime).await, "owner");
        assert_eq!(
            rows(&runtime, "SELECT COUNT(*) AS n FROM humans").await[0]["n"],
            2
        );

        // Choosing Ana removes the untouched "Me" placeholder; her name becomes "Your name".
        set(&runtime, "ana").await;
        let stored = rows(&runtime, SELF_SQL).await;
        assert_eq!(stored[0]["id"], "ana");
        assert_eq!(stored[0]["name"], "Ana Lima");
        assert_eq!(
            rows(&runtime, "SELECT json_extract(value_json, '$') AS v FROM app_settings WHERE id = 'user_display_name'").await[0]["v"],
            "Ana Lima"
        );
        assert!(
            rows(&runtime, "SELECT deleted_at FROM humans WHERE id = 'owner'").await[0]["deleted_at"]
                .is_string()
        );

        // Renaming the contact from Settings, and the setting following a contact edit.
        rename(&runtime, "Ana L.".into())
            .unwrap()
            .receive()
            .await
            .unwrap();
        assert_eq!(rows(&runtime, SELF_NAME_SQL).await[0]["name"], "Ana L.");
        runtime
            .submit(|services| async move {
                let mut conn = services.db.pool().acquire().await.map_err(failure)?;
                mirror_name(&mut conn, "ana", "Ana Maria").await?;
                mirror_name(&mut conn, "someone-else", "Nope").await
            })
            .unwrap()
            .receive()
            .await
            .unwrap();
        assert_eq!(
            rows(&runtime, "SELECT json_extract(value_json, '$') AS v FROM app_settings WHERE id = 'user_display_name'").await[0]["v"],
            "Ana Maria"
        );

        // Recorded meetings list the self contact once.
        for _ in 0..2 {
            runtime
                .submit(|services| async move {
                    add_participant(&services, &SessionId("s".into())).await
                })
                .unwrap()
                .receive()
                .await
                .unwrap();
        }
        let participants = rows(
            &runtime,
            "SELECT human_id, source FROM session_participants WHERE session_id = 's' AND deleted_at IS NULL",
        )
        .await;
        assert_eq!(participants.len(), 1);
        assert_eq!(participants[0]["human_id"], "ana");
        assert_eq!(participants[0]["source"], "self");

        // A deleted self contact is replaced on the next start.
        rows(
            &runtime,
            "UPDATE humans SET deleted_at = 'now' WHERE id = 'ana'",
        )
        .await;
        let replacement = ensure_now(&runtime).await;
        assert_ne!(replacement, "ana");
        assert_ne!(replacement, "owner");
        assert_eq!(rows(&runtime, SELF_SQL).await[0]["name"], "Ana Maria");

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn startup_adopts_the_contact_named_like_your_name() {
        let (_directory, runtime) = start().await;
        rows(
            &runtime,
            "INSERT INTO app_settings (id, value_json) VALUES ('user_display_name', '\"Alex Rivera\"');
             INSERT INTO humans (id, owner_user_id, name) VALUES ('g', 'workspace', 'Alex Rivera'), ('f', 'workspace', 'Jamie')",
        )
        .await;
        assert_eq!(ensure_now(&runtime).await, "g");
        assert_eq!(
            rows(&runtime, "SELECT COUNT(*) AS n FROM humans").await[0]["n"],
            2
        );
        runtime.shutdown().await.unwrap();
    }
}

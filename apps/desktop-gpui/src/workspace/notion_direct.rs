//! Unlocked fork: the Notion automation step talks to Notion's public API directly with the
//! user's own internal integration token, instead of going through Anarlog's servers.
//!
//! Each run creates one Notion page per meeting, under the chosen page or in the chosen
//! database, with the meeting's summary, action items, memo (with its pasted images), shared
//! screens and full transcript. Images go up through Notion's File Upload API. The token
//! lives in the macOS Keychain.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use anlg_agent_access::MeetingExport;
use desktop_runtime::Result;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};

use super::{
    automation_runner::Choice,
    mutations::failure,
    notion_memos::{self, Extras, LocalImage},
};

const API: &str = "https://api.notion.com/v1";
const VERSION: &str = "2022-06-28";
const KEYCHAIN_SERVICE: &str = "com.anarlog.unlocked";
const KEYCHAIN_ACCOUNT: &str = "notion-integration-token";
/// Notion accepts at most 100 blocks per request and 2,000 characters per text object.
pub(super) const BLOCKS_PER_REQUEST: usize = 100;
pub(super) const TEXT_LIMIT: usize = 2000;
pub(super) const RICH_TEXT_PER_BLOCK: usize = 100;
/// Notion's single-part file uploads take files up to 20 MB.
const UPLOAD_LIMIT: u64 = 20 * 1024 * 1024;
/// Target ids carry their kind, so a run knows whether to create a child page or a database row.
const PAGE_PREFIX: &str = "page:";
const DATABASE_PREFIX: &str = "database:";

/// Whether a Notion token is saved.
pub async fn has_token() -> Result<bool> {
    Ok(token().await?.is_some())
}

/// Unlocked fork: the token lives in a file only the user can read, cached in memory. Reading
/// the Keychain on every check made macOS ask for the login keychain password again and again:
/// the app is signed with the fork's own certificate, so "Always Allow" did not stick across
/// builds. The Keychain is read once, to move a token saved by an earlier build.
static TOKEN: std::sync::Mutex<Option<Option<String>>> = std::sync::Mutex::new(None);

fn token_path() -> Option<std::path::PathBuf> {
    dirs::data_dir().map(|dir| dir.join("anarlog").join("unlocked").join("notion-token"))
}

fn cached() -> Option<Option<String>> {
    TOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn cache(value: Option<String>) {
    *TOKEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(value);
}

fn write_token_file(path: &std::path::Path, value: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(path)?, value.as_bytes())
}

fn read_token_file(path: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

async fn token() -> Result<Option<String>> {
    if let Some(value) = cached() {
        return Ok(value);
    }
    let value = tokio::task::spawn_blocking(|| {
        let path = token_path();
        if let Some(value) = path.as_deref().and_then(read_token_file) {
            return Ok(Some(value));
        }
        // A token an earlier build kept in the Keychain moves to the file, once.
        let entry =
            keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(keychain_error)?;
        let value = match entry.get_password() {
            Ok(value) if !value.trim().is_empty() => Some(value.trim().to_owned()),
            Ok(_) | Err(keyring::Error::NoEntry) => None,
            Err(error) => return Err(keychain_error(error)),
        };
        if let (Some(value), Some(path)) = (&value, &path)
            && let Err(error) = write_token_file(path, value)
        {
            tracing::warn!(%error, "notion_token_file_write_failed");
        }
        Ok(value)
    })
    .await
    .map_err(failure)??;
    cache(value.clone());
    Ok(value)
}

/// Checks the token against Notion, then saves it.
pub async fn save_token(value: String) -> Result<()> {
    let value = value.trim().to_owned();
    if value.is_empty() {
        return Err(failure("Paste your Notion integration token"));
    }
    NotionClient::new(value.clone())?
        .request(Method::GET, "/users/me", None)
        .await
        .map_err(|_| failure("Notion rejected this token"))?;
    let saved = value.clone();
    tokio::task::spawn_blocking(move || {
        let path = token_path().ok_or_else(|| failure("No folder to save the Notion token in"))?;
        write_token_file(&path, &saved).map_err(failure)
    })
    .await
    .map_err(failure)??;
    cache(Some(value));
    Ok(())
}

pub async fn remove_token() -> Result<()> {
    tokio::task::spawn_blocking(|| {
        if let Some(path) = token_path() {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(failure(error)),
            }
        }
        let entry =
            keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(keychain_error)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    })
    .await
    .map_err(failure)??;
    cache(None);
    Ok(())
}

fn keychain_error(error: keyring::Error) -> desktop_runtime::ServiceError {
    failure(format!("Keychain error: {error}"))
}

async fn client() -> Result<NotionClient> {
    let token = token()
        .await?
        .ok_or_else(|| failure("Add your Notion integration token in Automations first"))?;
    NotionClient::new(token)
}

/// Pages and databases shared with the integration, for the step's target picker.
pub async fn search(query: Option<String>) -> Result<Vec<Choice>> {
    let client = client().await?;
    let mut body = json!({"page_size": 25});
    if let Some(query) = query.filter(|query| !query.trim().is_empty()) {
        body["query"] = json!(query.trim());
    }
    let response = client.request(Method::POST, "/search", Some(body)).await?;
    Ok(response["results"]
        .as_array()
        .map(|rows| rows.iter().filter_map(choice).collect())
        .unwrap_or_default())
}

fn choice(row: &Value) -> Option<Choice> {
    let id = row["id"].as_str()?;
    if row["archived"] == true || row["in_trash"] == true {
        return None;
    }
    let (prefix, title, label) = match row["object"].as_str()? {
        "database" => (DATABASE_PREFIX, plain_text(&row["title"]), "Database"),
        "page" => {
            let title = row["properties"]
                .as_object()
                .and_then(|properties| {
                    properties
                        .values()
                        .find(|property| property["type"] == "title")
                })
                .map(|property| plain_text(&property["title"]))
                .unwrap_or_default();
            (PAGE_PREFIX, title, "Page")
        }
        _ => return None,
    };
    let title = if title.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        title.trim().to_owned()
    };
    Some(Choice {
        id: format!("{prefix}{id}").into(),
        name: format!("{title} · {label}").into(),
        private: false,
    })
}

fn plain_text(rich_text: &Value) -> String {
    rich_text
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["plain_text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Checks that a run can start: a token is saved and the target is one this step understands.
pub async fn prepare(target: &str) -> Result<()> {
    client().await?;
    parse_target(target)?;
    Ok(())
}

enum Parent<'a> {
    Page(&'a str),
    Database(&'a str),
}

fn parse_target(target: &str) -> Result<Parent<'_>> {
    if let Some(id) = target.strip_prefix(DATABASE_PREFIX) {
        Ok(Parent::Database(id))
    } else if let Some(id) = target.strip_prefix(PAGE_PREFIX) {
        Ok(Parent::Page(id))
    } else {
        // Saved by Anarlog's hosted Notion step; choose the page again in this build.
        Err(failure("Choose the Notion page or database again"))
    }
}

/// Creates the meeting's page and returns its URL. Every send makes a new page, so images are
/// uploaded once per page; one that fails to upload is left out and the page still goes.
pub async fn deliver(target: &str, export: &MeetingExport, extras: &Extras) -> Result<String> {
    let client = client().await?;
    let parent = parse_target(target)?;
    let title = if export.meeting.title.trim().is_empty() {
        "Untitled meeting"
    } else {
        export.meeting.title.trim()
    };
    let started = if export.meeting.started_at.is_empty() {
        export.meeting.created_at.as_str()
    } else {
        export.meeting.started_at.as_str()
    };
    let date = started.get(..10).unwrap_or("");
    // Unlocked fork: the memo and shared screens join the exported Markdown.
    let nodes = notion_memos::page_nodes(export, extras);
    if nodes.is_empty() {
        return Err(failure("The meeting has no content to send yet"));
    }
    let (parent_json, properties) = match parent {
        Parent::Page(id) => {
            let heading = if date.is_empty() {
                title.to_owned()
            } else {
                format!("{date} — {title}")
            };
            (
                json!({"page_id": id}),
                json!({"title": {"title": rich_text(&heading)}}),
            )
        }
        Parent::Database(id) => {
            let database = client
                .request(Method::GET, &format!("/databases/{id}"), None)
                .await?;
            let schema = database["properties"]
                .as_object()
                .ok_or_else(|| failure("Notion returned no database properties"))?;
            let title_property = schema
                .iter()
                .find(|(_, property)| property["type"] == "title")
                .map(|(name, _)| name.clone())
                .ok_or_else(|| failure("The Notion database has no title property"))?;
            let mut properties = json!({});
            properties[title_property.as_str()] = json!({"title": rich_text(title)});
            // Fill the database's first date property, when it has one.
            if !started.is_empty()
                && let Some((name, _)) = schema
                    .iter()
                    .find(|(_, property)| property["type"] == "date")
            {
                properties[name.as_str()] = json!({"date": {"start": started}});
            }
            (json!({"database_id": id}), properties)
        }
    };
    // Images upload just before the request that attaches them, since Notion expires an
    // upload that is not attached within an hour. An image shown twice reuses its upload.
    let mut uploads: HashMap<String, String> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut page: Option<(String, Value)> = None;
    for group in notion_memos::chunks(&nodes) {
        let mut wanted = Vec::new();
        for node in group {
            node.images(&mut wanted);
        }
        for attachment in wanted {
            if uploads.contains_key(attachment) || failed.contains(attachment) {
                continue;
            }
            let uploaded = match extras.images.get(attachment) {
                Some(image) => client.upload(image).await,
                None => Err(failure("the image file is not on this Mac")),
            };
            match uploaded {
                Ok(id) => {
                    uploads.insert(attachment.to_owned(), id);
                }
                Err(error) => {
                    tracing::warn!(%error, "an image was left out of the Notion page");
                    failed.insert(attachment.to_owned());
                }
            }
        }
        let blocks = group
            .iter()
            .flat_map(|node| node.render(&uploads))
            .collect::<Vec<_>>();
        match &page {
            None => {
                let created = client
                    .request(
                        Method::POST,
                        "/pages",
                        Some(json!({"parent": parent_json, "properties": properties, "children": blocks})),
                    )
                    .await?;
                let id = created["id"]
                    .as_str()
                    .ok_or_else(|| failure("Notion returned no page ID"))?
                    .to_owned();
                page = Some((id, created));
            }
            Some((id, _)) => {
                if blocks.is_empty() {
                    continue;
                }
                client
                    .request(
                        Method::PATCH,
                        &format!("/blocks/{id}/children"),
                        Some(json!({"children": blocks})),
                    )
                    .await?;
            }
        }
    }
    let (page_id, page) = page.ok_or_else(|| failure("The meeting has no content to send yet"))?;
    Ok(page["url"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://www.notion.so/{}", page_id.replace('-', ""))))
}

/// A request body: JSON, or a raw body with its content type (multipart uploads).
enum Body {
    Json(Value),
    Raw {
        content_type: String,
        bytes: Vec<u8>,
    },
}

struct NotionClient {
    client: Client,
    token: String,
}

impl NotionClient {
    fn new(token: String) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(failure)?;
        Ok(Self { client, token })
    }

    /// One API call. Retries rate limits and server errors a few times, and keeps under
    /// Notion's three requests per second.
    async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.send(method, path, body.map(Body::Json)).await
    }

    /// Uploads one image with Notion's single-part File Upload API and returns the upload id
    /// an `image` block refers to.
    async fn upload(&self, image: &LocalImage) -> Result<String> {
        if !image.mime.starts_with("image/") {
            return Err(failure(format!("{} is not an image", image.mime)));
        }
        let size = tokio::fs::metadata(&image.path)
            .await
            .map_err(failure)?
            .len();
        if size > UPLOAD_LIMIT {
            return Err(failure(
                "the image is larger than Notion's 20 MB upload limit",
            ));
        }
        let bytes = tokio::fs::read(&image.path).await.map_err(failure)?;
        let created = self
            .request(
                Method::POST,
                "/file_uploads",
                Some(json!({"filename": image.name, "content_type": image.mime})),
            )
            .await?;
        let id = created["id"]
            .as_str()
            .ok_or_else(|| failure("Notion returned no file upload ID"))?
            .to_owned();
        let boundary = format!("anarlog-{}", uuid::Uuid::new_v4().simple());
        let sent = self
            .send(
                Method::POST,
                &format!("/file_uploads/{id}/send"),
                Some(Body::Raw {
                    content_type: format!("multipart/form-data; boundary={boundary}"),
                    bytes: notion_memos::multipart(&boundary, &image.name, &image.mime, &bytes),
                }),
            )
            .await?;
        if sent["status"] != "uploaded" {
            return Err(failure("Notion did not accept the image"));
        }
        Ok(id)
    }

    async fn send(&self, method: Method, path: &str, body: Option<Body>) -> Result<Value> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut request = self
                .client
                .request(method.clone(), format!("{API}{path}"))
                .bearer_auth(&self.token)
                .header("Notion-Version", VERSION);
            match &body {
                Some(Body::Json(body)) => request = request.json(body),
                Some(Body::Raw {
                    content_type,
                    bytes,
                }) => {
                    request = request
                        .header(reqwest::header::CONTENT_TYPE, content_type)
                        .body(bytes.clone());
                }
                None => {}
            }
            let response = request
                .send()
                .await
                .map_err(|_| failure("Notion could not be reached"))?;
            let status = response.status();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
            let text = response
                .text()
                .await
                .map_err(|_| failure("Notion's response was interrupted"))?;
            if status.is_success() {
                tokio::time::sleep(Duration::from_millis(350)).await;
                return if text.is_empty() {
                    Ok(Value::Null)
                } else {
                    serde_json::from_str(&text).map_err(failure)
                };
            }
            let retryable = status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
            if retryable && attempt < 4 {
                let wait = retry_after.unwrap_or(1 << attempt).min(30);
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|error| error["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            return Err(failure(match status {
                StatusCode::UNAUTHORIZED => "Notion rejected the integration token".to_owned(),
                StatusCode::NOT_FOUND => {
                    "Notion can't find the page; share it with your integration".to_owned()
                }
                _ if message.is_empty() => format!("Notion returned HTTP {}", status.as_u16()),
                _ => format!("Notion: {message}"),
            }));
        }
    }
}

/// Converts the export's Markdown into Notion blocks: headings, bullet, numbered and to-do
/// items, quotes, fenced code and paragraphs, with **bold** and `code` inline.
pub(super) fn markdown_blocks(markdown: &str) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    let flush = |paragraph: &mut Vec<&str>, blocks: &mut Vec<Value>| {
        if !paragraph.is_empty() {
            blocks.push(block("paragraph", rich_inline(&paragraph.join("\n"))));
            paragraph.clear();
        }
    };
    for line in markdown.lines() {
        if let Some(lines) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                let text = lines.join("\n");
                blocks.push(json!({
                    "object": "block",
                    "type": "code",
                    "code": {"rich_text": rich_text(&text), "language": "plain text"},
                }));
                code = None;
            } else {
                lines.push(line);
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            flush(&mut paragraph, &mut blocks);
            code = Some(Vec::new());
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            continue;
        }
        let item = if let Some(text) = trimmed.strip_prefix("### ") {
            Some(block("heading_3", rich_inline(text)))
        } else if let Some(text) = trimmed.strip_prefix("## ") {
            Some(block("heading_2", rich_inline(text)))
        } else if let Some(text) = trimmed.strip_prefix("# ") {
            Some(block("heading_1", rich_inline(text)))
        } else if let Some(text) = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("* [ ] "))
        {
            Some(to_do(text, false))
        } else if let Some(text) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [x] "))
        {
            Some(to_do(text, true))
        } else if let Some(text) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            Some(block("bulleted_list_item", rich_inline(text)))
        } else if let Some(text) = numbered(trimmed) {
            Some(block("numbered_list_item", rich_inline(text)))
        } else {
            trimmed
                .strip_prefix("> ")
                .map(|text| block("quote", rich_inline(text)))
        };
        match item {
            Some(item) => {
                flush(&mut paragraph, &mut blocks);
                blocks.push(item);
            }
            None => paragraph.push(trimmed),
        }
    }
    if let Some(lines) = code {
        paragraph.extend(lines);
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn numbered(line: &str) -> Option<&str> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

fn block(kind: &str, text: Vec<Value>) -> Value {
    let mut block = json!({"object": "block", "type": kind});
    block[kind] = json!({"rich_text": text});
    block
}

fn to_do(text: &str, checked: bool) -> Value {
    json!({
        "object": "block",
        "type": "to_do",
        "to_do": {"rich_text": rich_inline(text), "checked": checked},
    })
}

/// Plain text split into Notion's 2,000-character text objects.
pub(super) fn rich_text(text: &str) -> Vec<Value> {
    let mut items = Vec::new();
    push_text(&mut items, text, false, false);
    items
}

/// Text with **bold** and `code` spans as annotations.
fn rich_inline(text: &str) -> Vec<Value> {
    let mut items = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let bold = rest.find("**");
        let code = rest.find('`');
        let (start, marker, is_code) = match (bold, code) {
            (Some(b), Some(c)) if c < b => (c, "`", true),
            (Some(b), _) => (b, "**", false),
            (None, Some(c)) => (c, "`", true),
            (None, None) => break,
        };
        let after = &rest[start + marker.len()..];
        let Some(end) = after.find(marker).filter(|end| *end > 0) else {
            break;
        };
        push_text(&mut items, &rest[..start], false, false);
        push_text(&mut items, &after[..end], !is_code, is_code);
        rest = &after[end + marker.len()..];
    }
    push_text(&mut items, rest, false, false);
    if items.len() > RICH_TEXT_PER_BLOCK {
        // Too many spans for one block: keep the text, drop the formatting.
        return rich_text(
            &items
                .iter()
                .filter_map(|item| item["text"]["content"].as_str())
                .collect::<String>(),
        );
    }
    items
}

fn push_text(items: &mut Vec<Value>, text: &str, bold: bool, code: bool) {
    let chars = text.chars().collect::<Vec<_>>();
    for chunk in chars.chunks(TEXT_LIMIT) {
        let content = chunk.iter().collect::<String>();
        if content.is_empty() {
            continue;
        }
        let mut item = json!({"type": "text", "text": {"content": content}});
        if bold || code {
            item["annotations"] = json!({"bold": bold, "code": code});
        }
        items.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_export_markdown() {
        let blocks = markdown_blocks(
            "- ID: `abc`\n- Date: 2026-01-01\n\n## Summary\n\nLine one\nline **two**\n\n## Action items\n\n- [ ] Call Ana\n- [x] Send deck\n\n1. First",
        );
        let kinds = blocks
            .iter()
            .map(|block| block["type"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                "bulleted_list_item",
                "bulleted_list_item",
                "heading_2",
                "paragraph",
                "heading_2",
                "to_do",
                "to_do",
                "numbered_list_item"
            ]
        );
        assert_eq!(blocks[6]["to_do"]["checked"], true);
        let spans = blocks[3]["paragraph"]["rich_text"].as_array().unwrap();
        assert_eq!(spans[1]["text"]["content"], "two");
        assert_eq!(spans[1]["annotations"]["bold"], true);
    }

    #[test]
    fn splits_long_text_at_notion_limits() {
        let long = "a".repeat(TEXT_LIMIT * 2 + 5);
        let blocks = markdown_blocks(&long);
        let spans = blocks[0]["paragraph"]["rich_text"].as_array().unwrap();
        assert_eq!(spans.len(), 3);
        assert!(
            spans.iter().all(
                |span| span["text"]["content"].as_str().unwrap().chars().count() <= TEXT_LIMIT
            )
        );
    }

    #[test]
    fn reads_target_kind() {
        assert!(matches!(parse_target("page:1"), Ok(Parent::Page("1"))));
        assert!(matches!(
            parse_target("database:2"),
            Ok(Parent::Database("2"))
        ));
        assert!(parse_target("legacy-id").is_err());
    }

    #[test]
    fn labels_search_results() {
        let page = json!({"object":"page","id":"p","properties":{"Name":{"type":"title","title":[{"plain_text":"Notes"}]}}});
        let database = json!({"object":"database","id":"d","title":[{"plain_text":"Meetings"}]});
        assert_eq!(choice(&page).unwrap().id.as_ref(), "page:p");
        assert_eq!(choice(&page).unwrap().name.as_ref(), "Notes · Page");
        assert_eq!(
            choice(&database).unwrap().name.as_ref(),
            "Meetings · Database"
        );
    }
}

#[cfg(test)]
mod token_file_tests {
    use super::*;

    #[test]
    fn the_token_file_is_private_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("notion-token");
        write_token_file(&path, "secret_abc").unwrap();
        assert_eq!(read_token_file(&path).as_deref(), Some("secret_abc"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        write_token_file(&path, "  ").unwrap();
        assert_eq!(read_token_file(&path), None);
    }
}

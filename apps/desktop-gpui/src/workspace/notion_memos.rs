//! Unlocked fork: what a Notion page carries besides the exported Markdown. The memo the user
//! typed (the note's ProseMirror document, with its formatting and pasted images) and the
//! shared screens captured during the meeting, laid out as Notion blocks.
//!
//! Images stay placeholders ([`Piece::Image`]) until delivery, which uploads them through
//! Notion's File Upload API and drops any that fail.

use std::{collections::HashMap, path::PathBuf};

use anlg_agent_access::MeetingExport;
use anlg_fs_sync_core::FsSyncCore;
use chrono::{DateTime, Local};
use desktop_runtime::{Result, Services};
use serde_json::{Value, json};

use super::{
    mutations::failure,
    notion_direct::{BLOCKS_PER_REQUEST, RICH_TEXT_PER_BLOCK, TEXT_LIMIT, markdown_blocks},
};
use crate::meeting::schedule::records;

/// Notion keeps children at most two levels deep in one request; deeper items move up.
const MAX_DEPTH: usize = 2;

/// One Notion block, or an image still to upload, with its nested blocks.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub piece: Piece,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Block(Value),
    /// A session attachment, with the caption shown under it in Notion.
    Image {
        attachment: String,
        caption: String,
    },
}

impl Node {
    fn block(value: Value) -> Self {
        Self {
            piece: Piece::Block(value),
            children: Vec::new(),
        }
    }

    fn image(attachment: impl Into<String>, caption: impl Into<String>) -> Self {
        Self {
            piece: Piece::Image {
                attachment: attachment.into(),
                caption: caption.into(),
            },
            children: Vec::new(),
        }
    }

    /// How many blocks this node sends, its descendants included.
    pub fn weight(&self) -> usize {
        1 + self.children.iter().map(Node::weight).sum::<usize>()
    }

    /// The attachments this node and its descendants show.
    pub fn images<'a>(&'a self, out: &mut Vec<&'a str>) {
        if let Piece::Image { attachment, .. } = &self.piece {
            out.push(attachment);
        }
        for child in &self.children {
            child.images(out);
        }
    }

    /// The Notion block, with images replaced by their upload ids. Images without one are
    /// dropped (their children move up in their place).
    pub fn render(&self, uploads: &HashMap<String, String>) -> Vec<Value> {
        let children = self
            .children
            .iter()
            .flat_map(|child| child.render(uploads))
            .collect::<Vec<_>>();
        let mut block = match &self.piece {
            Piece::Block(block) => block.clone(),
            Piece::Image {
                attachment,
                caption,
            } => match uploads.get(attachment) {
                Some(id) => {
                    let mut image = json!({"type": "file_upload", "file_upload": {"id": id}});
                    if !caption.is_empty() {
                        image["caption"] = json!(super::notion_direct::rich_text(caption));
                    }
                    json!({"object": "block", "type": "image", "image": image})
                }
                None => return children,
            },
        };
        if !children.is_empty() {
            let kind = block["type"].as_str().unwrap_or_default().to_owned();
            if block[&kind].is_object() {
                block[&kind]["children"] = json!(children);
            } else {
                let mut out = vec![block];
                out.extend(children);
                return out;
            }
        }
        vec![block]
    }
}

/// The note's memo as stored.
#[derive(Clone, Debug, PartialEq)]
pub enum Memo {
    Document(Value),
    Markdown(String),
}

/// A pasted or captured image on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalImage {
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
}

/// What [`super::notion_direct::deliver`] adds to the exported Markdown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    /// None when the memo could not be read; the export's Markdown notes are used instead.
    pub memo: Option<Memo>,
    pub screens: Vec<records::ScreenRecord>,
    pub images: HashMap<String, LocalImage>,
}

/// Reads the memo, the shared screens and where their images are on disk. Never fails: what
/// cannot be read is left out with a warning, and the page still goes.
pub async fn load(database: &Services, session: &str) -> Extras {
    let session = session.to_owned();
    let result = async {
        database
            .submit(move |services| async move { read(&services, session).await })?
            .receive()
            .await
    }
    .await;
    result.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read the memo and shared screens for Notion");
        Extras::default()
    })
}

async fn read(services: &Services, session: String) -> Result<Extras> {
    let executor = &services.executor;
    let note = executor
        .execute(
            "SELECT body_format, body FROM session_documents
             WHERE session_id = ? AND kind = 'note' AND deleted_at IS NULL
             ORDER BY CASE WHEN id = ? THEN 0 ELSE 1 END, created_at, id LIMIT 1"
                .into(),
            vec![json!(session), json!(session)],
        )
        .await
        .map_err(failure)?;
    let memo = match note.first() {
        None => Some(Memo::Markdown(String::new())),
        Some(row) => {
            let body = row["body"].as_str().unwrap_or_default();
            if row["body_format"] == "prosemirror_json" {
                if body.trim().is_empty() {
                    Some(Memo::Markdown(String::new()))
                } else {
                    serde_json::from_str(body).ok().map(Memo::Document)
                }
            } else {
                Some(Memo::Markdown(body.to_owned()))
            }
        }
    };
    let rows = executor
        .execute(records::SCREENS_SQL.into(), vec![json!(session)])
        .await
        .map_err(failure)?;
    let screens = records::parse_screens(&rows);

    let mut wanted = screens
        .iter()
        .map(|screen| screen.attachment_id.clone())
        .collect::<Vec<_>>();
    if let Some(Memo::Document(document)) = &memo {
        for node in memo_nodes(document) {
            let mut ids = Vec::new();
            node.images(&mut ids);
            wanted.extend(ids.into_iter().map(str::to_owned));
        }
    }
    let images = if wanted.is_empty() {
        HashMap::new()
    } else {
        let catalog = executor
            .execute(
                "SELECT id, relative_path, filename, content_type FROM session_attachments
                 WHERE session_id = ? AND deleted_at IS NULL ORDER BY updated_at DESC, id"
                    .into(),
                vec![json!(session)],
            )
            .await
            .map_err(failure)?;
        let vault = services.vault.clone();
        tokio::task::spawn_blocking(move || locate(&vault, &session, &catalog, wanted))
            .await
            .map_err(failure)?
    };
    Ok(Extras {
        memo,
        screens,
        images,
    })
}

/// Finds each wanted attachment's file the way the editor's attachment service does, keeping
/// only files inside the session's attachments folder.
fn locate(
    vault: &std::path::Path,
    session: &str,
    catalog: &[Value],
    wanted: Vec<String>,
) -> HashMap<String, LocalImage> {
    let core = FsSyncCore::new(vault.to_path_buf());
    let files = match core.attachment_list(session) {
        Ok(files) => files,
        Err(error) => {
            tracing::warn!(%error, "could not list the note's attachments for Notion");
            return HashMap::new();
        }
    };
    let base = core
        .resolve_session_dir(session)
        .ok()
        .and_then(|dir| dir.join("attachments").canonicalize().ok());
    let mut images = HashMap::new();
    for id in wanted {
        if images.contains_key(&id) {
            continue;
        }
        let relative = format!("attachments/{id}");
        let Some(row) = catalog
            .iter()
            .find(|row| row["relative_path"] == relative.as_str() || row["id"] == id.as_str())
        else {
            tracing::warn!("an image in the note is not catalogued; it is left out of Notion");
            continue;
        };
        let Some(local) = row["relative_path"]
            .as_str()
            .and_then(|path| path.strip_prefix("attachments/"))
            .filter(|local| !local.is_empty() && !local.contains(['/', '\\', '\0']))
        else {
            continue;
        };
        let path = files
            .iter()
            .find(|file| file.attachment_id == local)
            .and_then(|file| PathBuf::from(&file.path).canonicalize().ok())
            .filter(|path| base.as_ref().is_some_and(|base| path.starts_with(base)));
        let Some(path) = path else {
            tracing::warn!("an image in the note is not on this Mac; it is left out of Notion");
            continue;
        };
        let name = row["filename"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(local)
            .to_owned();
        let mime = row["content_type"]
            .as_str()
            .filter(|mime| !mime.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| guess_mime(&name).to_owned());
        images.insert(id, LocalImage { path, name, mime });
    }
    images
}

pub fn guess_mime(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "tif" | "tiff" => "image/tiff",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// The whole page body: the export (metadata, summary, action items), then "Memos", then
/// "Shared screens", then the transcript. The export's own "Notes" section is replaced by
/// "Memos", so the memo text is not sent twice.
pub fn page_nodes(export: &MeetingExport, extras: &Extras) -> Vec<Node> {
    let mut meeting = export.meeting.clone();
    let note = meeting.note.take();
    let head = without_title(&meeting.to_markdown());
    let full = export.to_markdown();
    let transcript = full
        .strip_prefix(export.meeting.to_markdown().as_str())
        .unwrap_or_default();

    let mut nodes = markdown_blocks(&head)
        .into_iter()
        .map(Node::block)
        .collect::<Vec<_>>();

    let memo = match &extras.memo {
        Some(Memo::Document(document)) => memo_nodes(document),
        Some(Memo::Markdown(markdown)) => markdown_nodes(markdown),
        // Unreadable: the export's Markdown rendition of the memo, without images.
        None => note
            .map(|note| markdown_nodes(&note.markdown))
            .unwrap_or_default(),
    };
    if !memo.is_empty() {
        nodes.push(Node::block(heading("Memos")));
        nodes.extend(memo);
    }

    if !extras.screens.is_empty() {
        nodes.push(Node::block(heading("Shared screens")));
        nodes.extend(
            extras
                .screens
                .iter()
                .map(|screen| Node::image(&screen.attachment_id, screen_caption(screen))),
        );
    }

    nodes.extend(markdown_blocks(transcript).into_iter().map(Node::block));
    fit(limit_depth(nodes, 0))
}

fn markdown_nodes(markdown: &str) -> Vec<Node> {
    markdown_blocks(markdown)
        .into_iter()
        .map(Node::block)
        .collect()
}

fn without_title(markdown: &str) -> String {
    match markdown.split_once('\n') {
        Some((first, rest)) if first.starts_with("# ") => rest.trim_start().to_owned(),
        _ if markdown.starts_with("# ") => String::new(),
        _ => markdown.to_owned(),
    }
}

fn heading(text: &str) -> Value {
    json!({"object": "block", "type": "heading_2", "heading_2": {"rich_text": super::notion_direct::rich_text(text)}})
}

/// The gallery's caption: the meeting app and the local capture time.
pub fn screen_caption(screen: &records::ScreenRecord) -> String {
    let time = DateTime::parse_from_rfc3339(&screen.captured_at)
        .map(|time| time.with_timezone(&Local).format("%-I:%M %p").to_string())
        .unwrap_or_default();
    let app = screen
        .platform
        .as_deref()
        .and_then(records::platform_from_key)
        .map(|platform| records::platform_label(&platform));
    match app {
        Some(app) if time.is_empty() => app.to_owned(),
        Some(app) => format!("{app} · {time}"),
        None => time,
    }
}

/// Splits the page into request-sized groups of top-level nodes, each sending at most
/// [`BLOCKS_PER_REQUEST`] blocks counting nested ones.
pub fn chunks(nodes: &[Node]) -> Vec<&[Node]> {
    let mut groups = Vec::new();
    let mut start = 0;
    let mut weight = 0;
    for (index, node) in nodes.iter().enumerate() {
        let next = node.weight();
        if index > start && weight + next > BLOCKS_PER_REQUEST {
            groups.push(&nodes[start..index]);
            start = index;
            weight = 0;
        }
        weight += next;
    }
    if start < nodes.len() {
        groups.push(&nodes[start..]);
    }
    groups
}

/// Moves children deeper than Notion accepts up beside their parent.
fn limit_depth(nodes: Vec<Node>, depth: usize) -> Vec<Node> {
    let mut out = Vec::new();
    for mut node in nodes {
        let children = std::mem::take(&mut node.children);
        if depth + 1 < MAX_DEPTH {
            node.children = limit_depth(children, depth + 1);
            out.push(node);
        } else {
            out.push(node);
            out.extend(limit_depth(children, depth));
        }
    }
    out
}

/// A node too big for one request gives its children to the top level.
fn fit(nodes: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::new();
    for mut node in nodes {
        if node.weight() > BLOCKS_PER_REQUEST {
            let children = std::mem::take(&mut node.children);
            out.push(node);
            out.extend(fit(children));
        } else {
            out.push(node);
        }
    }
    out
}

/// Converts the memo's TipTap document into Notion blocks: headings, paragraphs, bulleted,
/// numbered and to-do lists (nested), quotes, code, dividers and images, with bold, italic,
/// strikethrough, underline, code and links inline.
pub fn memo_nodes(document: &Value) -> Vec<Node> {
    let mut nodes = Vec::new();
    for child in content(document) {
        convert_block(child, &mut nodes);
    }
    nodes
}

fn content(node: &Value) -> &[Value] {
    node["content"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn convert_block(node: &Value, out: &mut Vec<Node>) {
    match node["type"].as_str().unwrap_or_default() {
        "paragraph" => {
            let (text, images) = inline(node);
            if !is_blank(&text) {
                out.push(Node::block(text_block("paragraph", text)));
            }
            out.extend(images);
        }
        "heading" => {
            let level = node["attrs"]["level"].as_u64().unwrap_or(1).clamp(1, 3);
            let (text, images) = inline(node);
            if !is_blank(&text) {
                out.push(Node::block(text_block(&format!("heading_{level}"), text)));
            }
            out.extend(images);
        }
        "bulletList" => list(node, "bulleted_list_item", out),
        "orderedList" => list(node, "numbered_list_item", out),
        "taskList" => list(node, "to_do", out),
        "blockquote" => {
            let (text, children) = first_paragraph(node);
            let mut quote = Node::block(text_block("quote", text));
            quote.children = children;
            out.push(quote);
        }
        "codeBlock" => {
            let text = content(node)
                .iter()
                .filter_map(|child| child["text"].as_str())
                .collect::<String>();
            let language = code_language(node["attrs"]["language"].as_str().unwrap_or(""));
            out.push(Node::block(json!({
                "object": "block",
                "type": "code",
                "code": {"rich_text": super::notion_direct::rich_text(&text), "language": language},
            })));
        }
        "horizontalRule" => out.push(Node::block(
            json!({"object": "block", "type": "divider", "divider": {}}),
        )),
        "image" => {
            if let Some(id) = attachment_id(node) {
                out.push(Node::image(id, ""));
            }
        }
        "fileAttachment" => {
            let name = node["attrs"]["name"].as_str().unwrap_or("file");
            out.push(Node::block(text_block(
                "paragraph",
                spans(&format!("Attachment: {name}"), &Style::default()),
            )));
        }
        _ => {
            for child in content(node) {
                convert_block(child, out);
            }
        }
    }
}

fn attachment_id(node: &Value) -> Option<String> {
    node["attrs"]["attachmentId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Each list item: the text of its first paragraph, the rest of its content nested below.
fn list(node: &Value, kind: &str, out: &mut Vec<Node>) {
    for item in content(node) {
        let (text, children) = first_paragraph(item);
        let mut block = json!({"object": "block", "type": kind});
        block[kind] = json!({"rich_text": text});
        if kind == "to_do" {
            block[kind]["checked"] = json!(item["attrs"]["checked"] == true);
        }
        out.push(Node {
            piece: Piece::Block(block),
            children,
        });
    }
}

fn first_paragraph(node: &Value) -> (Vec<Value>, Vec<Node>) {
    let mut text = Vec::new();
    let mut children = Vec::new();
    let mut rest = content(node).iter();
    if let Some(first) = content(node).first()
        && matches!(first["type"].as_str(), Some("paragraph" | "heading"))
    {
        let (spans, images) = inline(first);
        text = spans;
        children.extend(images);
        rest.next();
    }
    for child in rest {
        convert_block(child, &mut children);
    }
    (text, children)
}

fn text_block(kind: &str, text: Vec<Value>) -> Value {
    let mut block = json!({"object": "block", "type": kind});
    block[kind] = json!({"rich_text": text});
    block
}

fn is_blank(text: &[Value]) -> bool {
    text.iter().all(|span| {
        span["text"]["content"]
            .as_str()
            .is_none_or(|text| text.trim().is_empty())
    })
}

#[derive(Default, Clone, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    link: Option<String>,
}

/// A block's inline content as Notion rich text, and any images placed inline.
fn inline(node: &Value) -> (Vec<Value>, Vec<Node>) {
    let mut text = Vec::new();
    let mut images = Vec::new();
    for child in content(node) {
        match child["type"].as_str().unwrap_or_default() {
            "text" => {
                let style = style(child);
                text.extend(spans(child["text"].as_str().unwrap_or_default(), &style));
            }
            "hardBreak" => text.extend(spans("\n", &Style::default())),
            "image" => {
                if let Some(id) = attachment_id(child) {
                    images.push(Node::image(id, ""));
                }
            }
            kind if kind.starts_with("mention-") => {
                let label = child["attrs"]["label"].as_str().unwrap_or_default();
                text.extend(spans(label, &Style::default()));
            }
            _ => {}
        }
    }
    if text.len() > RICH_TEXT_PER_BLOCK {
        // Too many spans for one block: keep the text, drop the formatting.
        let plain = text
            .iter()
            .filter_map(|span| span["text"]["content"].as_str())
            .collect::<String>();
        text = super::notion_direct::rich_text(&plain);
    }
    (text, images)
}

fn style(node: &Value) -> Style {
    let mut style = Style::default();
    for mark in node["marks"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        match mark["type"].as_str().unwrap_or_default() {
            "bold" | "strong" => style.bold = true,
            "italic" | "em" => style.italic = true,
            "strike" => style.strike = true,
            "underline" => style.underline = true,
            "code" => style.code = true,
            "link" => {
                style.link = mark["attrs"]["href"]
                    .as_str()
                    .map(str::trim)
                    .filter(|href| {
                        href.starts_with("https://")
                            || href.starts_with("http://")
                            || href.starts_with("mailto:")
                    })
                    .map(str::to_owned)
            }
            _ => {}
        }
    }
    style
}

/// Text in Notion's 2,000-character pieces, each with the style's annotations and link.
fn spans(text: &str, style: &Style) -> Vec<Value> {
    let chars = text.chars().collect::<Vec<_>>();
    chars
        .chunks(TEXT_LIMIT)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| {
            let mut span =
                json!({"type": "text", "text": {"content": chunk.iter().collect::<String>()}});
            if let Some(link) = &style.link {
                span["text"]["link"] = json!({"url": link});
            }
            if style.bold || style.italic || style.strike || style.underline || style.code {
                span["annotations"] = json!({
                    "bold": style.bold,
                    "italic": style.italic,
                    "strikethrough": style.strike,
                    "underline": style.underline,
                    "code": style.code,
                });
            }
            span
        })
        .collect()
}

/// Notion only accepts its own list of code languages.
fn code_language(language: &str) -> &'static str {
    match language.trim().to_ascii_lowercase().as_str() {
        "js" | "javascript" | "jsx" => "javascript",
        "ts" | "typescript" | "tsx" => "typescript",
        "py" | "python" => "python",
        "rs" | "rust" => "rust",
        "json" => "json",
        "sh" | "bash" | "zsh" | "shell" => "shell",
        "sql" => "sql",
        "html" => "html",
        "css" => "css",
        "md" | "markdown" => "markdown",
        "go" => "go",
        "java" => "java",
        "swift" => "swift",
        "kotlin" => "kotlin",
        "ruby" | "rb" => "ruby",
        "yaml" | "yml" => "yaml",
        _ => "plain text",
    }
}

/// The `multipart/form-data` body of a file upload's send call, with its one `file` part.
pub fn multipart(boundary: &str, name: &str, mime: &str, bytes: &[u8]) -> Vec<u8> {
    let name = name.replace(['"', '\r', '\n', '\\'], "_");
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .map(|node| match &node.piece {
                Piece::Block(block) => block["type"].as_str().unwrap().to_owned(),
                Piece::Image { .. } => "image".to_owned(),
            })
            .collect()
    }

    fn text(content: &str) -> Value {
        json!({"type": "text", "text": content})
    }

    fn paragraph(children: Vec<Value>) -> Value {
        json!({"type": "paragraph", "content": children})
    }

    #[test]
    fn converts_memo_formatting() {
        let document = json!({"type": "doc", "content": [
            {"type": "heading", "attrs": {"level": 2}, "content": [text("Plan")]},
            paragraph(vec![
                text("plain "),
                json!({"type": "text", "text": "bold", "marks": [{"type": "bold"}]}),
                json!({"type": "text", "text": " it", "marks": [{"type": "italic"}]}),
                json!({"type": "text", "text": "x()", "marks": [{"type": "code"}]}),
                json!({"type": "text", "text": "site", "marks": [{"type": "link", "attrs": {"href": "https://example.com"}}]}),
                json!({"type": "text", "text": "bad", "marks": [{"type": "link", "attrs": {"href": "javascript:alert(1)"}}]}),
            ]),
            paragraph(vec![]),
            {"type": "bulletList", "content": [
                {"type": "listItem", "content": [
                    paragraph(vec![text("one")]),
                    {"type": "bulletList", "content": [
                        {"type": "listItem", "content": [
                            paragraph(vec![text("nested")]),
                            {"type": "bulletList", "content": [
                                {"type": "listItem", "content": [paragraph(vec![text("deep")])]}
                            ]}
                        ]}
                    ]}
                ]}
            ]},
            {"type": "orderedList", "content": [
                {"type": "listItem", "content": [paragraph(vec![text("first")])]}
            ]},
            {"type": "taskList", "content": [
                {"type": "taskItem", "attrs": {"checked": true}, "content": [paragraph(vec![text("done")])]},
                {"type": "taskItem", "attrs": {"checked": false}, "content": [paragraph(vec![text("todo")])]}
            ]},
            {"type": "blockquote", "content": [paragraph(vec![text("quoted")])]},
            {"type": "codeBlock", "attrs": {"language": "rs"}, "content": [text("fn main() {}")]},
            {"type": "horizontalRule"},
            {"type": "image", "attrs": {"attachmentId": "img-1", "alt": "shot.png"}},
        ]});
        let nodes = limit_depth(memo_nodes(&document), 0);
        assert_eq!(
            kinds(&nodes),
            [
                "heading_2",
                "paragraph",
                "bulleted_list_item",
                "numbered_list_item",
                "to_do",
                "to_do",
                "quote",
                "code",
                "divider",
                "image"
            ]
        );
        let Piece::Block(paragraph) = &nodes[1].piece else {
            panic!()
        };
        let spans = paragraph["paragraph"]["rich_text"].as_array().unwrap();
        assert_eq!(spans[1]["annotations"]["bold"], true);
        assert_eq!(spans[2]["annotations"]["italic"], true);
        assert_eq!(spans[3]["annotations"]["code"], true);
        assert_eq!(spans[4]["text"]["link"]["url"], "https://example.com");
        assert!(spans[5]["text"].get("link").is_none());
        // Notion takes two levels in one request: "deep" moves beside "nested".
        let list = &nodes[2];
        assert_eq!(
            kinds(&list.children),
            ["bulleted_list_item", "bulleted_list_item"]
        );
        assert!(list.children.iter().all(|child| child.children.is_empty()));
        let Piece::Block(done) = &nodes[4].piece else {
            panic!()
        };
        assert_eq!(done["to_do"]["checked"], true);
        let Piece::Block(code) = &nodes[7].piece else {
            panic!()
        };
        assert_eq!(code["code"]["language"], "rust");
        assert_eq!(
            nodes[9].piece,
            Piece::Image {
                attachment: "img-1".into(),
                caption: String::new()
            }
        );
    }

    #[test]
    fn renders_nested_children_and_drops_failed_images() {
        let document = json!({"type": "doc", "content": [
            {"type": "bulletList", "content": [
                {"type": "listItem", "content": [
                    paragraph(vec![text("item")]),
                    {"type": "image", "attrs": {"attachmentId": "ok"}},
                    {"type": "image", "attrs": {"attachmentId": "failed"}},
                ]}
            ]}
        ]});
        let nodes = memo_nodes(&document);
        let uploads = HashMap::from([("ok".to_owned(), "upload-1".to_owned())]);
        let rendered = nodes[0].render(&uploads);
        assert_eq!(rendered.len(), 1);
        let children = rendered[0]["bulleted_list_item"]["children"]
            .as_array()
            .unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0]["image"]["type"], "file_upload");
        assert_eq!(children[0]["image"]["file_upload"]["id"], "upload-1");
    }

    fn export(note: Option<&str>) -> MeetingExport {
        let document = |kind: &str, title: &str, markdown: &str| anlg_agent_access::Document {
            id: kind.into(),
            kind: kind.into(),
            template_id: String::new(),
            title: title.into(),
            markdown: markdown.into(),
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        };
        MeetingExport {
            meeting: anlg_agent_access::Meeting {
                id: "s1".into(),
                title: "Weekly".into(),
                kind: String::new(),
                status: String::new(),
                created_at: "2026-11-30T10:00:00Z".into(),
                updated_at: String::new(),
                started_at: String::new(),
                ended_at: String::new(),
                timezone: String::new(),
                language: String::new(),
                series_id: String::new(),
                folder_path: None,
                note: note.map(|note| document("note", "", note)),
                summaries: vec![document("summary", "Summary", "Short summary")],
                participants: Vec::new(),
                action_items: Vec::new(),
            },
            transcripts: Vec::new(),
            speakers: Vec::new(),
            speaker_context: None,
        }
    }

    fn headings(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .filter_map(|node| match &node.piece {
                Piece::Block(block) if block["type"] == "heading_2" => Some(
                    block["heading_2"]["rich_text"][0]["text"]["content"]
                        .as_str()
                        .unwrap()
                        .to_owned(),
                ),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn orders_sections_without_repeating_the_memo() {
        let extras = Extras {
            memo: Some(Memo::Document(json!({"type": "doc", "content": [
                paragraph(vec![text("typed memo")]),
                {"type": "image", "attrs": {"attachmentId": "pasted"}},
            ]}))),
            screens: vec![records::ScreenRecord {
                id: "screen".into(),
                attachment_id: "capture".into(),
                platform: Some("zoom".into()),
                width: 0,
                height: 0,
                captured_at: "2026-11-30T10:05:00Z".into(),
            }],
            images: HashMap::new(),
        };
        let nodes = page_nodes(&export(Some("typed memo")), &extras);
        assert_eq!(headings(&nodes), ["Summary", "Memos", "Shared screens"]);
        let memo_mentions = nodes
            .iter()
            .filter(|node| format!("{:?}", node.piece).contains("typed memo"))
            .count();
        assert_eq!(memo_mentions, 1);
        let Piece::Image {
            attachment,
            caption,
        } = &nodes.last().unwrap().piece
        else {
            panic!("the last block is the shared screen")
        };
        assert_eq!(attachment, "capture");
        assert!(caption.starts_with("Zoom · "));
        let mut images = Vec::new();
        for node in &nodes {
            node.images(&mut images);
        }
        assert_eq!(images, ["pasted", "capture"]);
    }

    #[test]
    fn falls_back_to_exported_notes_and_skips_empty_sections() {
        let nodes = page_nodes(&export(Some("- from markdown")), &Extras::default());
        assert_eq!(headings(&nodes), ["Summary", "Memos"]);
        let empty = Extras {
            memo: Some(Memo::Markdown(String::new())),
            ..Extras::default()
        };
        let nodes = page_nodes(&export(Some("stale")), &empty);
        assert_eq!(headings(&nodes), ["Summary"]);
    }

    #[test]
    fn chunks_count_nested_blocks() {
        let item = |children: usize| Node {
            piece: Piece::Block(json!({"type": "paragraph"})),
            children: (0..children)
                .map(|_| Node::block(json!({"type": "paragraph"})))
                .collect(),
        };
        let nodes = vec![item(59), item(59), item(0)];
        let groups = chunks(&nodes);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 1);
        assert_eq!(groups[1].len(), 2);
        // A list item with more children than a request holds gives them to the top level.
        let fitted = fit(vec![item(150)]);
        assert_eq!(fitted.len(), 151);
        assert!(
            chunks(&fitted).iter().all(|group| {
                group.iter().map(Node::weight).sum::<usize>() <= BLOCKS_PER_REQUEST
            })
        );
    }

    #[test]
    fn builds_multipart_body() {
        let body = multipart("b", "a\"b.png", "image/png", b"PNG");
        let text = String::from_utf8(body).unwrap();
        assert_eq!(
            text,
            "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a_b.png\"\r\nContent-Type: image/png\r\n\r\nPNG\r\n--b--\r\n"
        );
        assert_eq!(guess_mime("x.JPG"), "image/jpeg");
    }
}

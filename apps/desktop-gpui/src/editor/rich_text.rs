//! Rich clipboard flavors for editor content: Markdown for the plain-text flavor and HTML
//! for apps that paste formatting (Notion, Google Docs, Mail). Both read TipTap JSON nodes.
//!
//! GPUI's clipboard carries only text (plus Zed's private metadata type), so on macOS
//! [`write`] adds `public.html` to the general pasteboard right after GPUI writes it.

use gpui::{App, ClipboardItem};
use serde_json::Value;

/// Writes `text` (with the editor's private `metadata`, when any) and, where the platform
/// allows, `html` as the pasteboard's rich flavor.
pub fn write(cx: &mut App, text: String, metadata: Option<String>, html: Option<String>) {
    cx.write_to_clipboard(match metadata {
        Some(metadata) => ClipboardItem::new_string_with_metadata(text, metadata),
        None => ClipboardItem::new_string(text),
    });
    #[cfg(target_os = "macos")]
    if let Some(html) = html.filter(|html| !html.is_empty()) {
        add_html_flavor(&html);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = html;
}

#[cfg(target_os = "macos")]
fn add_html_flavor(html: &str) {
    use objc2::{
        class, msg_send,
        runtime::{AnyObject, Bool},
    };
    let Ok(kind) = std::ffi::CString::new("public.html") else {
        return;
    };
    unsafe {
        let pasteboard: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
        if pasteboard.is_null() {
            return;
        }
        let kind: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: kind.as_ptr()];
        let data: *mut AnyObject = msg_send![
            class!(NSData),
            dataWithBytes: html.as_ptr().cast::<std::ffi::c_void>(),
            length: html.len()
        ];
        let _: Bool = msg_send![pasteboard, setData: data, forType: kind];
    }
}

/// A whole stored body (TipTap JSON) as `(markdown, html)`, `None` when it is not JSON.
pub fn from_body(body: &str) -> Option<(String, String)> {
    let doc: Value = serde_json::from_str(body.trim()).ok()?;
    let content = doc.get("content")?.as_array()?;
    Some((markdown(content), html(content)))
}

// --- Markdown -------------------------------------------------------------------------------

/// Blocks as Markdown: headings as `#`, bullets as `- `, tasks as `- [ ]`, marks inline.
pub fn markdown(nodes: &[Value]) -> String {
    nodes
        .iter()
        .map(md_block)
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn kind(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn attr<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    node.get("attrs").and_then(|attrs| attrs.get(key))
}

fn atom_label(node: &Value) -> String {
    ["label", "name", "title", "id"]
        .iter()
        .find_map(|key| attr(node, key).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned()
}

fn has_mark(node: &Value, mark: &str) -> Option<Value> {
    node.get("marks")?
        .as_array()?
        .iter()
        .find(|m| kind(m) == mark)
        .cloned()
}

fn md_inline(nodes: &[Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        match kind(node) {
            "text" => {
                let text = node.get("text").and_then(Value::as_str).unwrap_or("");
                if has_mark(node, "code").is_some() {
                    out.push_str(&format!("`{text}`"));
                    continue;
                }
                let mut text = text.to_owned();
                // Markdown emphasis cannot open or close on whitespace: keep it outside.
                let lead = text.len() - text.trim_start().len();
                let trail = text.len() - text.trim_end().len();
                let (before, rest) = text.split_at(lead);
                let (core, after) = rest.split_at(rest.len() - trail.min(rest.len()));
                let mut core = core.to_owned();
                if !core.is_empty() {
                    if has_mark(node, "bold").is_some() {
                        core = format!("**{core}**");
                    }
                    if has_mark(node, "italic").is_some() {
                        core = format!("_{core}_");
                    }
                    if has_mark(node, "strike").is_some() {
                        core = format!("~~{core}~~");
                    }
                    if let Some(link) = has_mark(node, "link")
                        && let Some(href) = attr(&link, "href").and_then(Value::as_str)
                    {
                        core = format!("[{core}]({href})");
                    }
                }
                text = format!("{before}{core}{after}");
                out.push_str(&text);
            }
            "hardBreak" => out.push('\n'),
            "mention-@" => {
                out.push('@');
                out.push_str(&atom_label(node));
            }
            _ if !children(node).is_empty() => out.push_str(&md_inline(children(node))),
            _ => out.push_str(&atom_label(node)),
        }
    }
    out
}

fn escape_image(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// `first` before the item's first line, its other lines indented to match.
fn prefixed(first: &str, body: &str) -> String {
    let pad = " ".repeat(first.chars().count());
    body.lines()
        .enumerate()
        .map(|(index, line)| match index {
            0 => format!("{first}{line}"),
            _ if line.is_empty() => String::new(),
            _ => format!("{pad}{line}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn md_item_body(item: &Value) -> String {
    children(item)
        .iter()
        .map(md_block)
        .collect::<Vec<_>>()
        .join("\n")
}

fn md_block(node: &Value) -> String {
    match kind(node) {
        "paragraph" => md_inline(children(node)),
        "heading" => {
            let level = attr(node, "level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            format!("{} {}", "#".repeat(level), md_inline(children(node)))
        }
        "codeBlock" => {
            let language = attr(node, "language").and_then(Value::as_str).unwrap_or("");
            format!("```{language}\n{}\n```", md_inline(children(node)))
        }
        "blockquote" => markdown(children(node))
            .lines()
            .map(|line| format!("> {line}").trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n"),
        "bulletList" => children(node)
            .iter()
            .map(|item| prefixed("- ", &md_item_body(item)))
            .collect::<Vec<_>>()
            .join("\n"),
        "orderedList" => {
            let start = attr(node, "start").and_then(Value::as_u64).unwrap_or(1);
            children(node)
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    prefixed(&format!("{}. ", start + index as u64), &md_item_body(item))
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        "taskList" => children(node)
            .iter()
            .map(|item| {
                let checked = attr(item, "checked").and_then(Value::as_bool) == Some(true);
                let first = if checked { "- [x] " } else { "- [ ] " };
                prefixed(first, &md_item_body(item))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "listItem" | "taskItem" => prefixed("- ", &md_item_body(node)),
        "horizontalRule" => "---".into(),
        "image" => {
            let alt = attr(node, "alt").and_then(Value::as_str).unwrap_or("");
            let src = attr(node, "src").and_then(Value::as_str).unwrap_or("");
            format!("![{}]({})", escape_image(alt), escape_image(src))
        }
        "table" => {
            let rows: Vec<String> = children(node)
                .iter()
                .map(|row| {
                    let cells: Vec<String> = children(row)
                        .iter()
                        .map(|cell| md_item_body(cell).replace('\n', " ").replace('|', "\\|"))
                        .collect();
                    format!("| {} |", cells.join(" | "))
                })
                .collect();
            let mut lines = Vec::new();
            for (index, row) in rows.iter().enumerate() {
                lines.push(row.clone());
                if index == 0 {
                    let columns = children(&children(node)[0]).len().max(1);
                    lines.push(format!("|{}", " --- |".repeat(columns)));
                }
            }
            lines.join("\n")
        }
        "text" | "hardBreak" | "mention-@" => md_inline(std::slice::from_ref(node)),
        _ if !children(node).is_empty() => markdown(children(node)),
        _ => atom_label(node),
    }
}

// --- HTML -----------------------------------------------------------------------------------

/// Blocks as an HTML fragment with a UTF-8 charset, as browsers put on the pasteboard.
pub fn html(nodes: &[Value]) -> String {
    let mut out = String::from("<meta charset=\"utf-8\">");
    for node in nodes {
        html_block(node, &mut out);
    }
    out
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn html_inline(nodes: &[Value], out: &mut String) {
    for node in nodes {
        match kind(node) {
            "text" => {
                let mut text = escape(node.get("text").and_then(Value::as_str).unwrap_or(""));
                for (mark, tag) in [
                    ("code", "code"),
                    ("bold", "strong"),
                    ("italic", "em"),
                    ("underline", "u"),
                    ("strike", "s"),
                ] {
                    if has_mark(node, mark).is_some() {
                        text = format!("<{tag}>{text}</{tag}>");
                    }
                }
                if let Some(link) = has_mark(node, "link")
                    && let Some(href) = attr(&link, "href").and_then(Value::as_str)
                {
                    text = format!("<a href=\"{}\">{text}</a>", escape(href));
                }
                out.push_str(&text);
            }
            "hardBreak" => out.push_str("<br>"),
            "mention-@" => {
                out.push('@');
                out.push_str(&escape(&atom_label(node)));
            }
            _ if !children(node).is_empty() => html_inline(children(node), out),
            _ => out.push_str(&escape(&atom_label(node))),
        }
    }
}

fn html_children(node: &Value, out: &mut String) {
    for child in children(node) {
        html_block(child, out);
    }
}

fn html_block(node: &Value, out: &mut String) {
    match kind(node) {
        "paragraph" => {
            out.push_str("<p>");
            html_inline(children(node), out);
            out.push_str("</p>");
        }
        "heading" => {
            let level = attr(node, "level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6);
            out.push_str(&format!("<h{level}>"));
            html_inline(children(node), out);
            out.push_str(&format!("</h{level}>"));
        }
        "codeBlock" => {
            out.push_str("<pre><code>");
            html_inline(children(node), out);
            out.push_str("</code></pre>");
        }
        "blockquote" => {
            out.push_str("<blockquote>");
            html_children(node, out);
            out.push_str("</blockquote>");
        }
        "bulletList" | "taskList" => {
            out.push_str("<ul>");
            html_children(node, out);
            out.push_str("</ul>");
        }
        "orderedList" => {
            let start = attr(node, "start").and_then(Value::as_u64).unwrap_or(1);
            if start == 1 {
                out.push_str("<ol>");
            } else {
                out.push_str(&format!("<ol start=\"{start}\">"));
            }
            html_children(node, out);
            out.push_str("</ol>");
        }
        "listItem" => {
            out.push_str("<li>");
            html_children(node, out);
            out.push_str("</li>");
        }
        "taskItem" => {
            let checked = attr(node, "checked").and_then(Value::as_bool) == Some(true);
            out.push_str("<li>");
            out.push_str(if checked { "\u{2611} " } else { "\u{2610} " });
            // The box sits inline with the first paragraph's text.
            let mut item = String::new();
            html_children(node, &mut item);
            out.push_str(item.strip_prefix("<p>").map_or(&item, |rest| {
                rest.split_once("</p>").map_or(rest, |(first, _)| first)
            }));
            if let Some(rest) = item.strip_prefix("<p>")
                && let Some((_, tail)) = rest.split_once("</p>")
            {
                out.push_str(tail);
            }
            out.push_str("</li>");
        }
        "horizontalRule" => out.push_str("<hr>"),
        "image" => {
            let alt = attr(node, "alt").and_then(Value::as_str).unwrap_or("");
            match attr(node, "src").and_then(Value::as_str) {
                Some(src) if src.starts_with("http://") || src.starts_with("https://") => out
                    .push_str(&format!(
                        "<img src=\"{}\" alt=\"{}\">",
                        escape(src),
                        escape(alt)
                    )),
                _ if !alt.is_empty() => out.push_str(&format!("<p>{}</p>", escape(alt))),
                _ => {}
            }
        }
        "table" => {
            out.push_str("<table>");
            for (index, row) in children(node).iter().enumerate() {
                out.push_str("<tr>");
                for cell in children(row) {
                    let tag = if index == 0 || kind(cell) == "tableHeader" {
                        "th"
                    } else {
                        "td"
                    };
                    out.push_str(&format!("<{tag}>"));
                    html_children(cell, out);
                    out.push_str(&format!("</{tag}>"));
                }
                out.push_str("</tr>");
            }
            out.push_str("</table>");
        }
        "text" | "hardBreak" | "mention-@" => html_inline(std::slice::from_ref(node), out),
        _ if !children(node).is_empty() => html_children(node, out),
        _ => {
            let label = atom_label(node);
            if !label.is_empty() {
                out.push_str(&format!("<p>{}</p>", escape(&label)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn headings_bullets_tasks_and_marks() {
        let nodes = json!([
            {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Plan"}]},
            {"type":"bulletList","content":[{"type":"listItem","content":[
                {"type":"paragraph","content":[
                    {"type":"text","text":"ship "},
                    {"type":"text","text":"now","marks":[{"type":"bold"}]}
                ]},
                {"type":"bulletList","content":[{"type":"listItem","content":[
                    {"type":"paragraph","content":[{"type":"text","text":"a < b"}]}
                ]}]}
            ]}]},
            {"type":"taskList","content":[{"type":"taskItem","attrs":{"checked":true},
                "content":[{"type":"paragraph","content":[{"type":"text","text":"done"}]}]}]}
        ]);
        let nodes = nodes.as_array().unwrap();
        assert_eq!(
            super::markdown(nodes),
            "## Plan\n\n- ship **now**\n  - a < b\n\n- [x] done"
        );
        assert_eq!(
            super::html(nodes),
            "<meta charset=\"utf-8\"><h2>Plan</h2><ul><li><p>ship <strong>now</strong></p>\
             <ul><li><p>a &lt; b</p></li></ul></li></ul><ul><li>\u{2611} done</li></ul>"
        );
    }
}

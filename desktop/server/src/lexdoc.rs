//! What is written in documents and tasks. The editor keeps its own tree (nodes with `type`,
//! `text` and `children`) in the Loro document under `root`; this turns markdown into that tree
//! and the tree back into markdown, for creating, searching and agents.

use anyhow::Result;
use loro::{Container, LoroDoc, LoroList, LoroMap, LoroMovableList, LoroText, LoroValue, ValueOrContainer};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value, json};

/// An empty document as the editor makes it. Every document starts from it, so that edits made
/// in two places merge.
const GOLDEN: &[u8] = include_bytes!("markdown-golden.bin");

const BOLD: u64 = 1;
const ITALIC: u64 = 2;
const STRIKE: u64 = 4;
const UNDERLINE: u64 = 8;
const CODE: u64 = 16;

fn node_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

fn element(kind: &str, extra: Value, children: Vec<Value>) -> Value {
    let mut node = json!({
        "type": kind, "version": 1, "format": "", "indent": 0, "direction": null,
        "$": { "id": node_id() }, "children": children,
    });
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            node[key] = value.clone();
        }
    }
    node
}

fn text_node(text: &str, format: u64) -> Value {
    json!({
        "type": "text", "version": 1, "format": format, "mode": "normal", "detail": 0,
        "style": "", "$": { "id": node_id() }, "text": text,
    })
}

fn line_break() -> Value {
    json!({ "type": "linebreak", "version": 1, "$": { "id": node_id() } })
}

fn paragraph(children: Vec<Value>) -> Value {
    element("paragraph", json!({ "textFormat": 0, "textStyle": "" }), children)
}

/// An element being read: its kind, what it takes from the markdown, and what it holds so far.
struct Frame {
    kind: &'static str,
    extra: Value,
    children: Vec<Value>,
}

fn is_inline(node: &Value) -> bool {
    matches!(node["type"].as_str(), Some("text" | "linebreak" | "link"))
}

/// The editor's nodes for a piece of markdown.
pub fn nodes(markdown: &str) -> Vec<Value> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let mut stack = vec![Frame { kind: "root", extra: json!({}), children: Vec::new() }];
    let mut format = 0;
    let mut header = false;

    fn push(stack: &mut [Frame], node: Value) {
        if let Some(top) = stack.last_mut() {
            top.children.push(node);
        }
    }
    // Lists hold items only and the root holds blocks only: loose text gets a paragraph.
    fn close(stack: &mut Vec<Frame>) {
        let Some(frame) = stack.pop() else { return };
        match frame.kind {
            // An item's inline content stands in it directly; a list inside it gets an item of
            // its own, which is how the editor nests.
            "listitem" => {
                let (inline, blocks): (Vec<Value>, Vec<Value>) =
                    frame.children.into_iter().partition(|c| c["type"] != "task-list");
                let mut content = Vec::new();
                for node in inline {
                    if node["type"] == "paragraph" {
                        if !content.is_empty() {
                            content.push(line_break());
                        }
                        content.extend(node["children"].as_array().cloned().unwrap_or_default());
                    } else {
                        content.push(node);
                    }
                }
                let checked = frame.extra["checked"].clone();
                push(stack, element("listitem", json!({ "checked": checked, "value": 0 }), content));
                for list in blocks {
                    push(stack, element("listitem", json!({ "checked": null, "value": 0 }), vec![list]));
                }
            }
            "task-list" => {
                // A list is all to-dos or none: where markdown mixes them, it becomes several.
                let start = frame.extra["start"].as_u64().unwrap_or(1);
                let nested = |c: &Value| c["children"][0]["type"] == "task-list";
                let mut runs: Vec<(bool, Vec<Value>)> = Vec::new();
                for child in frame.children {
                    let checks = child["checked"].is_boolean();
                    match runs.last_mut() {
                        // A nested list stays with the item above it.
                        Some((kind, run)) if nested(&child) || *kind == checks => run.push(child),
                        _ => runs.push((checks, vec![child])),
                    }
                }
                let mut at = start;
                for (checks, mut children) in runs {
                    for child in &mut children {
                        child["value"] = json!(at);
                        at += 1;
                    }
                    let mut extra = frame.extra.clone();
                    if checks {
                        extra["listType"] = json!("check");
                        extra["tag"] = json!("ul");
                    }
                    extra["start"] = children[0]["value"].clone();
                    push(stack, element("task-list", extra, children));
                }
            }
            "quote" => {
                let mut content = Vec::new();
                for node in frame.children {
                    if !content.is_empty() {
                        content.push(line_break());
                    }
                    match node["children"].as_array() {
                        Some(children) => content.extend(children.clone()),
                        None => content.push(node),
                    }
                }
                push(stack, element("quote", json!({}), content));
            }
            "tablecell" => {
                let content = vec![paragraph(frame.children)];
                push(stack, element("tablecell", frame.extra, content));
            }
            "paragraph" => push(stack, paragraph(frame.children)),
            kind => push(stack, element(kind, frame.extra, frame.children)),
        }
    }

    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(tag) => {
                let (kind, extra): (&'static str, Value) = match tag {
                    Tag::Paragraph => ("paragraph", json!({})),
                    Tag::Heading { level, .. } => {
                        let n = match level {
                            HeadingLevel::H1 => 1,
                            HeadingLevel::H2 => 2,
                            HeadingLevel::H3 => 3,
                            HeadingLevel::H4 => 4,
                            HeadingLevel::H5 => 5,
                            HeadingLevel::H6 => 6,
                        };
                        ("heading", json!({ "tag": format!("h{n}") }))
                    }
                    Tag::BlockQuote(_) => ("quote", json!({})),
                    Tag::CodeBlock(code) => {
                        let language = match &code {
                            CodeBlockKind::Fenced(lang) if !lang.is_empty() => json!(lang.as_ref()),
                            _ => Value::Null,
                        };
                        ("custom-code", json!({ "language": language, "previewEnabled": false, "theme": null }))
                    }
                    Tag::List(start) => (
                        "task-list",
                        match start {
                            Some(n) => json!({ "listType": "number", "tag": "ol", "start": n }),
                            None => json!({ "listType": "bullet", "tag": "ul", "start": 1 }),
                        },
                    ),
                    Tag::Item => ("listitem", json!({ "checked": null })),
                    Tag::Table(_) => (
                        "table",
                        json!({ "colWidths": null, "frozenColumnCount": null, "frozenRowCount": null, "rowStriping": null }),
                    ),
                    Tag::TableHead => {
                        header = true;
                        ("tablerow", json!({}))
                    }
                    Tag::TableRow => ("tablerow", json!({})),
                    Tag::TableCell => (
                        "tablecell",
                        json!({ "headerState": u8::from(header), "colSpan": 1, "rowSpan": 1, "width": null, "backgroundColor": null }),
                    ),
                    Tag::Emphasis => {
                        format |= ITALIC;
                        continue;
                    }
                    Tag::Strong => {
                        format |= BOLD;
                        continue;
                    }
                    Tag::Strikethrough => {
                        format |= STRIKE;
                        continue;
                    }
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => (
                        "link",
                        json!({ "url": dest_url.as_ref(), "target": null, "title": null, "rel": null }),
                    ),
                    _ => continue,
                };
                // A tight list item has its text directly in it, with a nested list after.
                stack.push(Frame { kind, extra, children: Vec::new() });
            }
            Event::End(end) => match end {
                TagEnd::Emphasis => format &= !ITALIC,
                TagEnd::Strong => format &= !BOLD,
                TagEnd::Strikethrough => format &= !STRIKE,
                TagEnd::TableHead => {
                    header = false;
                    close(&mut stack);
                }
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::List(_)
                | TagEnd::Item
                | TagEnd::Table
                | TagEnd::TableRow
                | TagEnd::TableCell
                | TagEnd::Link
                | TagEnd::Image => close(&mut stack),
                _ => {}
            },
            Event::Text(text) => {
                let in_code = stack.last().is_some_and(|f| f.kind == "custom-code");
                let text = if in_code { text.trim_end_matches('\n').to_owned() } else { text.to_string() };
                if !text.is_empty() {
                    let top = stack.last_mut().map(|f| &mut f.children);
                    match top.and_then(|c| c.last_mut()) {
                        // The parser hands out one run in pieces.
                        Some(last) if last["type"] == "text" && last["format"] == format => {
                            let joined = format!(
                                "{}{}{text}",
                                last["text"].as_str().unwrap_or_default(),
                                if in_code { "\n" } else { "" }
                            );
                            last["text"] = json!(joined);
                        }
                        _ => push(&mut stack, text_node(&text, format)),
                    }
                }
            }
            Event::Code(code) => push(&mut stack, text_node(&code, format | CODE)),
            Event::Html(html) | Event::InlineHtml(html) => {
                let underline = match html.as_ref() {
                    "<u>" => {
                        format |= UNDERLINE;
                        true
                    }
                    "</u>" => {
                        format &= !UNDERLINE;
                        true
                    }
                    _ => false,
                };
                if !underline {
                    push(&mut stack, text_node(html.trim_end(), format));
                }
            }
            Event::SoftBreak | Event::HardBreak => push(&mut stack, line_break()),
            Event::Rule => push(&mut stack, json!({ "type": "horizontalrule", "version": 1, "$": { "id": node_id() } })),
            Event::TaskListMarker(done) => {
                if let Some(item) = stack.iter_mut().rev().find(|f| f.kind == "listitem") {
                    item.extra["checked"] = json!(done);
                }
            }
            _ => {}
        }
    }
    while stack.len() > 1 {
        close(&mut stack);
    }
    let mut out = Vec::new();
    let mut loose = Vec::new();
    for node in stack.pop().map(|f| f.children).unwrap_or_default() {
        if is_inline(&node) {
            loose.push(node);
        } else {
            if !loose.is_empty() {
                out.push(paragraph(std::mem::take(&mut loose)));
            }
            out.push(node);
        }
    }
    if !loose.is_empty() {
        out.push(paragraph(loose));
    }
    out
}

fn fill(map: &LoroMap, node: &Map<String, Value>) -> Result<()> {
    for (key, value) in node {
        match key.as_str() {
            "$" => {
                let inner = map.insert_container("$", LoroMap::new())?;
                for (k, v) in value.as_object().into_iter().flatten() {
                    match v.as_array() {
                        Some(list) => {
                            let target = inner.insert_container(k, LoroList::new())?;
                            for item in list {
                                target.push(LoroValue::from(item.clone()))?;
                            }
                        }
                        None => inner.insert(k, LoroValue::from(v.clone()))?,
                    }
                }
            }
            "text" => {
                let text = map.insert_container("text", LoroText::new())?;
                text.insert(0, value.as_str().unwrap_or_default())?;
            }
            "children" => {
                let list = map.insert_container("children", LoroMovableList::new())?;
                append(&list, value.as_array().map(Vec::as_slice).unwrap_or_default())?;
            }
            _ => map.insert(key, LoroValue::from(value.clone()))?,
        }
    }
    Ok(())
}

fn append(list: &LoroMovableList, nodes: &[Value]) -> Result<()> {
    for node in nodes {
        let map = list.insert_container(list.len(), LoroMap::new())?;
        if let Some(node) = node.as_object() {
            fill(&map, node)?;
        }
    }
    Ok(())
}

fn root_children(doc: &LoroDoc) -> Result<LoroMovableList> {
    let root = doc.get_map("root");
    match root.get("children") {
        Some(ValueOrContainer::Container(Container::MovableList(list))) => Ok(list),
        _ => Ok(root.insert_container("children", LoroMovableList::new())?),
    }
}

/// Writes markdown into a document: in place of what is there, or after it.
pub fn write(doc: &LoroDoc, markdown: &str, append_to_end: bool) -> Result<()> {
    if doc.oplog_vv().is_empty() {
        doc.import(GOLDEN)?;
    }
    let children = root_children(doc)?;
    let new = nodes(markdown);
    // A new document is one empty paragraph, which the text takes the place of.
    let empty = children.len() == 1
        && serde_json::to_value(children.get_deep_value())?[0]["children"]
            .as_array()
            .is_some_and(Vec::is_empty);
    if !new.is_empty() && (!append_to_end || empty) {
        children.delete(0, children.len())?;
    } else if new.is_empty() && !append_to_end {
        children.delete(0, children.len())?;
        append(&children, &[paragraph(Vec::new())])?;
        return Ok(());
    }
    append(&children, &new)
}

/// The text pieces of a document, in reading order.
fn texts(map: &LoroMap, out: &mut Vec<LoroText>) {
    if let Some(ValueOrContainer::Container(Container::Text(text))) = map.get("text") {
        out.push(text);
    }
    if let Some(ValueOrContainer::Container(Container::MovableList(list))) = map.get("children") {
        for i in 0..list.len() {
            if let Some(ValueOrContainer::Container(Container::Map(child))) = list.get(i) {
                texts(&child, out);
            }
        }
    }
}

/// Replaces words that stand once in the document and in one piece of equal formatting; all else
/// stays as it was. Returns how often they were found.
pub fn replace(doc: &LoroDoc, old: &str, new: &str) -> Result<usize> {
    let mut all = Vec::new();
    texts(&doc.get_map("root"), &mut all);
    let found: Vec<(LoroText, usize)> = all
        .iter()
        .flat_map(|text| {
            let value = text.to_string();
            value
                .match_indices(old)
                .map(|(at, _)| (text.clone(), value[..at].chars().count()))
                .collect::<Vec<_>>()
        })
        .collect();
    if let [(text, at)] = &found[..] {
        text.delete(*at, old.chars().count())?;
        text.insert(*at, new)?;
    }
    Ok(found.len())
}

// ---- reading ----

fn inline(node: &Value) -> String {
    let children = || {
        node["children"]
            .as_array()
            .map(|c| c.iter().map(inline).collect::<String>())
            .unwrap_or_default()
    };
    match node["type"].as_str().unwrap_or_default() {
        "text" => {
            let mut text = node["text"].as_str().unwrap_or_default().to_owned();
            let format = node["format"].as_u64().unwrap_or(0);
            if !text.trim().is_empty() {
                for (bit, mark) in [(CODE, "`"), (STRIKE, "~~"), (ITALIC, "*"), (BOLD, "**")] {
                    if format & bit != 0 {
                        text = format!("{mark}{text}{mark}");
                    }
                }
            }
            text
        }
        "linebreak" => "\n".into(),
        "link" | "autolink" => format!("[{}]({})", children(), node["url"].as_str().unwrap_or_default()),
        "image" => format!(
            "![{}]({})",
            node["alt"].as_str().unwrap_or_default(),
            node["url"].as_str().or(node["src"].as_str()).unwrap_or_default()
        ),
        _ => {
            // Mentions and other chips carry their own words.
            let words = ["documentName", "name", "displayName", "email", "date", "equation"]
                .iter()
                .find_map(|k| node[*k].as_str().filter(|s| !s.is_empty()));
            match words {
                Some(words) if node["type"].as_str().is_some_and(|t| t.contains("mention")) => format!("@{words}"),
                Some(words) => words.to_owned(),
                None => children(),
            }
        }
    }
}

fn block(node: &Value, out: &mut String, depth: usize) {
    let kids = node["children"].as_array().map(Vec::as_slice).unwrap_or_default();
    let line = || kids.iter().map(inline).collect::<String>();
    match node["type"].as_str().unwrap_or_default() {
        "heading" => {
            let level = node["tag"].as_str().and_then(|t| t[1..].parse::<usize>().ok()).unwrap_or(1);
            *out += &format!("{} {}\n\n", "#".repeat(level), line());
        }
        "quote" => {
            for l in line().lines() {
                *out += &format!("> {l}\n");
            }
            out.push('\n');
        }
        "custom-code" | "code" => {
            let language = node["language"].as_str().unwrap_or_default();
            let text: String = kids.iter().map(|k| match k["type"].as_str() {
                Some("linebreak") => "\n".to_owned(),
                _ => k["text"].as_str().unwrap_or_default().to_owned(),
            }).collect();
            *out += &format!("```{language}\n{text}\n```\n\n");
        }
        "task-list" | "list" => {
            let kind = node["listType"].as_str().unwrap_or("bullet");
            for item in kids {
                let parts = item["children"].as_array().map(Vec::as_slice).unwrap_or_default();
                if parts.first().is_some_and(|c| matches!(c["type"].as_str(), Some("task-list" | "list"))) {
                    block(&parts[0], out, depth + 1);
                    continue;
                }
                let mark = match kind {
                    "number" => format!("{}. ", item["value"].as_u64().unwrap_or(1)),
                    "check" if item["checked"].as_bool() == Some(true) => "- [x] ".into(),
                    "check" => "- [ ] ".into(),
                    _ => "- ".into(),
                };
                *out += &format!("{}{mark}{}\n", "  ".repeat(depth), parts.iter().map(inline).collect::<String>());
            }
            if depth == 0 {
                out.push('\n');
            }
        }
        "table" => {
            for (i, row) in kids.iter().enumerate() {
                let cells: Vec<String> = row["children"].as_array().into_iter().flatten().map(|cell| {
                    let mut text = String::new();
                    for child in cell["children"].as_array().into_iter().flatten() {
                        block(child, &mut text, 0);
                    }
                    text.trim().replace('\n', " ").replace('|', "\\|")
                }).collect();
                *out += &format!("| {} |\n", cells.join(" | "));
                if i == 0 {
                    *out += &format!("|{}\n", " --- |".repeat(cells.len()));
                }
            }
            out.push('\n');
        }
        "horizontalrule" => *out += "---\n\n",
        "paragraph" => *out += &format!("{}\n\n", line()),
        _ => {
            let text = inline(node);
            if !text.is_empty() {
                *out += &format!("{text}\n\n");
            }
        }
    }
}

/// A document's text as markdown.
pub fn to_markdown(json: &Value) -> String {
    let mut out = String::new();
    for node in json["root"]["children"].as_array().into_iter().flatten() {
        block(node, &mut out, 0);
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_goes_in_and_comes_back() {
        let markdown = "# Title\n\nHello **bold** and *it* ~~no~~ `code` [link](https://example.com).\n\n\
                        - one\n- two\n  - nested\n\n1. first\n\n- [ ] open\n- [x] done\n\n> quote\n\n\
                        ```js\nconst a = 1;\nconst b = 2;\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n---\n\nlast";
        let doc = LoroDoc::new();
        write(&doc, markdown, false).unwrap();
        let back = to_markdown(&serde_json::to_value(doc.get_deep_value()).unwrap());
        // A list after a list of another kind stays a list; spacing may differ.
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(flat(&back), flat(markdown));
        write(&doc, "more", true).unwrap();
        let back = to_markdown(&serde_json::to_value(doc.get_deep_value()).unwrap());
        assert!(back.ends_with("last\n\nmore"), "{back}");
    }
}

//! Files attached to a chat message — dropped on the chat, pasted or picked with the paperclip. They go to the model
//! with that question (text files as text, images as image parts for models that can see them) and are never copied
//! into the project. The session keeps their names; their contents stay in memory, for the follow-up questions, until
//! the gateway stops.

use crate::errors::{validation, ApiResult};
use crate::llm::TurnImage;
use crate::types::ChatAttachment;
use crate::util::take;
use base64::Engine;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

pub const MAX_FILES: usize = 10;
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
/// Characters of one text file the model gets: a quarter from the start and the rest from the end (a log ends with
/// the error). The chat (Chat.tsx) cuts the same way before sending.
pub const TEXT_CAP: usize = 60_000;
/// Characters of attached text in one message.
pub const TEXT_BUDGET: usize = 160_000;
/// Attachments kept in memory for follow-up questions (oldest dropped first).
const CACHE_BYTES: usize = 48 * 1024 * 1024;
/// Images of this many recent user messages go to the model again; older ones are named only.
pub const IMAGE_TURNS: usize = 2;
/// Starts the attached files' part of a user turn.
pub const BLOCK_HEAD: &str = "\n\n[Files attached to this message — not in the project]";
const BLOCK_NOTE: &str = "(The user dropped or pasted these into the chat. They are not project files: don't look for them with tools.)";
pub const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];
const KINDS: &[&str] = &["text", "image", "pdf", "file"];

/// One attachment as the chat sends it.
#[derive(Debug, Clone, Default)]
pub struct Upload {
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub mime: Option<String>,
    pub text: Option<String>,
    /// Base64 bytes (images).
    pub data: Option<String>,
    /// The chat already cut the text to `TEXT_CAP`.
    pub truncated: bool,
}

/// The `attachments` of a send request, checked: at most 10 files, 10 MB each, 25 MB in all.
pub fn parse(body: &Value) -> ApiResult<Vec<Upload>> {
    let arr = match body.get("attachments") {
        None | Some(Value::Null) => return Ok(vec![]),
        Some(Value::Array(a)) => a,
        Some(_) => return Err(validation("attachments: Invalid input: expected array")),
    };
    if arr.len() > MAX_FILES {
        return Err(validation(format!("attachments: Too big: at most {MAX_FILES} files per message")));
    }
    let mut total = 0u64;
    let mut out: Vec<Upload> = vec![];
    for (i, a) in arr.iter().enumerate() {
        let raw = a["name"].as_str().map(str::trim).unwrap_or("");
        // A name, never a path: nothing here is written anywhere.
        let name = raw.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string();
        if name.is_empty() || name.chars().count() > 255 {
            return Err(validation(format!("attachments.{i}.name: a file name of 1–255 characters is required")));
        }
        let kind = a["kind"].as_str().unwrap_or("file").to_string();
        if !KINDS.contains(&kind.as_str()) {
            return Err(validation(format!("attachments.{i}.kind: expected one of {}", KINDS.join(", "))));
        }
        let text = a["text"].as_str().map(str::to_string);
        let data = a["data"].as_str().map(|d| d.trim().to_string());
        let mime = a["mime"].as_str().map(|m| m.to_lowercase());
        let mut size = a["size"].as_u64().unwrap_or(0);
        if kind == "text" && text.is_none() {
            return Err(validation(format!("attachments.{i}.text: {name} has no text")));
        }
        if kind == "image" {
            if !mime.as_deref().is_some_and(|m| IMAGE_TYPES.contains(&m)) {
                return Err(validation(format!("attachments.{i}.mime: {name} must be a PNG, JPEG, GIF or WebP image")));
            }
            let bytes = data.as_deref().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok());
            let Some(bytes) = bytes.filter(|b| !b.is_empty()) else {
                return Err(validation(format!("attachments.{i}.data: {name} isn't a readable image")));
            };
            size = size.max(bytes.len() as u64);
        }
        if let Some(t) = &text {
            size = size.max(t.len() as u64);
        }
        if size > MAX_FILE_BYTES {
            return Err(validation(format!("attachments.{i}: {name} is larger than {}", human_size(MAX_FILE_BYTES))));
        }
        total += size;
        if total > MAX_TOTAL_BYTES {
            return Err(validation(format!("attachments: more than {} in one message", human_size(MAX_TOTAL_BYTES))));
        }
        // The same name twice: the later one wins (the chat does the same).
        out.retain(|u| u.name != name);
        let (text, data) = (if kind == "text" { text } else { None }, if kind == "image" { data } else { None });
        out.push(Upload { name, kind, size, mime, text, data, truncated: a["truncated"] == true });
    }
    Ok(out)
}

/// At most `cap` characters: a quarter from the start, the rest from the end, with a line saying how much was cut.
pub fn clip(text: &str, cap: usize) -> (String, bool) {
    let n = text.chars().count();
    if n <= cap {
        return (text.to_string(), false);
    }
    let head = cap / 4;
    (format!("{}\n… [{} characters cut] …\n{}", take(text, head), n - cap, crate::util::tail(text, cap - head)), true)
}

pub fn human_size(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)).replace(".0 MB", " MB")
    } else if n >= 1024 {
        format!("{} KB", n.div_ceil(1024))
    } else {
        format!("{n} B")
    }
}

/// What the model gets for one message's attachments, and what the session keeps of them.
#[derive(Debug, Clone, Default)]
pub struct Prepared {
    pub meta: Vec<ChatAttachment>,
    pub entry: Entry,
}

/// The attachments' part of a user turn: the text block (after the user's words) and the images.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub block: String,
    pub images: Vec<TurnImage>,
}

pub fn prepare(uploads: Vec<Upload>) -> Prepared {
    let mut budget = TEXT_BUDGET;
    let mut meta = vec![];
    let mut lines: Vec<String> = vec![];
    let mut images = vec![];
    for u in uploads {
        let size = human_size(u.size);
        let mut note: Option<&str> = None;
        match u.kind.as_str() {
            "text" => {
                let cap = TEXT_CAP.min(budget);
                if cap < 2_000 {
                    note = Some("not-read");
                    lines.push(format!("--- {} (text, {size}) ---\n(Not included: too much attached text in one message.)", u.name));
                } else {
                    let (t, cut) = clip(u.text.as_deref().unwrap_or(""), cap);
                    budget -= t.chars().count().min(budget);
                    if cut || u.truncated {
                        note = Some("truncated");
                    }
                    lines.push(format!("--- {} (text, {size}{}) ---\n{t}", u.name, if note.is_some() { ", cut to its start and end" } else { "" }));
                }
            }
            "image" => {
                lines.push(format!("--- {} (image, {size}) ---", u.name));
                images.push(TurnImage { name: u.name.clone(), mime: u.mime.clone().unwrap_or_else(|| "image/png".into()), data: u.data.clone().unwrap_or_default() });
            }
            kind => {
                note = Some("not-read");
                let what = if kind == "pdf" { "KOY doesn't read PDFs yet" } else { "KOY can't read this kind of file" };
                lines.push(format!("--- {} ({kind}, {size}) ---\n(Attached only: {what}, so only its name is here. Ask the user to paste the part that matters if you need it.)", u.name));
            }
        }
        meta.push(ChatAttachment { name: u.name, kind: u.kind, size: u.size, note: note.map(str::to_string) });
    }
    let block = if lines.is_empty() { String::new() } else { format!("{BLOCK_HEAD}\n{BLOCK_NOTE}\n{}", lines.join("\n")) };
    Prepared { meta, entry: Entry { block, images } }
}

/// The attachments of recent messages, by message id, for the follow-up questions.
#[derive(Default)]
pub struct Cache {
    by_msg: HashMap<String, Entry>,
    order: VecDeque<String>,
    bytes: usize,
}
fn weight(e: &Entry) -> usize {
    e.block.len() + e.images.iter().map(|i| i.data.len()).sum::<usize>()
}
impl Cache {
    pub fn put(&mut self, msg_id: &str, e: Entry) {
        self.bytes += weight(&e);
        if let Some(old) = self.by_msg.insert(msg_id.to_string(), e) {
            self.bytes -= weight(&old);
        } else {
            self.order.push_back(msg_id.to_string());
        }
        while self.bytes > CACHE_BYTES && self.order.len() > 1 {
            let Some(id) = self.order.pop_front() else { break };
            if let Some(old) = self.by_msg.remove(&id) {
                self.bytes -= weight(&old);
            }
        }
    }
    pub fn get(&self, msg_id: &str) -> Option<&Entry> {
        self.by_msg.get(msg_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png() -> String {
        base64::engine::general_purpose::STANDARD.encode([0x89, b'P', b'N', b'G', 1, 2, 3])
    }

    #[test]
    fn checks_the_attachments_of_a_message() {
        assert!(parse(&json!({ "text": "hi" })).unwrap().is_empty());
        let ok = parse(&json!({ "attachments": [
            { "name": "logs/vite.log", "kind": "text", "size": 12, "text": "ERROR boom" },
            { "name": "shot.png", "kind": "image", "mime": "image/png", "size": 7, "data": png() },
            { "name": "report.pdf", "kind": "pdf", "size": 2048, "data": "ignored" },
        ] }))
        .unwrap();
        assert_eq!(ok.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["vite.log", "shot.png", "report.pdf"]);
        assert!(ok[2].data.is_none(), "only images carry bytes");

        let err = |v: Value| parse(&json!({ "attachments": v })).unwrap_err().message;
        let eleven: Vec<Value> = (0..11).map(|i| json!({ "name": format!("{i}.txt"), "kind": "text", "text": "x" })).collect();
        assert!(err(json!(eleven)).contains("at most 10 files"));
        assert!(err(json!([{ "name": "", "kind": "text", "text": "x" }])).contains("file name"));
        assert!(err(json!([{ "name": "a.bin", "kind": "exe" }])).contains("expected one of"));
        assert!(err(json!([{ "name": "a.txt", "kind": "text" }])).contains("has no text"));
        assert!(err(json!([{ "name": "a.svg", "kind": "image", "mime": "image/svg+xml", "data": png() }])).contains("PNG, JPEG, GIF or WebP"));
        assert!(err(json!([{ "name": "a.png", "kind": "image", "mime": "image/png", "data": "not base64!" }])).contains("isn't a readable image"));
        assert!(err(json!([{ "name": "big.pdf", "kind": "pdf", "size": MAX_FILE_BYTES + 1 }])).contains("big.pdf is larger than 10 MB"));
        let three: Vec<Value> = (0..3).map(|i| json!({ "name": format!("{i}.pdf"), "kind": "pdf", "size": 9 * 1024 * 1024 })).collect();
        assert!(err(json!(three)).contains("more than 25 MB"));
    }

    #[test]
    fn long_text_keeps_its_start_and_end() {
        let log: String = (0..10_000).map(|i| format!("line {i}\n")).collect();
        let (t, cut) = clip(&log, 1_000);
        assert!(cut && t.starts_with("line 0\n") && t.ends_with("line 9999\n"));
        assert!(t.contains("characters cut"));
        assert_eq!(clip("short", 1_000), ("short".to_string(), false));
    }

    #[test]
    fn text_goes_in_the_turn_images_as_parts_and_other_files_by_name() {
        let p = prepare(vec![
            Upload { name: "vite.log".into(), kind: "text".into(), size: 10, text: Some("ERROR boom".into()), ..Default::default() },
            Upload { name: "shot.png".into(), kind: "image".into(), size: 7, mime: Some("image/png".into()), data: Some(png()), ..Default::default() },
            Upload { name: "report.pdf".into(), kind: "pdf".into(), size: 2048, ..Default::default() },
            Upload { name: "huge.log".into(), kind: "text".into(), size: 200_000, text: Some("x".repeat(200_000)), ..Default::default() },
        ]);
        assert!(p.entry.block.starts_with(BLOCK_HEAD));
        assert!(p.entry.block.contains("--- vite.log (text, 10 B) ---\nERROR boom"));
        assert!(p.entry.block.contains("--- shot.png (image, 7 B) ---"));
        assert!(p.entry.block.contains("--- report.pdf (pdf, 2 KB) ---\n(Attached only: KOY doesn't read PDFs yet"));
        assert!(p.entry.block.contains("--- huge.log (text, 196 KB, cut to its start and end) ---"));
        assert_eq!(p.entry.images.len(), 1);
        assert_eq!((p.entry.images[0].name.as_str(), p.entry.images[0].mime.as_str()), ("shot.png", "image/png"));
        let notes: Vec<Option<&str>> = p.meta.iter().map(|m| m.note.as_deref()).collect();
        assert_eq!(notes, [None, None, Some("not-read"), Some("truncated")]);
    }

    #[test]
    fn too_much_text_in_one_message_is_left_out() {
        let big = || Upload { name: "a.log".into(), kind: "text".into(), size: 70_000, text: Some("y".repeat(70_000)), ..Default::default() };
        let p = prepare(vec![big(), big(), big(), big()]);
        let notes: Vec<Option<&str>> = p.meta.iter().map(|m| m.note.as_deref()).collect();
        // 60K + 60K + 40K (the rest of the budget), then nothing.
        assert_eq!(notes, [Some("truncated"), Some("truncated"), Some("truncated"), Some("not-read")]);
    }

    #[test]
    fn the_cache_forgets_the_oldest_first() {
        let mut c = Cache::default();
        let e = |n: usize| Entry { block: "x".repeat(n), images: vec![] };
        c.put("m-1", e(CACHE_BYTES / 2));
        c.put("m-2", e(CACHE_BYTES / 2));
        c.put("m-3", e(10));
        assert!(c.get("m-1").is_none() && c.get("m-2").is_some() && c.get("m-3").is_some());
        c.put("m-3", e(20));
        assert_eq!(c.get("m-3").unwrap().block.len(), 20);
    }
}

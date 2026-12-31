//! Watches open agents' transcripts for messages they send each other and images they link to.

use crate::images::mentions_image;
use crate::sessions::{clean_title, config_dir, projects_dir};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub enum Event {
    /// The agent sent a message, or handed a task to a subagent.
    Sent { msg_id: Option<String>, to: String, text: String },
    Received { msg_id: String, from: String, from_pid: Option<u64>, text: String },
    /// The agent said something that names an image, or wrote one.
    Image { text: String, dir: Option<String> },
}

/// Turns transcript lines into events.
#[derive(Default)]
struct Parser {
    /// SendMessage calls whose result isn't in yet: tool use id -> (to, text).
    pending: HashMap<String, (String, String)>,
    /// Images being written, until the file is there: tool use id -> path.
    writing: HashMap<String, String>,
    /// A message can be logged twice: once queued, once delivered.
    received: HashSet<String>,
}

impl Parser {
    fn line(&mut self, line: &str) -> Vec<Event> {
        let mut out = Vec::new();
        // Cheap pre-filter: most lines are large and irrelevant.
        let from_agent = line.contains("\"type\":\"assistant\"");
        let relevant = (from_agent && mentions_image(line))
            || line.contains("\"SendMessage\"")
            || line.contains("\"name\":\"Agent\"")
            || line.contains("\"kind\":\"peer\"")
            || self.pending.keys().chain(self.writing.keys()).any(|id| line.contains(id.as_str()));
        if !relevant {
            return out;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return out };
        let str_at = |v: &Value, p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_owned);

        for origin in ["/origin", "/attachment/origin"].iter().filter_map(|p| v.pointer(p)) {
            if str_at(origin, "/kind").as_deref() != Some("peer") {
                continue;
            }
            let Some(msg_id) = str_at(origin, "/msg_id") else { continue };
            if self.received.insert(msg_id.clone()) {
                out.push(Event::Received {
                    msg_id,
                    from: str_at(origin, "/name").unwrap_or_else(|| "another agent".into()),
                    from_pid: origin.get("verifiedPeerPid").and_then(Value::as_u64),
                    text: clean_title(&str_at(origin, "/body").unwrap_or_default()),
                });
            }
        }

        let own = from_agent && v.get("isSidechain").and_then(Value::as_bool) != Some(true);
        let dir = str_at(&v, "/cwd");
        for part in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
            match (str_at(part, "/type").as_deref(), str_at(part, "/name").as_deref()) {
                (Some("tool_use"), Some("SendMessage")) => {
                    let text = str_at(part, "/input/summary").or_else(|| str_at(part, "/input/message")).unwrap_or_default();
                    if let (Some(id), Some(to)) = (str_at(part, "/id"), str_at(part, "/input/to")) {
                        self.pending.insert(id, (to, clean_title(&text)));
                    }
                }
                (Some("tool_use"), Some("Agent")) => out.push(Event::Sent {
                    msg_id: None,
                    to: "subagent".into(),
                    text: clean_title(&str_at(part, "/input/description").unwrap_or_default()),
                }),
                (Some("text"), _) if own => {
                    let text = str_at(part, "/text").filter(|t| mentions_image(t));
                    out.extend(text.map(|text| Event::Image { text, dir: dir.clone() }));
                }
                (Some("tool_use"), Some("Write")) if own => {
                    let path = str_at(part, "/input/file_path").filter(|p| mentions_image(p));
                    if let (Some(id), Some(path)) = (str_at(part, "/id"), path) {
                        self.writing.insert(id, path);
                    }
                }
                (Some("tool_result"), _) => {
                    let wrote = str_at(part, "/tool_use_id").and_then(|id| self.writing.remove(&id));
                    let failed = part.get("is_error").and_then(Value::as_bool) == Some(true);
                    if let Some(text) = wrote.filter(|_| !failed) {
                        out.push(Event::Image { text, dir: dir.clone() });
                    }
                    let sent = str_at(part, "/tool_use_id").and_then(|id| self.pending.remove(&id));
                    let ok = v.pointer("/toolUseResult/success").and_then(Value::as_bool) == Some(true);
                    if let (Some((to, text)), true) = (sent, ok) {
                        out.push(Event::Sent { msg_id: str_at(&v, "/toolUseResult/msg_id"), to, text });
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Follows one session's transcript from the moment its pane opened.
pub struct Tail {
    session_id: String,
    path: Option<PathBuf>,
    pos: u64,
    parser: Parser,
}

impl Tail {
    pub fn new(session_id: &str) -> Tail {
        let path = find_transcript(session_id);
        // Resumed sessions already have history; only new messages matter.
        let pos = path.as_ref().and_then(|p| p.metadata().ok()).map_or(0, |m| m.len());
        Tail { session_id: session_id.to_owned(), path, pos, parser: Parser::default() }
    }

    pub fn poll(&mut self) -> Vec<Event> {
        if self.path.is_none() {
            self.path = find_transcript(&self.session_id);
        }
        self.read_new().unwrap_or_default()
    }

    fn read_new(&mut self) -> Option<Vec<Event>> {
        let path = self.path.as_ref()?;
        let len = path.metadata().ok()?.len();
        if len <= self.pos {
            return None;
        }
        let mut f = File::open(path).ok()?;
        f.seek(SeekFrom::Start(self.pos)).ok()?;
        let mut buf = Vec::new();
        f.take(len - self.pos).read_to_end(&mut buf).ok()?;
        // Leave a half-written last line for next time.
        let end = buf.iter().rposition(|b| *b == b'\n')? + 1;
        self.pos += end as u64;
        let text = String::from_utf8_lossy(&buf[..end]);
        Some(text.lines().flat_map(|l| self.parser.line(l)).collect())
    }
}

fn find_transcript(session_id: &str) -> Option<PathBuf> {
    let file = format!("{session_id}.jsonl");
    std::fs::read_dir(projects_dir()).ok()?.flatten().map(|d| d.path().join(&file)).find(|p| p.is_file())
}

/// A running Claude, from its `sessions/<pid>.json`.
pub struct Peer {
    pub pid: u64,
    pub session_id: String,
    pub name: String,
}

pub fn peers() -> Vec<Peer> {
    let Ok(files) = std::fs::read_dir(config_dir().join("sessions")) else { return vec![] };
    files
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
            Some(Peer {
                pid: v.get("pid")?.as_u64()?,
                session_id: v.get("sessionId")?.as_str()?.to_owned(),
                name: v.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

/// Drops the ` [ref]` agents add to a name when it is ambiguous.
pub fn bare_name(to: &str) -> &str {
    match to.rsplit_once(" [") {
        Some((name, r)) if r.ends_with(']') => name,
        _ => to,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_only_once_confirmed() {
        let mut p = Parser::default();
        let call = r#"{"message":{"content":[{"type":"tool_use","id":"t1","name":"SendMessage","input":{"to":"B","summary":"hi","message":"long"}}]}}"#;
        let result = r#"{"message":{"content":[{"type":"tool_result","tool_use_id":"t1"}]},"toolUseResult":{"success":true,"msg_id":"m1"}}"#;
        assert!(p.line(call).is_empty());
        assert_eq!(p.line(result), [Event::Sent { msg_id: Some("m1".into()), to: "B".into(), text: "hi".into() }]);
        assert!(p.line(result).is_empty());
        p.line(call);
        assert!(p.line(&result.replace("true", "false")).is_empty());
    }

    #[test]
    fn received_once() {
        let mut p = Parser::default();
        let origin = r#""origin":{"kind":"peer","msg_id":"m1","name":"A","verifiedPeerPid":7,"body":"hello\nmore"}"#;
        let got = p.line(&format!(r#"{{"attachment":{{{origin}}}}}"#));
        assert_eq!(got, [Event::Received { msg_id: "m1".into(), from: "A".into(), from_pid: Some(7), text: "hello".into() }]);
        assert!(p.line(&format!("{{{origin}}}")).is_empty());
    }

    #[test]
    fn images_the_agent_names_or_writes() {
        let mut p = Parser::default();
        let said = r#"{"type":"assistant","cwd":"/w","message":{"content":[{"type":"text","text":"See a.png"}]}}"#;
        assert_eq!(p.line(said), [Event::Image { text: "See a.png".into(), dir: Some("/w".into()) }]);
        assert!(p.line(&said.replace("assistant", "user")).is_empty());
        assert!(p.line(&said.replace("\"cwd\"", "\"isSidechain\":true,\"cwd\"")).is_empty());
        let read = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"r","name":"Read","input":{"file_path":"/w/b.png"}}]}}"#;
        assert!(p.line(read).is_empty());
        let write = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"/w/b.svg"}}]}}"#;
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"w1"}]}}"#;
        assert!(p.line(write).is_empty());
        assert_eq!(p.line(result), [Event::Image { text: "/w/b.svg".into(), dir: None }]);
        p.line(write);
        assert!(p.line(&result.replace("\"w1\"", "\"w1\",\"is_error\":true")).is_empty());
    }

    #[test]
    fn names() {
        assert_eq!(bare_name("worker [3fa9c1]"), "worker");
        assert_eq!(bare_name("worker"), "worker");
    }
}

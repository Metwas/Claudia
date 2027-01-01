//! Discovers Claude Code sessions from ~/.claude/projects/*/*.jsonl.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

#[derive(Clone, PartialEq)]
pub struct Session {
    pub id: String,
    /// The session's .jsonl transcript.
    pub path: PathBuf,
    pub cwd: String,
    pub title: String,
    pub branch: String,
    pub modified: SystemTime,
    pub messages: usize,
    pub dir_exists: bool,
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".claude"))
}

pub fn projects_dir() -> PathBuf {
    config_dir().join("projects")
}

fn text_of(content: &serde_json::Value) -> Option<String> {
    match content {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(parts) => parts.iter().find_map(|p| {
            (p.get("type")?.as_str()? == "text")
                .then(|| p.get("text")?.as_str().map(str::to_owned))
                .flatten()
        }),
        _ => None,
    }
}

pub fn clean_title(s: &str) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('<'))
        .unwrap_or("");
    let mut t: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        t.push('…');
    }
    t
}

type Cache = HashMap<PathBuf, (SystemTime, u64, Option<Session>)>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

/// Transcripts can be hundreds of MB, so only reread ones that changed.
fn cached_session(path: &Path) -> Option<Session> {
    let meta = path.metadata().ok()?;
    let (mtime, len) = (meta.modified().ok()?, meta.len());
    let hit = match CACHE.lock().unwrap().get(path) {
        Some((m, l, s)) if *m == mtime && *l == len => Some(s.clone()),
        _ => None,
    };
    if let Some(mut s) = hit {
        if let Some(s) = &mut s {
            s.dir_exists = Path::new(&s.cwd).is_dir();
        }
        return s;
    }
    let s = parse_session(path);
    CACHE.lock().unwrap().insert(path.to_owned(), (mtime, len, s.clone()));
    s
}

fn parse_session(path: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?.to_owned();
    let modified = path.metadata().ok()?.modified().ok()?;
    let reader = BufReader::new(File::open(path).ok()?);

    let (mut cwd, mut branch) = (String::new(), String::new());
    let (mut custom, mut ai, mut first_prompt) = (None, None, None);
    let mut messages = 0;

    for line in reader.lines().map_while(Result::ok) {
        // Cheap pre-filter so we don't JSON-parse huge tool-output lines needlessly.
        let interesting = line.contains("\"type\":\"user\"")
            || line.contains("\"type\":\"assistant\"")
            || line.contains("-title\"");
        if !interesting {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match ty {
            "custom-title" => custom = v.get("customTitle").and_then(|t| t.as_str()).map(str::to_owned),
            "ai-title" => ai = v.get("aiTitle").and_then(|t| t.as_str()).map(str::to_owned),
            "summary" => {
                if ai.is_none() {
                    ai = v.get("summary").and_then(|t| t.as_str()).map(str::to_owned)
                }
            }
            "user" | "assistant" => {
                if v.get("isSidechain").and_then(|b| b.as_bool()) == Some(true) {
                    continue;
                }
                messages += 1;
                if cwd.is_empty() {
                    if let Some(c) = v.get("cwd").and_then(|c| c.as_str()) {
                        cwd = c.to_owned();
                    }
                }
                if let Some(b) = v.get("gitBranch").and_then(|c| c.as_str()) {
                    branch = b.to_owned();
                }
                if ty == "user" && first_prompt.is_none() && v.get("isMeta").is_none() {
                    if let Some(t) = v.pointer("/message/content").and_then(text_of) {
                        let t = clean_title(&t);
                        if !t.is_empty() {
                            first_prompt = Some(t);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if messages == 0 || cwd.is_empty() {
        return None;
    }
    let title = custom.or(ai).or(first_prompt).unwrap_or_else(|| "(untitled)".into());
    let dir_exists = Path::new(&cwd).is_dir();
    Some(Session { id, path: path.to_owned(), cwd, title, branch, modified, messages, dir_exists })
}

pub fn scan() -> Vec<Session> {
    let mut out = Vec::new();
    let Ok(projects) = std::fs::read_dir(projects_dir()) else { return out };
    for proj in projects.flatten() {
        let Ok(files) = std::fs::read_dir(proj.path()) else { continue };
        for f in files.flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "jsonl") {
                if let Some(s) = cached_session(&p) {
                    out.push(s);
                }
            }
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// Sessions gathered by folder, keeping their order otherwise. With the newest
/// first, as `scan` returns them, so are the folders.
pub fn by_folder(sessions: &[Session]) -> Vec<&Session> {
    let mut place = HashMap::new();
    for s in sessions {
        let next = place.len();
        place.entry(s.cwd.as_str()).or_insert(next);
    }
    let mut out: Vec<&Session> = sessions.iter().collect();
    out.sort_by_key(|s| place[s.cwd.as_str()]); // stable
    out
}

pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        86400..=2_591_999 => format!("{}d ago", s / 86400),
        _ => format!("{}mo ago", s / 2_592_000),
    }
}

pub fn short_path(p: &str) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(h.to_str()?).map(str::to_owned)) {
        Some(rest) if rest.is_empty() => "~".into(),
        Some(rest) => format!("~{rest}"),
        None => p.to_owned(),
    }
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_by_folder_newest_first() {
        let s = |id: &str, cwd: &str| super::Session {
            id: id.into(),
            path: Default::default(),
            cwd: cwd.into(),
            title: String::new(),
            branch: String::new(),
            modified: std::time::UNIX_EPOCH,
            messages: 1,
            dir_exists: true,
        };
        let all = [s("1", "/b"), s("2", "/a"), s("3", "/b"), s("4", "/c"), s("5", "/a")];
        let ids: Vec<&str> = super::by_folder(&all).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["1", "3", "2", "5", "4"]);
    }

    #[test]
    #[ignore = "timing check against real sessions"]
    fn rescan_speed() {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let n = super::scan().len();
            println!("{n} sessions in {:?}", t.elapsed());
        }
    }
}

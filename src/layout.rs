//! Remembers which sessions were split together, so they reopen together.

use crate::placement::Side;
use serde_json::{json, Value};
use std::path::PathBuf;

/// How a tab was divided between sessions.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(String),
    Split { vertical: bool, ratio: f64, start: Box<Node>, end: Box<Node> },
}

impl Node {
    pub fn leaves(&self) -> Vec<&str> {
        match self {
            Node::Leaf(id) => vec![id],
            Node::Split { start, end, .. } => [start.leaves(), end.leaves()].concat(),
        }
    }

    /// Drops the sessions `keep` rejects; their neighbours take the space.
    pub fn retain(self, keep: &dyn Fn(&str) -> bool) -> Option<Node> {
        match self {
            Node::Leaf(id) => keep(&id).then_some(Node::Leaf(id)),
            Node::Split { vertical, ratio, start, end } => match (start.retain(keep), end.retain(keep)) {
                (Some(s), Some(e)) => Some(Node::Split { vertical, ratio, start: s.into(), end: e.into() }),
                (s, e) => s.or(e),
            },
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Node::Leaf(id) => json!(id),
            Node::Split { vertical, ratio, start, end } => {
                json!({"vertical": vertical, "ratio": ratio, "start": start.to_json(), "end": end.to_json()})
            }
        }
    }

    fn from_json(v: &Value) -> Option<Node> {
        if let Some(id) = v.as_str() {
            return Some(Node::Leaf(id.to_owned()));
        }
        Some(Node::Split {
            vertical: v.get("vertical")?.as_bool()?,
            ratio: v.get("ratio")?.as_f64()?.clamp(0.1, 0.9),
            start: Node::from_json(v.get("start")?)?.into(),
            end: Node::from_json(v.get("end")?)?.into(),
        })
    }
}

/// Where a session sat when it was closed on its own, so it can return there.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub id: String,
    /// The sessions on the other half of its split.
    pub beside: Vec<String>,
    pub side: Side,
}

/// Enough for years of use, while keeping the file small.
const KEEP: usize = 200;

#[derive(Debug, Default, PartialEq)]
pub struct Layouts {
    /// Splits of two or more sessions, oldest first. A session is in at most one.
    groups: Vec<Node>,
    seats: Vec<Seat>,
}

impl Layouts {
    pub fn load() -> Layouts {
        std::fs::read_to_string(file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(|v| Layouts::from_json(&v))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let file = file();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Renamed into place, so a crash can't leave half a file.
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, self.to_json().to_string())?;
        std::fs::rename(&tmp, file)
    }

    pub fn group_of(&self, id: &str) -> Option<&Node> {
        self.groups.iter().find(|g| g.leaves().contains(&id))
    }

    /// Records the open tabs. Splits whose sessions are all closed are kept for
    /// next time; one with an open session is replaced by how things are now.
    /// Returns whether anything changed.
    pub fn update(&mut self, open: Vec<Node>) -> bool {
        let live: Vec<&str> = open.iter().flat_map(|n| n.leaves()).collect();
        let mut groups: Vec<Node> =
            self.groups.iter().filter(|g| !g.leaves().iter().any(|id| live.contains(id))).cloned().collect();
        groups.extend(open.iter().filter(|n| matches!(n, Node::Split { .. })).cloned());
        groups.drain(..groups.len().saturating_sub(KEEP));
        let changed = groups != self.groups;
        self.groups = groups;
        changed
    }

    pub fn leave_seat(&mut self, seat: Seat) {
        self.seats.retain(|s| s.id != seat.id);
        self.seats.push(seat);
        self.seats.drain(..self.seats.len().saturating_sub(KEEP));
    }

    /// Where `id` belongs next to one of the `open` sessions: which of them, and
    /// on which side of them.
    pub fn seat(&self, id: &str, open: &[String]) -> Option<(Vec<String>, Side)> {
        if let Some(seat) = self.seats.iter().find(|s| s.id == id) {
            let beside: Vec<String> = seat.beside.iter().filter(|b| open.contains(b)).cloned().collect();
            if !beside.is_empty() {
                return Some((beside, seat.side));
            }
        }
        // Or the other way round: the one that left its seat was reopened first.
        let other = self.seats.iter().rev().find(|s| open.contains(&s.id) && s.beside.iter().any(|b| b == id))?;
        Some((vec![other.id.clone()], Side::new(other.side.vertical(), !other.side.before())))
    }

    /// The user placed `id` somewhere themselves, so where it used to be no longer matters.
    pub fn forget_seat(&mut self, id: &str) {
        self.seats.retain(|s| s.id != id);
        for s in &mut self.seats {
            s.beside.retain(|b| b != id);
        }
        self.seats.retain(|s| !s.beside.is_empty());
    }

    fn to_json(&self) -> Value {
        json!({
            "groups": self.groups.iter().map(Node::to_json).collect::<Vec<_>>(),
            "seats": self.seats.iter().map(|s| json!({
                "id": s.id, "beside": s.beside, "vertical": s.side.vertical(), "before": s.side.before(),
            })).collect::<Vec<_>>(),
        })
    }

    fn from_json(v: &Value) -> Layouts {
        let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        let seat = |s: &Value| {
            let flag = |k: &str| s.get(k)?.as_bool();
            Some(Seat {
                id: s.get("id")?.as_str()?.to_owned(),
                beside: s.get("beside")?.as_array()?.iter().filter_map(|b| b.as_str().map(str::to_owned)).collect(),
                side: Side::new(flag("vertical")?, flag("before")?),
            })
        };
        Layouts {
            groups: list("groups").iter().filter_map(Node::from_json).collect(),
            seats: list("seats").iter().filter_map(seat).collect(),
        }
    }
}

fn file() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("claudia/layouts.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(id: &str) -> Node {
        Node::Leaf(id.into())
    }

    fn split(start: Node, end: Node) -> Node {
        Node::Split { vertical: false, ratio: 0.5, start: start.into(), end: end.into() }
    }

    #[test]
    fn closed_splits_are_kept_and_open_ones_replaced() {
        let mut l = Layouts::default();
        assert!(l.update(vec![split(leaf("a"), leaf("b"))]));
        assert!(!l.update(vec![])); // both closed: remembered
        assert!(l.group_of("b").is_some());
        assert!(!l.update(vec![leaf("c")])); // unrelated session
        assert!(l.group_of("a").is_some());
        // "a" now sits elsewhere, so the old split no longer holds.
        assert!(l.update(vec![split(leaf("a"), leaf("c"))]));
        assert!(l.group_of("b").is_none());
        assert_eq!(l.group_of("c").unwrap().leaves(), ["a", "c"]);
    }

    #[test]
    fn missing_sessions_leave_their_space() {
        let tree = split(leaf("a"), split(leaf("b"), leaf("c")));
        assert_eq!(tree.clone().retain(&|id| id != "b"), Some(split(leaf("a"), leaf("c"))));
        assert_eq!(tree.clone().retain(&|id| id == "c"), Some(leaf("c")));
        assert_eq!(tree.retain(&|_| false), None);
    }

    #[test]
    fn seats_work_in_either_order() {
        let mut l = Layouts::default();
        l.leave_seat(Seat { id: "b".into(), beside: vec!["a".into()], side: Side::Right });
        let open = |id: &str| vec![id.to_owned()];
        assert_eq!(l.seat("b", &open("a")), Some((open("a"), Side::Right)));
        assert_eq!(l.seat("a", &open("b")), Some((open("b"), Side::Left)));
        assert_eq!(l.seat("b", &open("x")), None);
        l.forget_seat("a");
        assert_eq!(l, Layouts::default());
    }

    #[test]
    fn json_round_trip() {
        let mut l = Layouts::default();
        l.update(vec![split(leaf("a"), split(leaf("b"), leaf("c")))]);
        l.leave_seat(Seat { id: "d".into(), beside: vec!["a".into()], side: Side::Top });
        assert_eq!(Layouts::from_json(&l.to_json()), l);
        assert_eq!(Layouts::from_json(&json!({"groups": [{"bad": 1}], "seats": 3})), Layouts::default());
    }
}

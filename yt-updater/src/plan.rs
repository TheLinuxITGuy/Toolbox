//! What would change. No network or GUI here, so it is easy to test.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
pub struct Rule {
    pub find: String,
    pub replace: String,
}

/// What to do to each text.
#[derive(Clone, PartialEq, Debug)]
pub enum Job {
    FindReplace {
        rules: Vec<Rule>,
        comments: bool,
    },
    /// The new text becomes the whole text. Empty leaves that kind alone.
    ReplaceAll {
        description: String,
        comment: String,
    },
}

impl Job {
    pub fn comments(&self) -> bool {
        match self {
            Self::FindReplace { comments, .. } => *comments,
            Self::ReplaceAll { comment, .. } => !comment.trim().is_empty(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::FindReplace { rules, .. } => rules.iter().all(|r| r.find.is_empty()),
            Self::ReplaceAll { description, .. } => {
                description.trim().is_empty() && !self.comments()
            }
        }
    }

    fn result(&self, kind: &Kind, before: &str) -> String {
        match self {
            Self::FindReplace { rules, .. } => apply_rules(before, rules),
            Self::ReplaceAll {
                description,
                comment,
            } => {
                let new = match kind {
                    Kind::Description => description,
                    Kind::Comment => comment,
                };
                if new.trim().is_empty() {
                    before.to_owned()
                } else {
                    new.clone()
                }
            }
        }
    }
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub enum Kind {
    Description,
    Comment,
}

#[derive(Serialize, Clone, Debug)]
pub struct Change {
    pub kind: Kind,
    /// Video ID for a description, comment ID for a comment.
    pub id: String,
    pub video_id: String,
    pub title: String,
    pub before: String,
    pub after: String,
    #[serde(skip)]
    pub selected: bool,
    /// Why it starts unticked.
    #[serde(skip)]
    pub note: Option<&'static str>,
}

impl Change {
    /// `None` when the job leaves the text alone.
    pub fn new(
        kind: Kind,
        id: &str,
        video_id: &str,
        title: &str,
        before: &str,
        job: &Job,
    ) -> Option<Self> {
        let after = job.result(&kind, before);
        (after != before).then(|| Self {
            kind,
            id: id.into(),
            video_id: video_id.into(),
            title: title.into(),
            before: before.into(),
            after,
            selected: true,
            note: None,
        })
    }

    /// Why YouTube would reject the new text.
    pub fn problem(&self) -> Option<&'static str> {
        if self.kind == Kind::Description && self.after.len() > 5000 {
            Some("new description is over 5000 bytes")
        } else if self.kind == Kind::Description && self.after.contains(['<', '>']) {
            Some("YouTube does not allow < or > in descriptions")
        } else if self.after.trim().is_empty() && self.kind == Kind::Comment {
            Some("a comment can't be empty")
        } else {
            None
        }
    }
}

/// Runs the rules in order. Running them again changes nothing when the
/// replacement contains the search text (for example when adding to a link).
pub fn apply_rules(text: &str, rules: &[Rule]) -> String {
    let mut text = text.to_owned();
    for Rule { find, replace } in rules {
        if find.is_empty() {
            continue;
        }
        text = if replace.contains(find.as_str()) {
            text.split(replace.as_str())
                .map(|part| part.replace(find.as_str(), replace))
                .collect::<Vec<_>>()
                .join(replace)
        } else {
            text.replace(find.as_str(), replace)
        };
    }
    text
}

/// The lines that differ, after dropping the matching start and end.
pub fn changed_lines<'a>(before: &'a str, after: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let a: Vec<_> = before.split('\n').collect();
    let b: Vec<_> = after.split('\n').collect();
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (
        a[start..a.len() - end].to_vec(),
        b[start..b.len() - end].to_vec(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(find: &str, replace: &str) -> Job {
        Job::FindReplace {
            rules: rule(find, replace),
            comments: true,
        }
    }

    #[test]
    fn replace_all_leaves_an_empty_kind_alone() {
        let all = Job::ReplaceAll {
            description: "whole new text".into(),
            comment: "  ".into(),
        };
        let change = |kind| Change::new(kind, "i", "v", "t", "old", &all);
        assert_eq!(change(Kind::Description).unwrap().after, "whole new text");
        assert!(change(Kind::Comment).is_none());
        assert!(!all.comments() && !all.is_empty());
    }

    fn rule(find: &str, replace: &str) -> Vec<Rule> {
        vec![Rule {
            find: find.into(),
            replace: replace.into(),
        }]
    }

    #[test]
    fn replacing_is_safe_to_repeat() {
        let r = rule("a.com", "a.com/x");
        let once = apply_rules("see a.com and a.com/x", &r);
        assert_eq!(once, "see a.com/x and a.com/x");
        assert_eq!(apply_rules(&once, &r), once);
        assert_eq!(apply_rules("abc", &rule("", "z")), "abc");
    }

    #[test]
    fn diff_shows_only_changed_lines() {
        assert_eq!(
            changed_lines("a\nold\nc", "a\nnew\nmore\nc"),
            (vec!["old"], vec!["new", "more"])
        );
    }

    #[test]
    fn rejects_what_youtube_would() {
        let change = |after: &str| {
            Change::new(Kind::Description, "v", "v", "t", "x", &job("x", after)).unwrap()
        };
        assert!(change("<b>").problem().is_some());
        assert!(change(&"y".repeat(5001)).problem().is_some());
        assert!(change("fine").problem().is_none());
    }
}

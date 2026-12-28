//! What would change. No network or GUI here, so it is easy to test.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
pub struct Rule {
    pub find: String,
    pub replace: String,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub description: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    pub private: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    #[default]
    FindReplace,
    ReplaceAll,
    AddTop,
    AddBottom,
}

/// What to do to the selected videos.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Job {
    pub mode: Mode,
    pub rules: Vec<Rule>,
    /// Find and replace also looks at your comments.
    pub comments_too: bool,
    /// New or added text. Empty leaves that kind alone.
    pub description: String,
    pub comment: String,
    pub keep_chapters: bool,
    pub post_missing: bool,
}

impl Job {
    pub fn comments(&self) -> bool {
        match self.mode {
            Mode::FindReplace => self.comments_too,
            _ => !self.comment.trim().is_empty(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self.mode {
            Mode::FindReplace => self.rules.iter().all(|r| r.find.is_empty()),
            _ => self.description.trim().is_empty() && self.comment.trim().is_empty(),
        }
    }

    pub fn posts_missing(&self) -> bool {
        self.post_missing && self.mode != Mode::FindReplace && self.comments()
    }

    /// The text a video should end up with.
    pub fn result(&self, kind: Kind, before: &str, video: &Video) -> String {
        if self.mode == Mode::FindReplace {
            return apply_rules(before, &self.rules);
        }
        let template = match kind {
            Kind::Description => &self.description,
            _ => &self.comment,
        };
        if template.trim().is_empty() {
            return before.to_owned();
        }
        let new = fill(template, video);
        // For example only {chapters}, on a video that has none.
        if new.trim().is_empty() {
            return before.to_owned();
        }
        match self.mode {
            Mode::ReplaceAll => {
                let kept = chapters(&video.description);
                if kind == Kind::Description
                    && self.keep_chapters
                    && !kept.is_empty()
                    && !new.contains(&kept)
                {
                    format!("{}\n\n{kept}", new.trim_end())
                } else {
                    new
                }
            }
            // Adding twice would repeat the block.
            _ if before.contains(new.trim()) => before.to_owned(),
            _ if before.trim().is_empty() => new,
            Mode::AddTop => format!("{}\n\n{before}", new.trim_end()),
            _ => format!("{}\n\n{new}", before.trim_end()),
        }
    }
}

/// Fills `{title}`, `{url}`, `{date}` and `{chapters}` for one video.
pub fn fill(template: &str, video: &Video) -> String {
    // The title goes in last, so braces in a title are left as they are.
    template
        .replace("{url}", &format!("https://youtu.be/{}", video.id))
        .replace("{date}", &video.date)
        .replace("{chapters}", &chapters(&video.description))
        .replace("{title}", &video.title)
}

/// The timestamp list YouTube turns into chapters: it starts at 0:00 and has
/// at least three lines, each with the time first or last.
pub fn chapters(description: &str) -> String {
    let time = |line: &str| -> Option<u32> {
        let mut words = line
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| !w.is_empty());
        let first = words.next()?;
        [first, words.next_back().unwrap_or(first)]
            .into_iter()
            .find_map(seconds)
    };
    let lines: Vec<&str> = description.lines().collect();
    let Some(start) = lines.iter().position(|l| time(l) == Some(0)) else {
        return String::new();
    };
    let block: Vec<&str> = lines[start..]
        .iter()
        .copied()
        .take_while(|l| time(l).is_some())
        .collect();
    if block.len() < 3 {
        String::new()
    } else {
        block.join("\n")
    }
}

/// Reads `1:05` or `1:02:03`.
fn seconds(word: &str) -> Option<u32> {
    let parts: Vec<_> = word.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.is_empty() || p.len() > 2) {
        return None;
    }
    parts
        .iter()
        .try_fold(0, |total, p| Some(total * 60 + p.parse::<u32>().ok()?))
}

/// Whether two texts match, ignoring the outer whitespace and line endings
/// that YouTube may tidy up when it saves.
pub fn same(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n").trim() == b.replace("\r\n", "\n").trim()
}

/// Every web link in the text, without trailing punctuation.
pub fn links(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || "<>\"'|".contains(c))
        .filter_map(|word| {
            let start = word.find("https://").or_else(|| word.find("http://"))?;
            let mut link = &word[start..];
            loop {
                let trimmed = link.trim_end_matches(['.', ',', ';', ':', '!', '?', ']', '}', '*']);
                let trimmed = match trimmed.strip_suffix(')') {
                    Some(t) if !t.contains('(') => t,
                    _ => trimmed,
                };
                if trimmed == link {
                    break;
                }
                link = trimmed;
            }
            (link.len() > "https://".len()).then(|| link.to_owned())
        })
        .collect()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Description,
    Comment,
    NewComment,
    DeleteComment,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Description => "Description",
            Self::Comment => "Comment",
            Self::NewComment => "New comment",
            Self::DeleteComment => "Delete comment",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Change {
    pub kind: Kind,
    /// Video ID for a description or new comment, comment ID otherwise.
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
    /// `None` when the text stays the same.
    pub fn new(kind: Kind, id: &str, video: &Video, before: &str, after: String) -> Option<Self> {
        (!same(&after, before)).then(|| Self {
            kind,
            id: id.into(),
            video_id: video.id.clone(),
            title: video.title.clone(),
            before: before.into(),
            after,
            selected: true,
            note: None,
        })
    }

    /// The change that puts things back.
    pub fn reversed(&self) -> Self {
        let kind = match self.kind {
            Kind::NewComment => Kind::DeleteComment,
            Kind::DeleteComment => Kind::NewComment,
            same => same,
        };
        Self {
            kind,
            id: if kind == Kind::NewComment {
                self.video_id.clone()
            } else {
                self.id.clone()
            },
            before: self.after.clone(),
            after: self.before.clone(),
            selected: true,
            note: None,
            ..self.clone()
        }
    }

    /// Why YouTube would reject the new text.
    pub fn problem(&self) -> Option<&'static str> {
        match self.kind {
            Kind::Description if self.after.len() > 5000 => {
                Some("New description is over 5000 bytes")
            }
            Kind::Description if self.after.contains(['<', '>']) => {
                Some("YouTube does not allow < or > in descriptions")
            }
            Kind::Comment | Kind::NewComment if self.after.trim().is_empty() => {
                Some("A comment can't be empty")
            }
            _ => None,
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
    let a: Vec<_> = before.lines().collect();
    let b: Vec<_> = after.lines().collect();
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

    fn video(description: &str) -> Video {
        Video {
            id: "v".into(),
            title: "My {url} video".into(),
            description: description.into(),
            date: "2026-01-02".into(),
            private: false,
        }
    }

    const CHAPTERS: &str = "0:00 Intro\n1:05 Setup\n12:30 Done";

    #[test]
    fn replacing_is_safe_to_repeat() {
        let r = [Rule {
            find: "a.com".into(),
            replace: "a.com/x".into(),
        }];
        let once = apply_rules("see a.com and a.com/x", &r);
        assert_eq!(once, "see a.com/x and a.com/x");
        assert_eq!(apply_rules(&once, &r), once);
    }

    #[test]
    fn replace_all_keeps_chapters_and_leaves_empty_boxes_alone() {
        let v = video(&format!("Old\n\n{CHAPTERS}\n\nbye"));
        let job = Job {
            mode: Mode::ReplaceAll,
            description: "New: {title} {url}".into(),
            keep_chapters: true,
            ..Job::default()
        };
        assert_eq!(
            job.result(Kind::Description, &v.description, &v),
            format!("New: My {{url}} video https://youtu.be/v\n\n{CHAPTERS}")
        );
        assert_eq!(job.result(Kind::Comment, "mine", &v), "mine");
        let placed = Job {
            description: "A\n{chapters}\nB".into(),
            ..job
        };
        assert_eq!(
            placed.result(Kind::Description, &v.description, &v),
            format!("A\n{CHAPTERS}\nB")
        );
    }

    #[test]
    fn an_empty_result_never_blanks_a_description() {
        let v = video("no chapters here");
        let job = Job {
            mode: Mode::ReplaceAll,
            description: "{chapters}".into(),
            ..Job::default()
        };
        let after = job.result(Kind::Description, &v.description, &v);
        assert_eq!(after, v.description);
        assert!(Change::new(Kind::Description, "v", &v, "a\r\nb", "a\nb\n".into()).is_none());
    }

    #[test]
    fn adding_happens_once() {
        let v = video("body");
        let mut job = Job {
            mode: Mode::AddTop,
            description: "Sponsor".into(),
            ..Job::default()
        };
        let top = job.result(Kind::Description, "body", &v);
        assert_eq!(top, "Sponsor\n\nbody");
        assert_eq!(job.result(Kind::Description, &top, &v), top);
        job.mode = Mode::AddBottom;
        assert_eq!(job.result(Kind::Description, "body", &v), "body\n\nSponsor");
    }

    #[test]
    fn finds_chapters_and_links() {
        assert_eq!(chapters(CHAPTERS), CHAPTERS);
        assert_eq!(chapters("0:00 a\n1:00 b"), "");
        let other = "▶ (0:00) Intro\nSetup - 1:05\n1:02:03: Done";
        assert_eq!(chapters(&format!("hi\n{other}\n\nbye")), other);
        assert_eq!(chapters("at 5:00 we\n6:00"), "");
        assert_eq!(
            links("see (https://a.com/x). and http://b.com/w_(y), https:// no"),
            ["https://a.com/x", "http://b.com/w_(y)"]
        );
    }

    #[test]
    fn undo_reverses_each_kind() {
        let v = video("");
        let posted = Change::new(Kind::NewComment, "c9", &v, "", "hi".into()).unwrap();
        let undo = posted.reversed();
        assert_eq!((undo.kind, undo.id.as_str()), (Kind::DeleteComment, "c9"));
        assert_eq!(undo.reversed().id, "v");
        let edit = Change::new(Kind::Description, "v", &v, "a", "b".into()).unwrap();
        assert_eq!(edit.reversed().after, "a");
        assert!(
            Change::new(Kind::Description, "v", &v, "a", "<b>".into())
                .unwrap()
                .problem()
                .is_some()
        );
    }
}

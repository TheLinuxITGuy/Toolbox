//! Google sign-in and the few YouTube Data API calls the app needs.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{fs, process::Command};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::plan::{Change, Job, Kind};
use crate::store::{config_dir, write_atomic};

const API: &str = "https://www.googleapis.com/youtube/v3";
const SCOPE: &str = "https://www.googleapis.com/auth/youtube.force-ssl";

#[derive(Clone)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub description: String,
}

/// The "Desktop app" OAuth client downloaded from Google Cloud.
#[derive(Debug)]
struct Secret {
    id: String,
    secret: String,
    auth_uri: String,
    token_uri: String,
}

impl Secret {
    fn parse(text: &str) -> Result<Self, String> {
        let json: Value =
            serde_json::from_str(text).map_err(|e| format!("Not a JSON file: {e}"))?;
        let c = json.get("installed").ok_or(
            "This is not a \"Desktop app\" OAuth client. Create one of that type in Google Cloud.",
        )?;
        let get = |k: &str| {
            c[k].as_str()
                .map(str::to_owned)
                .ok_or(format!("The secret file has no {k}"))
        };
        let secret = Self {
            id: get("client_id")?,
            secret: get("client_secret")?,
            auth_uri: get("auth_uri")?,
            token_uri: get("token_uri")?,
        };
        let google = |u: &str| {
            u.starts_with("https://accounts.google.com/")
                || u.starts_with("https://oauth2.googleapis.com/")
        };
        if !google(&secret.auth_uri) || !google(&secret.token_uri) {
            return Err("The secret file points somewhere other than Google".into());
        }
        Ok(secret)
    }
}

pub fn has_secret() -> bool {
    config_dir().join("client_secret.json").exists()
}

/// Checks the downloaded file and keeps a private copy.
pub fn import_secret(path: &str) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("Could not read {path}: {e}"))?;
    Secret::parse(&text)?;
    write_atomic(&config_dir().join("client_secret.json"), &text).map_err(|e| e.to_string())
}

pub fn sign_out() {
    let _ = fs::remove_file(config_dir().join("token.json"));
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into()
}

fn read_json(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value, String> {
    let mut response = response.map_err(|e| format!("Network error: {e}"))?;
    let status = response.status();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Network error: {e}"))?;
    let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(json);
    }
    let error = &json["error"];
    let reason = error["errors"][0]["reason"]
        .as_str()
        .or(error.as_str())
        .unwrap_or("unknown");
    let message = error["message"]
        .as_str()
        .or(json["error_description"].as_str())
        .unwrap_or("");
    Err(format!("HTTP {} {reason}: {message}", status.as_u16()))
}

pub struct Client {
    agent: ureq::Agent,
    base: String,
    token: String,
}

impl Client {
    /// Uses the saved login, or opens the browser to sign in.
    pub fn sign_in(log: &dyn Fn(String), cancel: &AtomicBool) -> Result<Self, String> {
        let text = fs::read_to_string(config_dir().join("client_secret.json"))
            .map_err(|_| "Add your Google client secret JSON first".to_owned())?;
        let secret = Secret::parse(&text)?;
        let agent = agent();
        let token_path = config_dir().join("token.json");
        let saved = fs::read_to_string(&token_path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["refresh_token"].as_str().map(str::to_owned));
        let refreshed = saved.and_then(|refresh| {
            read_json(agent.post(&secret.token_uri).send_form([
                ("client_id", secret.id.as_str()),
                ("client_secret", secret.secret.as_str()),
                ("refresh_token", refresh.as_str()),
                ("grant_type", "refresh_token"),
            ]))
            .map_err(|e| {
                log(format!(
                    "Saved login no longer works ({e}). Signing in again."
                ))
            })
            .ok()
        });
        let token = match refreshed {
            Some(t) => t,
            None => browser_login(&agent, &secret, log, cancel)?,
        };
        if let Some(refresh) = token["refresh_token"].as_str() {
            write_atomic(
                &token_path,
                &json!({ "refresh_token": refresh }).to_string(),
            )
            .map_err(|e| format!("Could not save the login: {e}"))?;
        }
        let token = token["access_token"]
            .as_str()
            .ok_or("Google returned no access token")?
            .to_owned();
        Ok(Self {
            agent,
            base: API.into(),
            token,
        })
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        read_json(
            self.agent
                .get(format!("{}/{path}", self.base))
                .query_pairs(query.iter().copied())
                .header("Authorization", format!("Bearer {}", self.token))
                .call(),
        )
    }

    fn put(&self, path: &str, body: &Value) -> Result<(), String> {
        read_json(
            self.agent
                .put(format!("{}/{path}", self.base))
                .query("part", "snippet")
                .header("Authorization", format!("Bearer {}", self.token))
                .header("Content-Type", "application/json")
                .send(body.to_string()),
        )
        .map(drop)
    }

    /// Every item of every page.
    fn all(&self, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>, String> {
        let (mut items, mut page) = (Vec::new(), String::new());
        loop {
            let mut q = query.to_vec();
            if !page.is_empty() {
                q.push(("pageToken", &page));
            }
            let mut json = self.get(path, &q)?;
            if let Value::Array(more) = json["items"].take() {
                items.extend(more);
            }
            match json["nextPageToken"].as_str() {
                Some(next) => page = next.to_owned(),
                None => return Ok(items),
            }
        }
    }

    /// Your channel ID and all your uploads.
    pub fn videos(&self) -> Result<(String, Vec<Video>), String> {
        let channel = self.get("channels", &[("part", "contentDetails"), ("mine", "true")])?;
        let channel = &channel["items"][0];
        let id = channel["id"]
            .as_str()
            .ok_or("This Google account has no YouTube channel")?;
        let uploads = channel["contentDetails"]["relatedPlaylists"]["uploads"]
            .as_str()
            .ok_or("No uploads playlist")?;
        let items = self.all(
            "playlistItems",
            &[
                ("part", "contentDetails"),
                ("playlistId", uploads),
                ("maxResults", "50"),
            ],
        )?;
        let ids: Vec<&str> = items
            .iter()
            .filter_map(|i| i["contentDetails"]["videoId"].as_str())
            .collect();
        let mut videos = Vec::new();
        for batch in ids.chunks(50) {
            let found = self.get("videos", &[("part", "snippet"), ("id", &batch.join(","))])?;
            for v in found["items"].as_array().into_iter().flatten() {
                let s = |k: &str| v["snippet"][k].as_str().unwrap_or("").to_owned();
                videos.push(Video {
                    id: v["id"].as_str().unwrap_or("").into(),
                    title: s("title"),
                    description: s("description"),
                });
            }
        }
        Ok((id.into(), videos))
    }

    /// Changes to your own top-level comments on one video.
    pub fn comment_changes(
        &self,
        channel: &str,
        video: &Video,
        job: &Job,
    ) -> Result<Vec<Change>, String> {
        let threads = self.all(
            "commentThreads",
            &[
                ("part", "snippet"),
                ("videoId", &video.id),
                ("maxResults", "100"),
                ("textFormat", "plainText"),
            ],
        );
        let threads = match threads {
            Err(e) if e.contains("commentsDisabled") => return Ok(Vec::new()),
            other => other?,
        };
        let mine: Vec<&Value> = threads
            .iter()
            .map(|t| &t["snippet"]["topLevelComment"])
            .filter(|c| c["snippet"]["authorChannelId"]["value"].as_str() == Some(channel))
            .collect();
        // Replacing all of several comments would make them identical.
        let unsure = mine.len() > 1 && matches!(job, Job::ReplaceAll { .. });
        Ok(mine
            .into_iter()
            .filter_map(|c| {
                let mut change = Change::new(
                    Kind::Comment,
                    c["id"].as_str()?,
                    &video.id,
                    &video.title,
                    c["snippet"]["textOriginal"].as_str()?,
                    job,
                )?;
                if unsure {
                    change.selected = false;
                    change.note = Some("You have several comments here. Tick the one to replace.");
                }
                Some(change)
            })
            .collect())
    }

    /// Writes one change, unless the text was edited since the preview.
    pub fn write(&self, change: &Change) -> Result<(), String> {
        const STALE: &str = "edited since the preview, so it was left alone. Preview again.";
        match change.kind {
            Kind::Description => {
                let mut found = self.get("videos", &[("part", "snippet"), ("id", &change.id)])?;
                let now = found["items"][0]["snippet"].take();
                if now["description"].as_str() != Some(&change.before) {
                    return Err(STALE.into());
                }
                // YouTube clears any of these fields that are left out of an update.
                let mut snippet = json!({ "description": change.after });
                for key in [
                    "title",
                    "categoryId",
                    "tags",
                    "defaultLanguage",
                    "defaultAudioLanguage",
                ] {
                    if let Some(value) = now.get(key) {
                        snippet[key] = value.clone();
                    }
                }
                self.put("videos", &json!({ "id": change.id, "snippet": snippet }))
            }
            Kind::Comment => {
                let found = self.get(
                    "comments",
                    &[
                        ("part", "snippet"),
                        ("id", &change.id),
                        ("textFormat", "plainText"),
                    ],
                )?;
                if found["items"][0]["snippet"]["textOriginal"].as_str() != Some(&change.before) {
                    return Err(STALE.into());
                }
                let body = json!({ "id": change.id, "snippet": { "textOriginal": change.after } });
                self.put("comments", &body)
            }
        }
    }
}

fn random_text() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| format!("No random source: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The standard desktop sign-in: Google sends the browser back to this computer.
fn browser_login(
    agent: &ureq::Agent,
    secret: &Secret,
    log: &dyn Fn(String),
    cancel: &AtomicBool,
) -> Result<Value, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let (verifier, state) = (random_text()?, random_text()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={state}\
         &code_challenge={challenge}&code_challenge_method=S256&access_type=offline&prompt=consent",
        secret.auth_uri,
        encode(&secret.id),
        encode(&redirect),
        encode(SCOPE),
    );
    log(format!(
        "Sign in with your browser. If it did not open, visit:\n{url}"
    ));
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Ok(mut child) = Command::new(opener).arg(&url).spawn() {
        std::thread::spawn(move || child.wait());
    }

    let started = Instant::now();
    let code = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Sign-in cancelled".into());
        }
        if started.elapsed() > Duration::from_secs(300) {
            return Err("Sign-in timed out".into());
        }
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).take(8192).read_line(&mut line);
        let result = callback(&line, &state);
        let page = match &result {
            Some(Ok(_)) => "Signed in. You can close this tab.",
            _ => "Sign-in did not complete.",
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{page}"
        );
        if let Some(result) = result {
            break result?;
        }
    };
    read_json(agent.post(&secret.token_uri).send_form([
        ("client_id", secret.id.as_str()),
        ("client_secret", secret.secret.as_str()),
        ("code", code.as_str()),
        ("code_verifier", verifier.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
    ]))
}

/// Reads `GET /?state=..&code=.. HTTP/1.1`. `None` for unrelated requests.
fn callback(line: &str, state: &str) -> Option<Result<String, String>> {
    let query = line.split_whitespace().nth(1)?.split_once('?')?.1;
    let get = |k: &str| {
        query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find_map(|(key, v)| (key == k).then(|| decode(v)))
    };
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(match get("code") {
        Some(code) => Ok(code),
        None => Err(format!(
            "Google refused: {}",
            get("error").unwrap_or_default()
        )),
    })
}

fn decode(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex: Vec<u8> = bytes.by_ref().take(2).collect();
            let value = std::str::from_utf8(&hex)
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(value.unwrap_or(b'%'));
        } else {
            out.push(b);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Answers each request with the next reply and records what was asked.
    fn fake(replies: Vec<Value>) -> (Client, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                    head += &line;
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                tx.send(head + &String::from_utf8(body).unwrap()).unwrap();
                let reply = reply.to_string();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        let client = Client {
            agent: agent(),
            base,
            token: "t".into(),
        };
        (client, rx)
    }

    fn rules() -> Job {
        Job::FindReplace {
            rules: vec![crate::plan::Rule {
                find: "old".into(),
                replace: "new".into(),
            }],
            comments: true,
        }
    }

    #[test]
    fn a_description_update_keeps_the_other_fields() {
        let current = json!({"items": [{"snippet": {
            "title": "T", "categoryId": "28", "tags": ["a"], "description": "old"
        }}]});
        let (client, asked) = fake(vec![current, json!({})]);
        let change = Change::new(Kind::Description, "v1", "v1", "T", "old", &rules()).unwrap();
        client.write(&change).unwrap();
        asked.recv().unwrap();
        let put = asked.recv().unwrap();
        assert!(put.starts_with("PUT /videos?part=snippet"), "{put}");
        let body: Value = serde_json::from_str(&put[put.find('{').unwrap()..]).unwrap();
        assert_eq!(
            body["snippet"],
            json!({"title": "T", "categoryId": "28", "tags": ["a"], "description": "new"})
        );
    }

    #[test]
    fn text_edited_since_the_preview_is_not_overwritten() {
        let current = json!({"items": [{"snippet": {"textOriginal": "old, then edited"}}]});
        let (client, asked) = fake(vec![current]);
        let change = Change::new(Kind::Comment, "c1", "v1", "T", "old", &rules()).unwrap();
        assert!(client.write(&change).unwrap_err().contains("edited since"));
        assert!(asked.recv().unwrap().starts_with("GET /comments?"));
        assert!(asked.recv().is_err(), "nothing was written");
    }

    #[test]
    fn only_your_own_comments_change() {
        let comment = |id: &str, who: &str| {
            json!({"snippet": {"topLevelComment": {"id": id, "snippet": {
                "authorChannelId": {"value": who}, "textOriginal": "old"}}}})
        };
        let (client, _asked) = fake(vec![
            json!({"items": [comment("c1", "ME")], "nextPageToken": "2"}),
            json!({"items": [comment("c2", "SOMEONE")]}),
        ]);
        let video = Video {
            id: "v1".into(),
            title: "T".into(),
            description: String::new(),
        };
        let changes = client.comment_changes("ME", &video, &rules()).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].id, "c1");
    }

    #[test]
    fn replace_all_does_not_guess_between_several_comments() {
        let comment = |id: &str| {
            json!({"snippet": {"topLevelComment": {"id": id, "snippet": {
                "authorChannelId": {"value": "ME"}, "textOriginal": id}}}})
        };
        let (client, _asked) = fake(vec![json!({"items": [comment("c1"), comment("c2")]})]);
        let video = Video {
            id: "v1".into(),
            title: "T".into(),
            description: String::new(),
        };
        let job = Job::ReplaceAll {
            description: String::new(),
            comment: "new".into(),
        };
        let changes = client.comment_changes("ME", &video, &job).unwrap();
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|c| !c.selected && c.note.is_some()));
    }

    #[test]
    fn sign_in_callback() {
        let line = "GET /?state=s&code=4%2Fab HTTP/1.1";
        assert_eq!(callback(line, "s"), Some(Ok("4/ab".into())));
        assert_eq!(callback(line, "other"), None);
        assert_eq!(callback("GET /favicon.ico HTTP/1.1", "s"), None);
        assert!(Secret::parse(r#"{"web": {}}"#).is_err());
    }
}

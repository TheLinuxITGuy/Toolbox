//! Checks which links still work.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Health {
    Broken,
    /// Sites often turn scripts away, so this one needs a look in a browser.
    Unsure,
    Fine,
}

pub struct Link {
    pub url: String,
    pub videos: Vec<(String, String)>,
    pub health: Health,
    pub detail: String,
}

fn judge(status: u16) -> Health {
    match status {
        200..=399 => Health::Fine,
        404 | 410 => Health::Broken,
        _ => Health::Unsure,
    }
}

/// `None` for the health means the site could not be found at all.
fn check(agent: &ureq::Agent, url: &str) -> (Option<Health>, String) {
    // Some servers reject HEAD, so anything but success is tried again with GET.
    let head = agent.head(url).call();
    let response = match head {
        Ok(r) if judge(r.status().as_u16()) == Health::Fine => Ok(r),
        _ => agent.get(url).call(),
    };
    match response {
        Ok(r) => (
            Some(judge(r.status().as_u16())),
            format!("HTTP {}", r.status()),
        ),
        Err(ureq::Error::HostNotFound) => (None, "Site not found".into()),
        Err(e) => (Some(Health::Unsure), e.to_string()),
    }
}

/// Checks eight links at a time and sorts the broken ones first.
pub fn check_all(mut links: Vec<Link>, cancel: &AtomicBool) -> Vec<Link> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("Mozilla/5.0 (compatible; link-check)")
        .build()
        .into();
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(link) = links.get(i) else { break };
                    let result = check(&agent, &link.url);
                    if let Ok(mut all) = results.lock() {
                        all.push((i, result));
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_default();
    // When nothing answered, the problem is this computer's connection.
    let online = results.iter().any(|(_, (_, d))| d.starts_with("HTTP"));
    let missing = if online {
        Health::Broken
    } else {
        Health::Unsure
    };
    let mut checked = vec![false; links.len()];
    for (i, (health, detail)) in results {
        links[i].health = health.unwrap_or(missing);
        links[i].detail = detail;
        checked[i] = true;
    }
    let mut checked = checked.into_iter();
    links.retain(|_| checked.next() == Some(true));
    links.sort_by(|a, b| (a.health, &a.url).cmp(&(b.health, &b.url)));
    links
}

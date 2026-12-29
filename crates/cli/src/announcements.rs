//! Notices of the publisher: a signed feed next to the releases. Without it the
//! console shows nothing, so a failed read is not an error.
use crate::update;
use futures_util::StreamExt;
use gproxy_axum::operator::maintenance::{Announcement, AnnouncementSeverity, AnnouncementText};
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Mutex;
use wreq::Client;

/// Feed and signature always come from the same place.
const SOURCES: [&str; 3] = [
    "https://github.com/LeenHawk/gproxy/releases/download/notifications",
    "https://cnb.cool/LeenHawk/gproxy/-/releases/download/notifications",
    "https://gitlab.com/leenhawk1/gproxy/-/releases/notifications/downloads",
];
const FRESH: Duration = Duration::from_hours(6);
const RETRY: Duration = Duration::from_mins(15);
const MAX_BYTES: usize = 256 * 1024;

#[derive(Default)]
pub struct Announcements(Mutex<Option<(Instant, Vec<Announcement>)>>);

/// One malformed notice does not hide the others.
#[derive(Deserialize)]
struct Feed {
    version: u32,
    notifications: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Notice {
    id: String,
    severity: AnnouncementSeverity,
    published_at: String,
    #[serde(default)]
    expires_at: Option<String>,
    #[serde(default)]
    affects: Option<String>,
    #[serde(default)]
    channels: Vec<update::Channel>,
    content: BTreeMap<String, AnnouncementText>,
}

impl Announcements {
    pub async fn read(&self) -> Vec<Announcement> {
        let mut cached = self.0.lock().await;
        if let Some((until, notices)) = &*cached
            && *until > Instant::now()
        {
            return notices.clone();
        }
        let feed = fetch().await;
        let keep = if feed.is_some() { FRESH } else { RETRY };
        let notices: Vec<_> = feed
            .into_iter()
            .flat_map(|feed| feed.notifications)
            .filter_map(|notice| applicable(serde_json::from_value(notice).ok()?))
            .collect();
        *cached = Some((Instant::now() + keep, notices.clone()));
        notices
    }
}

async fn fetch() -> Option<Feed> {
    let client = Client::builder()
        .redirect(wreq::redirect::Policy::limited(10))
        .user_agent(concat!("gproxy/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    for source in SOURCES {
        let Some(bytes) = get(&client, &format!("{source}/notifications.json")).await else {
            continue;
        };
        let Some(signature) = get(&client, &format!("{source}/notifications.json.sig")).await
        else {
            continue;
        };
        match verified(&bytes, &signature) {
            Some(feed) => return Some(feed),
            None => tracing::warn!(
                source,
                "announcements ignored, their signature is not valid"
            ),
        }
    }
    None
}

async fn get(client: &Client, url: &str) -> Option<Vec<u8>> {
    let reply = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    let mut stream = std::pin::pin!(reply.bytes_stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        if bytes.len() + chunk.len() > MAX_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

/// The signature covers the raw bytes and is checked before they are parsed.
fn verified(bytes: &[u8], signature: &[u8]) -> Option<Feed> {
    update::verify_bytes(bytes, std::str::from_utf8(signature).ok()?).ok()?;
    let feed: Feed = serde_json::from_slice(bytes).ok()?;
    (feed.version == 1).then_some(feed)
}

fn applicable(notice: Notice) -> Option<Announcement> {
    let parse = |text: &str| OffsetDateTime::parse(text, &Rfc3339).ok();
    parse(&notice.published_at)?;
    if let Some(expires) = &notice.expires_at
        && parse(expires)? < OffsetDateTime::now_utc()
    {
        return None;
    }
    if let Some(affects) = &notice.affects {
        let version = Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
        if !VersionReq::parse(affects).ok()?.matches(&version) {
            return None;
        }
    }
    let here = notice.channels.is_empty() || notice.channels.contains(&update::Channel::default());
    (here && notice.content.contains_key("en")).then_some(Announcement {
        id: notice.id,
        severity: notice.severity,
        published_at: notice.published_at,
        content: notice.content,
    })
}

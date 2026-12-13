//! The current song as a Slack status, or as one Telegram message that is
//! edited as songs change. Errors never carry the URL, which holds the token.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::sync::watch;

use super::{stopped, Note, Report};
use crate::player::Player;

type Offline = Arc<dyn Fn() -> bool + Send + Sync>;

/// Slack's limit on status text.
const SLACK_MAX: usize = 100;
const POLL: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq, Debug)]
struct Song {
    text: String,
    /// Seconds left to play.
    left: u64,
}

fn song(player: &Player) -> Option<Song> {
    let s = player.snapshot();
    let t = s.track.filter(|_| s.playing)?;
    let artists = t.artists.join(", ");
    let text = if artists.is_empty() { t.title } else { format!("{artists} - {}", t.title) };
    Some(Song { text, left: (s.duration - s.position).max(0.0) as u64 })
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max - 1).chain(['…']).collect()
    }
}

/// Waits for the song to settle, so skipping through a queue sends nothing.
/// `None` once told to stop.
async fn next_change(
    player: &Player,
    offline: &Offline,
    last: &Option<String>,
    stop: &mut watch::Receiver<bool>,
) -> Option<Option<Song>> {
    let mut seen: Option<String> = None;
    let mut fresh = true;
    loop {
        tokio::select! {
            _ = stopped(stop) => return None,
            _ = tokio::time::sleep(POLL) => {}
        }
        if offline() {
            continue;
        }
        let now = song(player);
        let text = now.as_ref().map(|s| s.text.clone());
        if text != *last && !fresh && text == seen {
            return Some(now);
        }
        seen = text;
        fresh = false;
    }
}

async fn slack_set(http: &reqwest::Client, token: &str, text: &str, expires: u64) -> Result<(), String> {
    let emoji = if text.is_empty() { "" } else { ":musical_note:" };
    let reply: Value = http
        .post("https://slack.com/api/users.profile.set")
        .bearer_auth(token)
        .header("Content-Type", "application/json; charset=utf-8")
        .body(json!({ "profile": { "status_text": text, "status_emoji": emoji, "status_expiration": expires } }).to_string())
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if reply["ok"] == true {
        Ok(())
    } else {
        Err(format!("Slack: {}", reply["error"].as_str().unwrap_or("request refused")))
    }
}

pub(super) async fn slack(
    token: String,
    http: reqwest::Client,
    player: Player,
    offline: Offline,
    report: Report,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    report.set(Note::Working(String::new()));
    let mut last: Option<String> = None;
    // Only a status Tarn wrote is ever cleared.
    let mut written = false;
    while let Some(change) = next_change(&player, &offline, &last, &mut stop).await {
        // A refused request is shown and tried again with the next song.
        let sent = match &change {
            Some(s) => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let sent = slack_set(&http, &token, &clip(&s.text, SLACK_MAX), now + s.left + 60).await;
                written |= sent.is_ok();
                sent
            }
            None if written => {
                let sent = slack_set(&http, &token, "", 0).await;
                written = sent.is_err();
                sent
            }
            None => Ok(()),
        };
        last = change.map(|s| s.text);
        report.set(match sent {
            Ok(()) => Note::Working(last.clone().unwrap_or_default()),
            Err(e) => Note::Failed(e),
        });
    }
    if written {
        let _ = slack_set(&http, &token, "", 0).await;
    }
    Ok(())
}

async fn telegram_call(http: &reqwest::Client, token: &str, method: &str, body: Value) -> Result<Value, String> {
    let reply: Value = http
        .post(format!("https://api.telegram.org/bot{token}/{method}"))
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?
        .json()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if reply["ok"] == true {
        Ok(reply["result"].clone())
    } else {
        Err(format!("Telegram: {}", reply["description"].as_str().unwrap_or("request refused")))
    }
}

pub(super) async fn telegram(
    token: String,
    chat: String,
    http: reqwest::Client,
    player: Player,
    offline: Offline,
    report: Report,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    report.set(Note::Working(String::new()));
    let mut last: Option<String> = None;
    let mut message: Option<i64> = None;
    let idle = "Nothing playing";
    while let Some(change) = next_change(&player, &offline, &last, &mut stop).await {
        let text = change.as_ref().map_or_else(|| idle.to_string(), |s| format!("🎵 {}", s.text));
        let sent = match message {
            Some(id) => {
                let body = json!({ "chat_id": chat, "message_id": id, "text": text });
                telegram_call(&http, &token, "editMessageText", body).await.map(|_| ())
            }
            None if change.is_some() => {
                let body = json!({ "chat_id": chat, "text": text, "disable_notification": true });
                telegram_call(&http, &token, "sendMessage", body).await.map(|r| message = r["message_id"].as_i64())
            }
            None => Ok(()),
        };
        last = change.map(|s| s.text);
        report.set(match sent {
            Ok(()) => Note::Working(last.clone().unwrap_or_default()),
            Err(e) => {
                // The message may have been deleted: post a new one next time.
                message = None;
                Note::Failed(e)
            }
        });
    }
    if let (Some(id), Some(_)) = (message, last) {
        let _ = telegram_call(&http, &token, "editMessageText", json!({ "chat_id": chat, "message_id": id, "text": idle })).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_titles_are_cut_at_a_character() {
        assert_eq!(clip("short", 100), "short");
        let c = clip(&"ă".repeat(150), 100);
        assert_eq!(c.chars().count(), 100);
        assert!(c.ends_with('…'));
    }
}

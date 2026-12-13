//! Outside services Tarn can drive: lights on the bass, an OBS overlay and a
//! "now playing" status. Desktop only, and each one is off until switched on.

mod lights;
mod overlay;
mod status;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::player::Player;

pub use overlay::URL as OVERLAY_URL;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub overlay: bool,
    pub openrgb: bool,
    pub wled: bool,
    pub wled_host: String,
    pub slack: bool,
    pub slack_token: String,
    pub telegram: bool,
    pub telegram_token: String,
    pub telegram_chat: String,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Kind {
    Overlay,
    OpenRgb,
    Wled,
    Slack,
    Telegram,
}

const KINDS: [Kind; 5] = [Kind::Overlay, Kind::OpenRgb, Kind::Wled, Kind::Slack, Kind::Telegram];

impl Config {
    /// What one integration runs with, or `None` while it is off.
    fn job(&self, kind: Kind) -> Option<Vec<String>> {
        let (on, args) = match kind {
            Kind::Overlay => (self.overlay, vec![]),
            Kind::OpenRgb => (self.openrgb, vec![]),
            Kind::Wled => (self.wled, vec![self.wled_host.trim()]),
            Kind::Slack => (self.slack, vec![self.slack_token.trim()]),
            Kind::Telegram => (self.telegram, vec![self.telegram_token.trim(), self.telegram_chat.trim()]),
        };
        (on && args.iter().all(|a| !a.is_empty())).then(|| args.into_iter().map(String::from).collect())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// Running; the text may be empty.
    Working(String),
    Failed(String),
}

type Notes = Arc<Mutex<HashMap<Kind, Note>>>;

/// A task's way to tell the settings page how it is doing.
#[derive(Clone)]
pub(crate) struct Report {
    kind: Kind,
    notes: Notes,
    alive: Arc<AtomicBool>,
}

impl Report {
    pub(crate) fn set(&self, note: Note) {
        let mut notes = self.notes.lock();
        if self.alive.load(Ordering::SeqCst) {
            notes.insert(self.kind, note);
        }
    }
}

/// Resolves once the task is told to stop.
pub(crate) async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

struct Task {
    stop: watch::Sender<bool>,
    alive: Arc<AtomicBool>,
    handle: tauri::async_runtime::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    config: Config,
    tasks: HashMap<Kind, Task>,
}

pub struct Hub {
    player: Player,
    http: reqwest::Client,
    path: PathBuf,
    /// "Offline mode": nothing goes to the internet while it returns true.
    offline: Arc<dyn Fn() -> bool + Send + Sync>,
    notes: Notes,
    state: Mutex<State>,
}

impl Hub {
    pub fn new(data_dir: &Path, player: Player, offline: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let path = data_dir.join("integrations.json");
        let config: Config = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let hub = Self {
            player,
            http: reqwest::Client::builder().timeout(Duration::from_secs(8)).build().unwrap_or_default(),
            path,
            offline: Arc::new(offline),
            notes: Default::default(),
            state: Default::default(),
        };
        hub.run(config);
        hub
    }

    pub fn config(&self) -> Config {
        self.state.lock().config.clone()
    }

    pub fn note(&self, kind: Kind) -> Option<Note> {
        self.notes.lock().get(&kind).cloned()
    }

    pub fn apply(&self, config: Config) {
        if config == self.state.lock().config {
            return;
        }
        if let Err(e) = save(&self.path, &config) {
            eprintln!("integrations: {e}");
        }
        self.run(config);
    }

    /// Restart whatever `config` changes.
    fn run(&self, config: Config) {
        let mut state = self.state.lock();
        for kind in KINDS {
            let job = config.job(kind);
            if job == state.config.job(kind) && job.is_some() == state.tasks.contains_key(&kind) {
                continue;
            }
            if let Some(old) = state.tasks.remove(&kind) {
                old.alive.store(false, Ordering::SeqCst);
                let _ = old.stop.send(true);
            }
            self.notes.lock().remove(&kind);
            if let Some(args) = job {
                state.tasks.insert(kind, self.spawn(kind, args));
            }
        }
        state.config = config;
    }

    fn spawn(&self, kind: Kind, args: Vec<String>) -> Task {
        let (stop, rx) = watch::channel(false);
        let alive = Arc::new(AtomicBool::new(true));
        let report = Report { kind, notes: self.notes.clone(), alive: alive.clone() };
        let (player, http, offline) = (self.player.clone(), self.http.clone(), self.offline.clone());
        let handle = tauri::async_runtime::spawn(async move {
            let mut waiting = rx.clone();
            // A server that isn't up yet gets another try while the switch is on.
            loop {
                let (p, h, r, s) = (player.clone(), http.clone(), report.clone(), rx.clone());
                let end = match kind {
                    Kind::Overlay => overlay::run(p, r, s).await,
                    Kind::OpenRgb => lights::openrgb(lights::OPENRGB, p, r, s).await,
                    Kind::Wled => lights::wled(&args[0], h, p, r, s).await,
                    Kind::Slack => status::slack(args[0].clone(), h, p, offline.clone(), r, s).await,
                    Kind::Telegram => status::telegram(args[0].clone(), args[1].clone(), h, p, offline.clone(), r, s).await,
                };
                let Err(e) = end else { return };
                report.set(Note::Failed(e));
                tokio::select! {
                    _ = stopped(&mut waiting) => return,
                    _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                }
            }
        });
        Task { stop, alive, handle }
    }

    /// On quit: stop everything and wait a moment, so lights and statuses are
    /// put back.
    pub fn shutdown(&self) {
        let tasks: Vec<Task> = self.state.lock().tasks.drain().map(|(_, t)| t).collect();
        if tasks.is_empty() {
            return;
        }
        for t in &tasks {
            let _ = t.stop.send(true);
        }
        tauri::async_runtime::block_on(async {
            let all = futures::future::join_all(tasks.into_iter().map(|t| t.handle));
            let _ = tokio::time::timeout(Duration::from_secs(2), all).await;
        });
    }
}

/// The file holds tokens, so only the owner may read it.
fn save(path: &Path, config: &Config) -> std::io::Result<()> {
    let tmp = path.with_extension("json.part");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(&tmp)?, &serde_json::to_vec_pretty(config)?)?;
    std::fs::rename(&tmp, path)
}

/// Home Assistant YAML that reads and controls Tarn through the phone remote's
/// link (`http://ip:port/#token`).
pub fn home_assistant_yaml(remote_url: &str) -> Option<String> {
    let (base, token) = remote_url.split_once("/#")?;
    let mut y = format!(
        r#"# Tarn in Home Assistant. Keep Phone remote switched on in Tarn.
rest:
  - resource: {base}/api/state
    headers:
      X-Tarn-Token: "{token}"
    scan_interval: 5
    sensor:
      - name: Tarn track
        value_template: "{{{{ value_json.track.title if value_json.track else 'Nothing' }}}}"
    binary_sensor:
      - name: Tarn playing
        value_template: "{{{{ value_json.playing }}}}"

rest_command:
"#
    );
    for (name, cmd) in [("toggle", "toggle"), ("next", "next"), ("previous", "prev")] {
        y.push_str(&format!(
            "  tarn_{name}:\n    url: {base}/api/cmd\n    method: post\n    headers:\n      X-Tarn-Token: \"{token}\"\n    content_type: application/json\n    payload: '{{\"cmd\":\"{cmd}\"}}'\n"
        ));
    }
    Some(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_needs_its_fields() {
        let mut c = Config { wled: true, telegram: true, telegram_token: "t".into(), ..Default::default() };
        assert_eq!(c.job(Kind::Wled), None);
        assert_eq!(c.job(Kind::Telegram), None);
        assert_eq!(c.job(Kind::OpenRgb), None);
        c.wled_host = " 10.0.0.2 ".into();
        assert_eq!(c.job(Kind::Wled), Some(vec!["10.0.0.2".to_string()]));
    }

    #[test]
    fn home_assistant_config_points_at_the_remote() {
        let y = home_assistant_yaml("http://10.0.0.5:47801/#abc").unwrap();
        assert!(y.contains("resource: http://10.0.0.5:47801/api/state"));
        assert!(y.contains("X-Tarn-Token: \"abc\""));
        assert!(y.contains("{{ value_json.playing }}"));
        assert!(y.contains(r#"payload: '{"cmd":"prev"}'"#));
        assert_eq!(home_assistant_yaml("nonsense"), None);
    }
}

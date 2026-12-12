//! How much data Tarn has moved over the network, for the "Data & stats"
//! part of Settings. Nothing leaves the device: running totals live in
//! `net-usage.json` in the data dir.
//!
//! Sizes are the bytes of each response body as Tarn reads it (and of each
//! request body it sends). HTTP headers and TLS framing are not included,
//! and page data that arrives compressed is counted unpacked.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// What a download was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Song audio (playing, preloading, saving for offline).
    Audio,
    /// Background music videos.
    Video,
    /// Covers, artist photos and thumbnails.
    Images,
    /// YouTube Music pages, search, lyrics, scrobbling, updates.
    Other,
}

const UP: usize = 4;
const SLOTS: usize = 5;

/// Bytes by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bytes {
    pub audio: u64,
    pub video: u64,
    pub images: u64,
    pub other: u64,
    /// Sent by Tarn (request bodies).
    pub up: u64,
}

impl Bytes {
    fn from_slots(s: [u64; SLOTS]) -> Self {
        Bytes { audio: s[0], video: s[1], images: s[2], other: s[3], up: s[UP] }
    }

    fn plus(self, o: Bytes) -> Self {
        Bytes {
            audio: self.audio.saturating_add(o.audio),
            video: self.video.saturating_add(o.video),
            images: self.images.saturating_add(o.images),
            other: self.other.saturating_add(o.other),
            up: self.up.saturating_add(o.up),
        }
    }

    /// Everything received.
    pub fn down(&self) -> u64 {
        self.audio.saturating_add(self.video).saturating_add(self.images).saturating_add(self.other)
    }
}

/// What Settings shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Since Tarn started.
    pub session: Bytes,
    /// Since `since`.
    pub total: Bytes,
    /// Unix seconds when counting started (first run or last reset).
    pub since: u64,
    /// Unix seconds when this session started.
    pub session_start: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    since: u64,
    total: Bytes,
}

#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicU64 = AtomicU64::new(0);
/// Since this process started (or the last reset).
static SESSION: [AtomicU64; SLOTS] = [ZERO; SLOTS];
/// Not yet written to disk.
static PENDING: [AtomicU64; SLOTS] = [ZERO; SLOTS];
static START: OnceLock<u64> = OnceLock::new();

struct Store {
    path: Option<PathBuf>,
    saved: Saved,
}

fn store() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store { path: None, saved: Saved { since: now(), total: Bytes::default() } }))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn slot(k: Kind) -> usize {
    match k {
        Kind::Audio => 0,
        Kind::Video => 1,
        Kind::Images => 2,
        Kind::Other => 3,
    }
}

fn bump(i: usize, n: u64) {
    if n == 0 {
        return;
    }
    let _ = START.get_or_init(now);
    SESSION[i].fetch_add(n, Relaxed);
    PENDING[i].fetch_add(n, Relaxed);
}

/// Count `n` bytes received.
pub fn add(kind: Kind, n: usize) {
    bump(slot(kind), n as u64);
}

/// Count `n` bytes sent.
pub fn sent(n: usize) {
    bump(UP, n as u64);
}

/// Count a JSON request body that is about to be sent.
pub fn sent_json<T: Serialize + ?Sized>(body: &T) {
    if let Ok(v) = serde_json::to_vec(body) {
        sent(v.len());
    }
}

/// Read a JSON response body, counting its size as [`Kind::Other`].
pub async fn json<T: serde::de::DeserializeOwned>(r: reqwest::Response) -> anyhow::Result<T> {
    let body = r.bytes().await?;
    add(Kind::Other, body.len());
    Ok(serde_json::from_slice(&body)?)
}

fn read(a: &[AtomicU64; SLOTS]) -> [u64; SLOTS] {
    std::array::from_fn(|i| a[i].load(Relaxed))
}

fn take(a: &[AtomicU64; SLOTS]) -> [u64; SLOTS] {
    std::array::from_fn(|i| a[i].swap(0, Relaxed))
}

/// Load the saved totals and write new ones every 30 s while Tarn runs.
/// Call once at startup.
pub fn init(dir: &Path) {
    let _ = START.get_or_init(now);
    let path = dir.join("net-usage.json");
    {
        let mut s = store().lock();
        if s.path.is_some() {
            return;
        }
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
            .filter(|v| v.since > 0);
        if let Some(saved) = saved {
            s.saved = saved;
        }
        s.path = Some(path);
    }
    let _ = std::thread::Builder::new().name("net-usage".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_secs(30));
        flush();
    });
}

/// Write totals now (also called on quit).
pub fn flush() {
    let mut s = store().lock();
    let add = Bytes::from_slots(take(&PENDING));
    if add == Bytes::default() {
        return;
    }
    s.saved.total = s.saved.total.plus(add);
    if let Some(path) = s.path.clone() {
        write(&path, &s.saved);
    }
}

fn write(path: &Path, saved: &Saved) {
    let Ok(bytes) = serde_json::to_vec(saved) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub fn usage() -> Usage {
    let s = store().lock();
    let pending = Bytes::from_slots(read(&PENDING));
    Usage {
        session: Bytes::from_slots(read(&SESSION)),
        total: s.saved.total.plus(pending),
        since: s.saved.since,
        session_start: *START.get_or_init(now),
    }
}

/// Start counting from zero (this session and all time).
pub fn reset() {
    let mut s = store().lock();
    take(&PENDING);
    take(&SESSION);
    s.saved = Saved { since: now(), total: Bytes::default() };
    if let Some(path) = s.path.clone() {
        write(&path, &s.saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_saves_and_resets() {
        let dir = std::env::temp_dir().join(format!("tarn-netstats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        init(&dir);
        reset();
        add(Kind::Audio, 1000);
        add(Kind::Images, 20);
        add(Kind::Other, 3);
        sent_json(&serde_json::json!({"a": 1}));
        let u = usage();
        assert_eq!(u.session.audio, 1000);
        assert_eq!(u.session.down(), 1023);
        assert_eq!(u.total, u.session);
        assert_eq!(u.session.up, 7);
        flush();
        let saved: Saved = serde_json::from_slice(&std::fs::read(dir.join("net-usage.json")).unwrap()).unwrap();
        assert_eq!(saved.total.audio, 1000);
        add(Kind::Video, 5);
        assert_eq!(usage().total.video, 5);
        assert_eq!(usage().total.audio, 1000);
        reset();
        assert_eq!(usage().total.down(), 0);
        assert_eq!(usage().session.down(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Where you stopped in each podcast episode, so playing it again picks up
//! there. Songs never come here. Nothing leaves the device: one small JSON
//! map in `episode-progress.json` in the data dir.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::models::PlayerState;

const FILE: &str = "episode-progress.json";
/// Episodes remembered; the oldest are dropped past this.
const KEEP: usize = 400;
/// Less than this in, it starts from the top anyway.
const MIN_RESUME: f64 = 20.0;
/// This close to the end counts as finished: next time starts over.
const DONE_TAIL: f64 = 45.0;
const SAVE_EVERY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
struct Spot {
    pos: f64,
    /// Unix seconds, for dropping the oldest.
    at: u64,
}

struct Store {
    path: PathBuf,
    map: HashMap<String, Spot>,
    dirty: bool,
    saved: Instant,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn with<R>(dir: &Path, f: impl FnOnce(&mut Store) -> R) -> R {
    let mut g = STORE.lock();
    let path = dir.join(FILE);
    if g.as_ref().is_none_or(|s| s.path != path) {
        let map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        *g = Some(Store { path, map, dirty: false, saved: Instant::now() });
    }
    f(g.as_mut().expect("episode store"))
}

fn write(s: &mut Store) {
    if !s.dirty {
        return;
    }
    if s.map.len() > KEEP {
        let mut v: Vec<(String, Spot)> = s.map.drain().collect();
        v.sort_by(|a, b| b.1.at.cmp(&a.1.at));
        v.truncate(KEEP);
        s.map = v.into_iter().collect();
    }
    match serde_json::to_string(&s.map) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&s.path, text) {
                eprintln!("episode progress: {e}");
            }
        }
        Err(e) => eprintln!("episode progress: {e}"),
    }
    s.dirty = false;
    s.saved = Instant::now();
}

/// What to remember for an episode at `pos` of `dur` seconds: `None` once
/// it is (nearly) over, so it is forgotten and starts over next time.
fn spot_for(pos: f64, dur: f64) -> Option<f64> {
    if !pos.is_finite() || pos < 0.0 {
        return None;
    }
    if dur > DONE_TAIL * 2.0 && pos >= dur - DONE_TAIL {
        return None;
    }
    Some(pos)
}

/// Where to start an episode: the saved spot, if it is worth jumping to.
pub fn resume_at(dir: &Path, id: &str) -> Option<f64> {
    with(dir, |s| s.map.get(id).map(|p| p.pos)).filter(|p| *p >= MIN_RESUME)
}

/// Feed a player snapshot (called every ~200 ms). Remembers the spot of the
/// episode that is playing and writes the map every few seconds.
pub fn tick(dir: &Path, st: &PlayerState) {
    let Some(t) = st.track.as_ref().filter(|t| t.is_episode && !t.id.is_empty()) else {
        return;
    };
    // Still loading: the position is the old track's or 0, not this one's.
    if st.loading {
        return;
    }
    with(dir, |s| {
        match spot_for(st.position, st.duration) {
            Some(pos) => {
                let old = s.map.get(&t.id).map(|p| p.pos);
                if old.is_none_or(|o| (o - pos).abs() >= 1.0) {
                    s.map.insert(t.id.clone(), Spot { pos, at: now() });
                    s.dirty = true;
                }
            }
            None => {
                if s.map.remove(&t.id).is_some() {
                    s.dirty = true;
                }
            }
        }
        if s.dirty && s.saved.elapsed() >= SAVE_EVERY {
            write(s);
        }
    });
}

/// Write what is pending (app exit).
pub fn flush(dir: &Path) {
    with(dir, write);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_episodes_are_forgotten() {
        assert_eq!(spot_for(600.0, 3600.0), Some(600.0));
        assert_eq!(spot_for(3580.0, 3600.0), None);
        // Unknown length: keep the spot.
        assert_eq!(spot_for(600.0, 0.0), Some(600.0));
        assert_eq!(spot_for(f64::NAN, 3600.0), None);
    }

    #[test]
    fn remembers_and_resumes() {
        let dir = std::env::temp_dir().join(format!("tarn-ep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ep = crate::models::Track { id: "ep1".into(), is_episode: true, ..Default::default() };
        let song = crate::models::Track { id: "song1".into(), ..Default::default() };
        let st = |t: &crate::models::Track, pos: f64| PlayerState {
            track: Some(t.clone()),
            position: pos,
            duration: 3600.0,
            playing: true,
            ..PlayerState::default()
        };
        tick(&dir, &st(&ep, 900.0));
        tick(&dir, &st(&song, 120.0));
        flush(&dir);
        assert_eq!(resume_at(&dir, "ep1"), Some(900.0));
        assert_eq!(resume_at(&dir, "song1"), None);
        // Near the end: done, starts over next time.
        tick(&dir, &st(&ep, 3590.0));
        flush(&dir);
        assert_eq!(resume_at(&dir, "ep1"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

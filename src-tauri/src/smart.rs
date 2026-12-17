//! Smart shuffle and autoplay variety.
//!
//! * Shuffle spreads each artist evenly through the queue (no two songs by the
//!   same artist back to back when it can be avoided) and pushes songs you
//!   heard recently towards the end.
//! * Autoplay drops songs you heard recently, caps how many songs one artist
//!   gets per refill and sometimes re-seeds the radio from another song you
//!   played, so the endless queue doesn't keep circling the same hits.
//!
//! "Recently heard" is a small ring of track ids kept on disk, so it survives
//! restarts and doesn't depend on listening stats being enabled.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use parking_lot::Mutex;
use rand::seq::SliceRandom;
use rand::Rng;

use crate::models::Track;

/// Songs remembered as heard (newest last).
const HEARD_MAX: usize = 400;
/// Autoplay skips anything among the last this many songs.
const AUTOPLAY_AVOID: usize = 400;
/// Shuffle moves songs among the last this many to the back.
const SHUFFLE_AVOID: usize = 60;
/// Songs per artist in one autoplay refill.
const PER_ARTIST: usize = 2;
const FILE: &str = "heard.json";

#[derive(Default)]
struct Heard {
    path: Option<PathBuf>,
    /// (track id, artist key), oldest first.
    items: VecDeque<(String, String)>,
}

fn heard() -> &'static Mutex<Heard> {
    static H: OnceLock<Mutex<Heard>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(Heard::default()))
}

/// Load the ring from the data dir (call once at startup).
pub fn init(dir: &Path) {
    let path = dir.join(FILE);
    let items: VecDeque<(String, String)> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut h = heard().lock();
    h.path = Some(path);
    // Keep anything noted before init (unlikely) after the loaded history.
    let early = std::mem::take(&mut h.items);
    h.items = items;
    h.items.extend(early);
    while h.items.len() > HEARD_MAX {
        h.items.pop_front();
    }
}

/// Same artist? Prefer the channel id, fall back to the display name.
pub fn artist_key(t: &Track) -> String {
    if let Some(id) = t.artist_ids.first().filter(|s| !s.is_empty()) {
        return id.clone();
    }
    if let Some(a) = t.artists.first().filter(|s| !s.trim().is_empty()) {
        return a.trim().to_lowercase();
    }
    format!("?{}", t.id)
}

/// Record that `t` started playing. Cheap when it's already the newest entry.
pub fn note(t: &Track) {
    if t.id.is_empty() {
        return;
    }
    let mut h = heard().lock();
    if h.items.back().is_some_and(|(id, _)| id == &t.id) {
        return;
    }
    h.items.retain(|(id, _)| id != &t.id);
    h.items.push_back((t.id.clone(), artist_key(t)));
    while h.items.len() > HEARD_MAX {
        h.items.pop_front();
    }
    if let Some(path) = h.path.clone() {
        let data: Vec<&(String, String)> = h.items.iter().collect();
        if let Ok(bytes) = serde_json::to_vec(&data) {
            drop(h);
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}

/// Ids of the last `n` songs heard.
fn recent_ids(n: usize) -> HashSet<String> {
    let h = heard().lock();
    h.items.iter().rev().take(n).map(|(id, _)| id.clone()).collect()
}

/// A different song you played lately to re-seed the radio from: another
/// artist than `seed` when possible, from the last ~40 songs.
pub fn alt_seed(seed: &Track) -> Option<String> {
    let key = artist_key(seed);
    let h = heard().lock();
    let pool: Vec<&(String, String)> = h
        .items
        .iter()
        .rev()
        .take(40)
        // A local file has no radio on YouTube.
        .filter(|(id, k)| id != &seed.id && k != &key && !crate::local_files::is_local(id))
        .collect();
    pool.choose(&mut rand::thread_rng()).map(|(id, _)| id.clone())
}

/// Order `idxs` (positions in `tracks`) so every artist is spread evenly and
/// recently heard songs come last. `prev` is the artist playing right before
/// the first returned entry (so the first pick isn't the same artist).
pub fn spread_order(tracks: &[Track], idxs: Vec<usize>, prev: Option<&str>) -> Vec<usize> {
    if idxs.len() <= 1 {
        return idxs;
    }
    let recent = recent_ids(SHUFFLE_AVOID);
    let mut rng = rand::thread_rng();
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for i in idxs {
        groups.entry(artist_key(&tracks[i])).or_default().push(i);
    }
    // Each artist's songs sit at evenly spaced points of [0, 1) with a random
    // phase and some jitter; heard-recently songs get the same in [1, 2).
    let mut placed: Vec<(f64, usize)> = Vec::new();
    for (_, mut g) in groups {
        g.shuffle(&mut rng);
        let (old, fresh): (Vec<usize>, Vec<usize>) =
            g.into_iter().partition(|&i| recent.contains(&tracks[i].id));
        for (block, list) in [(0.0, fresh), (1.0, old)] {
            let n = list.len();
            if n == 0 {
                continue;
            }
            let step = 1.0 / n as f64;
            let phase = rng.gen::<f64>() * step;
            for (k, i) in list.into_iter().enumerate() {
                let jitter = (rng.gen::<f64>() - 0.5) * step * 0.3;
                placed.push((block + phase + k as f64 * step + jitter, i));
            }
        }
    }
    placed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<usize> = placed.into_iter().map(|(_, i)| i).collect();
    // Repair same-artist neighbours where a later song can swap in.
    let keys: HashMap<usize, String> = out.iter().map(|&i| (i, artist_key(&tracks[i]))).collect();
    for k in 0..out.len() {
        let before = if k == 0 {
            prev.map(str::to_string)
        } else {
            Some(keys[&out[k - 1]].clone())
        };
        let Some(before) = before else { continue };
        if keys[&out[k]] != before {
            continue;
        }
        if let Some(j) = (k + 1..out.len()).find(|&j| keys[&out[j]] != before) {
            out.swap(k, j);
            continue;
        }
        // Nothing later fits (tail of one artist): move this song back to a
        // gap between two other artists.
        let me = keys[&out[k]].clone();
        let fits = |p: usize, out: &[usize]| {
            let left = if p == 0 { prev.map(str::to_string) } else { Some(keys[&out[p - 1]].clone()) };
            left.as_deref() != Some(me.as_str()) && keys[&out[p]] != me
        };
        if let Some(p) = (0..k).find(|&p| fits(p, &out)) {
            let v = out.remove(k);
            out.insert(p, v);
        }
    }
    out
}

fn song_key(t: &Track) -> String {
    let title: String = t
        .title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    format!("{}|{}", artist_key(t), title)
}

/// Choose what autoplay appends from the raw candidates: no songs already in
/// the queue, none heard lately (unless there's nothing else), no duplicate
/// uploads of the same song, at most [`PER_ARTIST`] per artist, artists
/// spread out. Never a podcast episode: autoplay keeps the music going.
/// At most `max` tracks.
pub fn pick_autoplay(cands: Vec<Track>, queue: &[Track], max: usize) -> Vec<Track> {
    let in_queue: HashSet<&str> = queue.iter().map(|t| t.id.as_str()).collect();
    let queue_songs: HashSet<String> = queue.iter().map(song_key).collect();
    let recent = recent_ids(AUTOPLAY_AVOID);
    let mut seen_ids = HashSet::new();
    let mut seen_songs = HashSet::new();
    let mut fresh = Vec::new();
    let mut heard_before = Vec::new();
    for t in cands {
        if t.is_episode || t.id.is_empty() || in_queue.contains(t.id.as_str()) || !seen_ids.insert(t.id.clone()) {
            continue;
        }
        let sk = song_key(&t);
        if queue_songs.contains(&sk) || !seen_songs.insert(sk) {
            continue;
        }
        if recent.contains(&t.id) {
            heard_before.push(t);
        } else {
            fresh.push(t);
        }
    }
    // Too little new music: fall back to songs heard longest ago.
    if fresh.len() < 4 {
        let order = {
            let h = heard().lock();
            let pos: HashMap<&str, usize> =
                h.items.iter().enumerate().map(|(i, (id, _))| (id.as_str(), i)).collect();
            let mut v: Vec<(usize, Track)> = heard_before
                .into_iter()
                .map(|t| (pos.get(t.id.as_str()).copied().unwrap_or(0), t))
                .collect();
            v.sort_by_key(|(p, _)| *p);
            v
        };
        let need = 8usize.saturating_sub(fresh.len());
        fresh.extend(order.into_iter().take(need).map(|(_, t)| t));
    }
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let capped: Vec<Track> = fresh
        .into_iter()
        .filter(|t| {
            let n = per_artist.entry(artist_key(t)).or_default();
            *n += 1;
            *n <= PER_ARTIST
        })
        .collect();
    let prev = queue.last().map(artist_key);
    let order = spread_order(&capped, (0..capped.len()).collect(), prev.as_deref());
    order.into_iter().take(max).map(|i| capped[i].clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(id: &str, artist: &str) -> Track {
        Track {
            id: id.into(),
            title: format!("song {id}"),
            artists: vec![artist.into()],
            artist_ids: vec![format!("UC{artist}")],
            ..Default::default()
        }
    }

    #[test]
    fn spread_avoids_same_artist_neighbours() {
        let mut tracks = Vec::new();
        for i in 0..6 {
            tracks.push(tr(&format!("a{i}"), "a"));
            tracks.push(tr(&format!("b{i}"), "b"));
            tracks.push(tr(&format!("c{i}"), "c"));
        }
        for _ in 0..50 {
            let order = spread_order(&tracks, (0..tracks.len()).collect(), None);
            assert_eq!(order.len(), tracks.len());
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, (0..tracks.len()).collect::<Vec<_>>());
            for w in order.windows(2) {
                assert_ne!(
                    artist_key(&tracks[w[0]]),
                    artist_key(&tracks[w[1]]),
                    "same artist back to back"
                );
            }
        }
    }

    #[test]
    fn autoplay_caps_artist_and_skips_queue() {
        let queue = vec![tr("q1", "x")];
        let mut cands = vec![tr("q1", "x")];
        for i in 0..6 {
            cands.push(tr(&format!("a{i}"), "a"));
        }
        cands.push(tr("b0", "b"));
        let out = pick_autoplay(cands, &queue, 25);
        assert!(out.iter().all(|t| t.id != "q1"));
        assert!(out.iter().filter(|t| artist_key(t) == "UCa").count() <= PER_ARTIST);
        assert!(out.iter().any(|t| t.id == "b0"));
    }

    #[test]
    fn a_local_file_never_seeds_a_radio() {
        note(&tr("local:0123", "mine"));
        for _ in 0..200 {
            assert_ne!(alt_seed(&tr("seed", "other")).as_deref(), Some("local:0123"));
        }
    }

    #[test]
    fn autoplay_never_picks_episodes() {
        let queue = vec![tr("q1", "x")];
        let mut ep = tr("e0", "pod");
        ep.is_episode = true;
        let cands = vec![ep, tr("s0", "a"), tr("s1", "b")];
        let out = pick_autoplay(cands, &queue, 25);
        assert!(out.iter().all(|t| !t.is_episode));
        assert!(out.iter().any(|t| t.id == "s0"));
    }
}

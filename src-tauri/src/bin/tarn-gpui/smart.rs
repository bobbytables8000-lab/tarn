//! Smart playlists (`src/lib/smart.ts`): saved rules evaluated on this device
//! against liked songs, downloads, recent plays and the local listen log.
//! Nothing is written to YouTube Music.

use std::collections::{HashMap, HashSet};

use rand::seq::SliceRandom;
use rand::SeedableRng;
use serde::{Deserialize, Serialize};
use tarn_lib::models::Track;

use crate::i18n::{tr, trf};
use crate::pages::stats::Listen;

pub const KEY: &str = "tarn.smart_playlists";

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Liked,
    History,
    Downloads,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    Plays,
    Recent,
    BpmAsc,
    BpmDesc,
    Title,
    Random,
}

/// Field names match the JSON the webview page used to save.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    pub sources: Vec<Source>,
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    /// Treat half / double tempo as a match.
    pub bpm_fold: bool,
    pub never_played: bool,
    pub min_plays: u32,
    /// Window for play counts and the "most played" order (0 = all time).
    pub plays_days: u32,
    pub not_played_days: u32,
    pub artist: String,
    pub min_minutes: Option<f64>,
    pub max_minutes: Option<f64>,
    pub sort: Sort,
    /// 0 = no limit.
    pub limit: u32,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            sources: vec![Source::Liked, Source::History, Source::Downloads],
            bpm_min: None,
            bpm_max: None,
            bpm_fold: false,
            never_played: false,
            min_plays: 0,
            plays_days: 30,
            not_played_days: 0,
            artist: String::new(),
            min_minutes: None,
            max_minutes: None,
            sort: Sort::Plays,
            limit: 50,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub rules: Rules,
}

/// Name, blurb and rules of each starter card.
pub fn presets() -> [(&'static str, &'static str, Rules); 4] {
    let base = Rules::default;
    [
        (
            "Top 50 this month",
            "What you played most in the last 30 days.",
            Rules { sources: vec![Source::History], min_plays: 1, ..base() },
        ),
        (
            "120-130 BPM",
            "A steady mid-tempo set from songs Tarn has measured.",
            Rules { bpm_min: Some(120.), bpm_max: Some(130.), bpm_fold: true, sort: Sort::BpmAsc, limit: 0, ..base() },
        ),
        (
            "Never played likes",
            "Liked songs you have not listened to yet.",
            Rules { sources: vec![Source::Liked], never_played: true, sort: Sort::Random, limit: 100, ..base() },
        ),
        (
            "Forgotten favourites",
            "Songs you used to play a lot, quiet for 60 days.",
            Rules { sources: vec![Source::History], min_plays: 3, plays_days: 0, not_played_days: 60, ..base() },
        ),
    ]
}

/// Everything a rule set can draw from.
#[derive(Default)]
pub struct Pool {
    pub liked: Vec<Track>,
    pub history: Vec<Track>,
    pub downloads: Vec<Track>,
    pub listens: Vec<Listen>,
    /// Measured tempo by track id.
    pub bpms: HashMap<String, f64>,
}

pub fn bpm_matches(bpm: f64, min: Option<f64>, max: Option<f64>, fold: bool) -> bool {
    let in_range = |b: f64| b >= min.unwrap_or(0.) && b <= max.unwrap_or(f64::INFINITY);
    in_range(bpm) || (fold && (in_range(bpm * 2.) || in_range(bpm / 2.)))
}

/// Rules to an ordered track list. `now` is unix seconds, `seed` fixes the
/// random order for as long as the page is open.
pub fn evaluate(r: &Rules, pool: &Pool, now: i64, seed: u64) -> Vec<Track> {
    let since = if r.plays_days > 0 { now - r.plays_days as i64 * 86_400 } else { 0 };
    let mut seen = HashSet::new();
    let mut all: Vec<&Track> = vec![];
    let mut add = |t| {
        let t: &Track = t;
        if !t.id.is_empty() && seen.insert(t.id.as_str()) {
            all.push(t);
        }
    };
    // First source wins, which keeps the metadata of likes.
    for s in &r.sources {
        match s {
            Source::Liked => pool.liked.iter().for_each(&mut add),
            Source::History => pool.history.iter().for_each(&mut add),
            Source::Downloads => pool.downloads.iter().for_each(&mut add),
        }
    }
    if r.sources.contains(&Source::History) {
        pool.listens.iter().for_each(|l| add(&l.track));
    }

    // id -> (plays in window, plays ever, last played)
    let mut plays: HashMap<&str, (u32, u32, i64)> = HashMap::new();
    for l in &pool.listens {
        let p = plays.entry(l.track.id.as_str()).or_default();
        p.0 += u32::from(l.at >= since);
        p.1 += 1;
        p.2 = p.2.max(l.at);
    }
    let of = |t: &Track| plays.get(t.id.as_str()).copied().unwrap_or_default();
    let bpm = |t: &Track| pool.bpms.get(&t.id).copied();
    let artist = r.artist.trim().to_lowercase();
    let need_bpm = r.bpm_min.is_some() || r.bpm_max.is_some();

    all.retain(|t| {
        let (window, ever, last) = of(t);
        let mins = t.duration.filter(|d| *d > 0).map(|d| d as f64 / 60.);
        !(r.never_played && ever > 0)
            && window >= r.min_plays
            && !(r.not_played_days > 0 && last > now - r.not_played_days as i64 * 86_400)
            && (artist.is_empty() || t.artists.iter().any(|a| a.to_lowercase().contains(&artist)))
            && r.min_minutes.is_none_or(|m| mins.is_some_and(|d| d >= m))
            && r.max_minutes.is_none_or(|m| mins.is_some_and(|d| d <= m))
            && (!need_bpm || bpm(t).is_some_and(|b| bpm_matches(b, r.bpm_min, r.bpm_max, r.bpm_fold)))
    });

    // Stable sorts: ties keep the source order.
    match r.sort {
        Sort::Plays => all.sort_by_key(|t| std::cmp::Reverse(of(t).0)),
        Sort::Recent => all.sort_by_key(|t| std::cmp::Reverse(of(t).2)),
        Sort::BpmAsc => all.sort_by(|a, b| bpm(a).unwrap_or(f64::INFINITY).total_cmp(&bpm(b).unwrap_or(f64::INFINITY))),
        Sort::BpmDesc => all.sort_by(|a, b| bpm(b).unwrap_or(-1.).total_cmp(&bpm(a).unwrap_or(-1.))),
        Sort::Title => all.sort_by(|a, b| crate::pages::tracktable::natural_cmp(&a.title, &b.title)),
        Sort::Random => all.shuffle(&mut rand::rngs::StdRng::seed_from_u64(seed)),
    }
    if r.limit > 0 {
        all.truncate(r.limit as usize);
    }
    all.into_iter().cloned().collect()
}

/// One-line summary of the rules for the list header.
pub fn describe(r: &Rules) -> String {
    let mut parts = vec![];
    let n = |x: f64| x.to_string();
    match (r.bpm_min, r.bpm_max) {
        (Some(a), Some(b)) => parts.push(trf("{a}-{b} BPM", &[("a", &n(a)), ("b", &n(b))])),
        (Some(a), None) => parts.push(trf("{a}+ BPM", &[("a", &n(a))])),
        (None, Some(b)) => parts.push(trf("up to {b} BPM", &[("b", &n(b))])),
        (None, None) => {}
    }
    if r.never_played {
        parts.push(tr("never played"));
    }
    if r.min_plays > 0 {
        let count = r.min_plays.to_string();
        parts.push(if r.plays_days > 0 {
            trf("played {n}+ times in {d} days", &[("n", &count), ("d", &r.plays_days.to_string())])
        } else {
            trf("played {n}+ times", &[("n", &count)])
        });
    }
    if r.not_played_days > 0 {
        parts.push(trf("quiet for {d}+ days", &[("d", &r.not_played_days.to_string())]));
    }
    if !r.artist.trim().is_empty() {
        parts.push(trf("artist includes “{a}”", &[("a", r.artist.trim())]));
    }
    if r.limit > 0 {
        parts.push(trf("up to {n} songs", &[("n", &r.limit.to_string())]));
    }
    if parts.is_empty() {
        tr("Everything in your library")
    } else {
        parts.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000 * 86_400;

    fn track(id: &str, artist: &str, secs: u32) -> Track {
        Track { id: id.into(), title: id.into(), artists: vec![artist.into()], duration: Some(secs), ..Default::default() }
    }

    fn listen(t: &Track, days_ago: i64) -> Listen {
        Listen { at: NOW - days_ago * 86_400, secs: 100., track: t.clone() }
    }

    fn pool() -> Pool {
        let (a, b, c) = (track("a", "Ana", 200), track("b", "Bob", 400), track("c", "Cat", 100));
        Pool {
            listens: vec![listen(&a, 1), listen(&a, 2), listen(&a, 3), listen(&b, 90), listen(&b, 91)],
            bpms: HashMap::from([("a".into(), 62.), ("b".into(), 125.)]),
            liked: vec![a, b, c],
            ..Default::default()
        }
    }

    fn ids(r: Rules) -> Vec<String> {
        evaluate(&r, &pool(), NOW, 1).into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn filters_and_orders() {
        let liked = || Rules { sources: vec![Source::Liked], ..Default::default() };
        assert_eq!(ids(liked()), ["a", "b", "c"]);
        assert_eq!(ids(Rules { never_played: true, ..liked() }), ["c"]);
        assert_eq!(ids(Rules { min_plays: 2, plays_days: 30, ..liked() }), ["a"]);
        assert_eq!(ids(Rules { min_plays: 2, plays_days: 0, not_played_days: 60, ..liked() }), ["b"]);
        assert_eq!(ids(Rules { artist: " bo ".into(), ..liked() }), ["b"]);
        assert_eq!(ids(Rules { min_minutes: Some(3.), max_minutes: Some(5.), ..liked() }), ["a"]);
        assert_eq!(ids(Rules { bpm_min: Some(120.), bpm_max: Some(130.), ..liked() }), ["b"]);
        assert_eq!(ids(Rules { bpm_min: Some(120.), bpm_max: Some(130.), bpm_fold: true, sort: Sort::BpmAsc, ..liked() }), ["a", "b"]);
        assert_eq!(ids(Rules { limit: 1, sort: Sort::Title, ..liked() }), ["a"]);
    }

    #[test]
    fn reads_rules_saved_by_the_webview() {
        let json = r#"{"id":"sp_1","name":"x","rules":{"sources":["liked"],"bpmMin":90,"sort":"bpm_desc","playsDays":7}}"#;
        let p: Playlist = serde_json::from_str(json).unwrap();
        assert_eq!((p.rules.bpm_min, p.rules.sort, p.rules.plays_days, p.rules.limit), (Some(90.), Sort::BpmDesc, 7, 50));
    }
}

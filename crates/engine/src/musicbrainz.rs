//! Asking MusicBrainz the year each album of a library first came out: opt-in, run by the operator, slow on purpose, and
//! resumable.
//!
//! Only artist names and album titles leave the engine. What comes back is kept in one file shared by every user (it is
//! about albums, not about anyone), so an album is asked once. An answer that names no album for sure is kept for a while
//! as "not known"; a busy or failed answer is not an answer (MusicBrainz answers 503 when it is asked too fast), so nothing
//! is kept for that album. MusicBrainz asks for about one request a second and a User-Agent naming a contact
//! (<https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting>).

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use smartplay_core::{
    enrich::{album_key, Failure},
    plays::{Baseline, Play},
    taste::Song,
    years::{self, ReleaseGroup},
};

use crate::lastfm::{artists_to_ask, Outcome};

const API: &str = "https://musicbrainz.org/ws/2/release-group/";

/// About one request a second, a little under.
const GAP: Duration = Duration::from_millis(1100);

/// An album MusicBrainz did not name for sure is asked about again after this long: ninety days.
const UNKNOWN_FOR: i64 = 90 * 24 * 60 * 60;
/// An album whose answer could not be had is left for this long.
const RETRY_FAILED_AFTER: i64 = 6 * 60 * 60;

/// Asking for the release groups of an album.
pub trait Lookup {
    fn release_groups(&self, artist: &str, album: &str) -> Result<Vec<ReleaseGroup>, Failure>;
}

/// MusicBrainz over HTTP, one request at a time, at least `GAP` apart.
pub struct Client {
    agent: ureq::Agent,
    last: std::cell::Cell<Option<Instant>>,
}

impl Client {
    /// A client that tells MusicBrainz who runs it: `contact` is a URL or an email the operator gives.
    pub fn new(contact: &str) -> Client {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(crate::listenbrainz::user_agent(contact))
            .build()
            .into();
        Client {
            agent,
            last: std::cell::Cell::new(None),
        }
    }
}

impl Lookup for Client {
    fn release_groups(&self, artist: &str, album: &str) -> Result<Vec<ReleaseGroup>, Failure> {
        if let Some(wait) = self.last.get().and_then(|l| GAP.checked_sub(l.elapsed())) {
            std::thread::sleep(wait);
        }
        self.last.set(Some(Instant::now()));
        let mut response = self
            .agent
            .get(API)
            .query("query", years::query(artist, album))
            .query("fmt", "json")
            .query("limit", "25")
            .call()
            .map_err(|e| Failure::Temporary(e.to_string()))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(Failure::Temporary(format!("status {status}")));
        }
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| Failure::Temporary(e.to_string()))?;
        years::parse_release_groups(&text)
    }
}

/// What has been asked so far, by `album_key`: the years found, and when an album was not named for sure or could not be
/// asked about.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Cache {
    pub years: HashMap<String, u16>,
    #[serde(default)]
    pub unknown: HashMap<String, i64>,
    #[serde(default)]
    pub failed: HashMap<String, i64>,
}

impl Cache {
    fn needs_asking(&self, key: &str, now: i64) -> bool {
        !self.years.contains_key(key)
            && self
                .unknown
                .get(key)
                .is_none_or(|&at| now - at > UNKNOWN_FOR)
            && self
                .failed
                .get(key)
                .is_none_or(|&at| now - at > RETRY_FAILED_AFTER)
    }
}

/// The albums of `library` as (artist, album), the albums of the artists heard most first, each once, named as the library
/// names them. Songs with no album or no artist are left out.
pub fn albums_to_ask(
    library: &[Song],
    played: &[Play],
    baseline: Option<&Baseline>,
) -> Vec<(String, String)> {
    let mut by_artist: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for song in library {
        let (artist, album) = (song.artist.trim(), song.album.trim());
        if artist.is_empty() || album.is_empty() || !seen.insert(album_key(artist, album)) {
            continue;
        }
        by_artist
            .entry(smartplay_core::normalize::fold(artist))
            .or_default()
            .push((artist.to_string(), album.to_string()));
    }
    let mut order = vec![];
    for artist in artists_to_ask(library, played, baseline) {
        if let Some(mut albums) = by_artist.remove(&smartplay_core::normalize::fold(&artist)) {
            albums.sort();
            order.extend(albums);
        }
    }
    order
}

/// Asks about the albums in `order` that the cache does not hold, at most `limit` of them, and keeps what comes back in
/// `cache`. An album whose answer could not be had is left for later and the run goes on; two in a row mean the service is
/// not answering, and the run ends.
pub fn fill(
    cache: &mut Cache,
    order: &[(String, String)],
    lookup: &dyn Lookup,
    limit: usize,
    now: i64,
) -> Outcome {
    let mut outcome = Outcome::default();
    let mut in_a_row = 0;
    for (artist, album) in order {
        if outcome.asked >= limit {
            break;
        }
        let key = album_key(artist, album);
        if !cache.needs_asking(&key, now) {
            continue;
        }
        outcome.asked += 1;
        match lookup.release_groups(artist, album) {
            Ok(groups) => {
                cache.failed.remove(&key);
                in_a_row = 0;
                match years::original_year(artist, album, &groups) {
                    Some(year) => {
                        cache.unknown.remove(&key);
                        cache.years.insert(key, year);
                        outcome.known += 1;
                    }
                    None => {
                        cache.unknown.insert(key, now);
                        outcome.unknown += 1;
                    }
                }
            }
            Err(Failure::Unknown) => {
                cache.unknown.insert(key, now);
                outcome.unknown += 1;
                in_a_row = 0;
            }
            Err(Failure::Temporary(why)) => {
                cache.failed.insert(key, now);
                outcome.skipped += 1;
                in_a_row += 1;
                if in_a_row >= 2 {
                    outcome.stopped = Some(why);
                    break;
                }
            }
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Answers from a table of (album, groups); an album not in it is a busy service.
    struct Fake {
        answers: HashMap<String, Vec<ReleaseGroup>>,
        asked: RefCell<Vec<String>>,
    }

    impl Lookup for Fake {
        fn release_groups(&self, _artist: &str, album: &str) -> Result<Vec<ReleaseGroup>, Failure> {
            self.asked.borrow_mut().push(album.into());
            self.answers
                .get(album)
                .cloned()
                .ok_or_else(|| Failure::Temporary("busy".into()))
        }
    }

    fn group(title: &str, artist: &str, year: u16) -> ReleaseGroup {
        ReleaseGroup {
            title: title.into(),
            year: Some(year),
            primary_type: Some("Album".into()),
            artists: vec![artist.into()],
        }
    }

    fn song(artist: &str, album: &str) -> Song {
        Song {
            id: format!("{artist}-{album}"),
            artist: artist.into(),
            album: album.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_albums_of_the_artists_heard_most_come_first_each_once() {
        let library = vec![
            song("Quiet", "Q1"),
            song("Loud", "L2"),
            song("Loud", "L1"),
            song("Loud", "L1 (Remastered)"),
            song("Loud", ""),
        ];
        let played = [Play::new("x", &["Loud".to_string()], "", 1)];
        let order = albums_to_ask(&library, &played, None);
        let albums: Vec<&str> = order.iter().map(|(_, a)| a.as_str()).collect();
        assert_eq!(albums, ["L1", "L2", "Q1"]);
    }

    #[test]
    fn years_are_kept_what_is_not_named_for_sure_waits_and_a_busy_service_ends_the_run() {
        let fake = Fake {
            answers: [
                ("A1".to_string(), vec![group("A1", "Band", 1971)]),
                ("A2".to_string(), vec![group("A2", "Someone Else", 1980)]),
            ]
            .into(),
            asked: RefCell::new(vec![]),
        };
        let order: Vec<(String, String)> = ["A1", "A2", "B1", "B2", "B3"]
            .iter()
            .map(|a| ("Band".to_string(), a.to_string()))
            .collect();
        let mut cache = Cache::default();
        let outcome = fill(&mut cache, &order, &fake, 10, 1_000);
        assert_eq!(cache.years.get(&album_key("band", "a1")), Some(&1971));
        assert!(cache.unknown.contains_key(&album_key("Band", "A2")));
        assert_eq!((outcome.known, outcome.unknown, outcome.skipped), (1, 1, 2));
        assert_eq!(outcome.stopped.as_deref(), Some("busy"));
        assert_eq!(
            fake.asked.borrow().len(),
            4,
            "B3 is not asked after two failures"
        );
        // The next run does not ask again what it knows, nor what failed a moment ago.
        fake.asked.borrow_mut().clear();
        fill(&mut cache, &order, &fake, 10, 1_060);
        assert_eq!(*fake.asked.borrow(), ["B3"]);
    }
}

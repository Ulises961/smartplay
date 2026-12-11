//! Plays from the history ListenBrainz keeps for a user: the listens of its API (`GET /1/user/NAME/listens`) and the lines of
//! the archive its export gives (`listens/YEAR/MONTH.jsonl`, one listen a line). Both carry a listen in one shape, described
//! at <https://listenbrainz.readthedocs.io/en/latest/users/json.html>. Fetching and reading files is the engine's job; this
//! reads what they hold.
//!
//! A listen says when it was heard, the artist and the track, and, when the player that sent it knew them, the release, the
//! track's length and how much of it was played: the last two tell a skip from a play heard in full.

use serde::Deserialize;

use crate::enrich::Failure;
use crate::plays::Play;

/// Where a play from ListenBrainz says it came from.
pub const SOURCE: &str = "import:listenbrainz";

#[derive(Deserialize)]
struct Listen {
    listened_at: Option<i64>,
    track_metadata: Option<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    release_name: Option<String>,
    #[serde(default)]
    additional_info: Option<Additional>,
}

/// The documented keys of `additional_info` this reads. A player sends a length or a time played in milliseconds or in
/// seconds, never both.
#[derive(Deserialize, Default)]
struct Additional {
    duration_ms: Option<f64>,
    duration: Option<f64>,
    duration_played_ms: Option<f64>,
    duration_played: Option<f64>,
}

impl Additional {
    fn track_ms(&self) -> Option<u64> {
        milliseconds(self.duration_ms, self.duration)
    }

    fn listened_ms(&self) -> Option<u64> {
        milliseconds(self.duration_played_ms, self.duration_played)
    }
}

fn milliseconds(ms: Option<f64>, seconds: Option<f64>) -> Option<u64> {
    ms.or(seconds.map(|s| s * 1000.0))
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v as u64)
}

impl Listen {
    fn into_play(self) -> Option<Play> {
        let at = self.listened_at.filter(|&t| t > 0)?;
        let meta = self.track_metadata?;
        let extra = meta.additional_info.unwrap_or_default();
        let mut play = Play::new("", &[meta.artist_name], "", at);
        play.title = meta.track_name.trim().to_string();
        play.album = meta.release_name.unwrap_or_default().trim().to_string();
        play.track_ms = extra.track_ms();
        play.listened_ms = extra.listened_ms();
        play.source = SOURCE.into();
        play.is_usable().then_some(play)
    }
}

/// The play a line of an export tells of, or why it is not one.
pub fn from_export_line(line: &str) -> Result<Play, String> {
    let listen: Listen = serde_json::from_str(line).map_err(|e| e.to_string())?;
    listen
        .into_play()
        .ok_or_else(|| "a listen names no time, artist or track".into())
}

#[derive(Deserialize)]
struct Answer {
    payload: Option<Payload>,
    code: Option<i64>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(default)]
    listens: Vec<Listen>,
}

/// One answer of the listens of a user, newest first.
#[derive(Debug, PartialEq)]
pub struct Page {
    pub plays: Vec<Play>,
    /// How many listens the answer held, usable or not: fewer than were asked for means there are no more.
    pub listens: usize,
    /// The time of the oldest listen in it, where the next page (older) starts.
    pub oldest: Option<i64>,
}

/// The plays in an answer of `GET /1/user/NAME/listens`. A user that does not exist is [`Failure::Unknown`]; any other
/// error, or an answer that cannot be read, is [`Failure::Temporary`].
pub fn parse_listens(text: &str) -> Result<Page, Failure> {
    let answer: Answer =
        serde_json::from_str(text).map_err(|e| Failure::Temporary(format!("bad answer: {e}")))?;
    if let Some(code) = answer.code.filter(|c| *c >= 400) {
        let error = answer.error.unwrap_or_default();
        return Err(match code {
            404 => Failure::Unknown,
            _ => Failure::Temporary(format!("error {code}: {error}")),
        });
    }
    let listens = answer
        .payload
        .ok_or_else(|| Failure::Temporary("an answer with no listens".into()))?
        .listens;
    let count = listens.len();
    let oldest = listens.iter().filter_map(|l| l.listened_at).min();
    Ok(Page {
        plays: listens.into_iter().filter_map(Listen::into_play).collect(),
        listens: count,
        oldest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plays::Ended;

    // The shape of the docs' example, trimmed, with the keys a player may add.
    const ANSWER: &str = r#"{"payload":{"count":3,"user_id":"someone","listens":[
        {"inserted_at":1700000100,"listened_at":1700000000,"recording_msid":"x","user_name":"someone",
         "track_metadata":{"artist_name":"Portishead","track_name":"Roads","release_name":"Dummy",
           "additional_info":{"duration_ms":305000,"duration_played_ms":20000,"music_service":"spotify.com"}}},
        {"listened_at":1699990000,
         "track_metadata":{"artist_name":"Massive Attack","track_name":"Teardrop",
           "additional_info":{"duration":330,"duration_played":330}}},
        {"listened_at":1699980000,"track_metadata":{"artist_name":"","track_name":"No one"}}
    ]}}"#;

    #[test]
    fn a_page_gives_its_plays_with_how_they_ended_and_where_the_next_one_starts() {
        let page = parse_listens(ANSWER).unwrap();
        assert_eq!((page.listens, page.oldest), (3, Some(1_699_980_000)));
        assert_eq!(page.plays.len(), 2, "the listen with no artist is left out");
        let roads = &page.plays[0];
        assert_eq!(
            (
                roads.artists.as_slice(),
                roads.title.as_str(),
                roads.album.as_str()
            ),
            (&["Portishead".to_string()][..], "Roads", "Dummy")
        );
        assert_eq!((roads.at, roads.source.as_str()), (1_700_000_000, SOURCE));
        assert_eq!(roads.ended(), Some(Ended::Skip), "20 s of 305");
        let teardrop = &page.plays[1];
        assert_eq!(
            (teardrop.track_ms, teardrop.listened_ms),
            (Some(330_000), Some(330_000))
        );
        assert_eq!(teardrop.ended(), Some(Ended::Full));
    }

    #[test]
    fn a_listen_without_lengths_says_nothing_of_how_it_ended() {
        let play = from_export_line(
            r#"{"listened_at":5,"track_metadata":{"artist_name":"A","track_name":"T"}}"#,
        )
        .unwrap();
        assert_eq!((play.ended(), play.at), (None, 5));
        assert!(
            from_export_line(r#"{"track_metadata":{"artist_name":"A","track_name":"T"}}"#).is_err()
        );
        assert!(from_export_line("not json").is_err());
    }

    #[test]
    fn an_unknown_user_is_told_apart_from_a_service_that_could_not_answer() {
        assert_eq!(
            parse_listens(r#"{"code":404,"error":"Cannot find user: nobody"}"#),
            Err(Failure::Unknown)
        );
        assert!(matches!(
            parse_listens(r#"{"code":429,"error":"slow down"}"#),
            Err(Failure::Temporary(_))
        ));
        assert!(matches!(
            parse_listens("<html>"),
            Err(Failure::Temporary(_))
        ));
        let empty = parse_listens(r#"{"payload":{"count":0,"listens":[]}}"#).unwrap();
        assert_eq!((empty.listens, empty.oldest), (0, None));
    }
}

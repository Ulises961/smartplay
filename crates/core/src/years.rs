//! The year an album first came out, from MusicBrainz's release groups: the year files carry is often a reissue's, and the
//! mixes weigh years (see `mix::era_gap`) and the moods may keep to recent ones. Fetching is the engine's job; this reads the
//! answer of a release-group search (<https://musicbrainz.org/doc/MusicBrainz_API/Search>) and decides, strictly, whether it
//! names the album.
//!
//! What the design learned of MusicBrainz holds here: the top hit is not taken (a wrong one may score as high as the right
//! one), only a release group whose title is the album's and whose credited artist is the album's counts, and when those
//! disagree on the year nothing is decided.

use serde::Deserialize;

use crate::enrich::Failure;
use crate::normalize::{fold, strip_remaster};

/// A release group of an answer.
#[derive(Debug, PartialEq, Clone)]
pub struct ReleaseGroup {
    pub title: String,
    /// The year of the earliest release in the group, when MusicBrainz gives one.
    pub year: Option<u16>,
    /// `Album`, `Single`, `EP`... when given.
    pub primary_type: Option<String>,
    /// The names of the artists credited.
    pub artists: Vec<String>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "release-groups")]
    release_groups: Option<Vec<Group>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    title: String,
    #[serde(rename = "first-release-date", default)]
    first_release_date: Option<String>,
    #[serde(rename = "primary-type", default)]
    primary_type: Option<String>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<Credit>,
}

#[derive(Deserialize)]
struct Credit {
    /// The name as credited, when the answer carries it beside the artist.
    #[serde(default)]
    name: Option<String>,
    artist: Option<CreditedArtist>,
}

#[derive(Deserialize)]
struct CreditedArtist {
    #[serde(default)]
    name: String,
}

/// The year of a date such as `1998` or `1998-05-01`.
fn year_of(date: &str) -> Option<u16> {
    date.trim()
        .get(..4)?
        .parse()
        .ok()
        .filter(|&y| (1000..3000).contains(&y))
}

/// The release groups of an answer to a release-group search. An answer that cannot be read, or one that says what went
/// wrong, is [`Failure::Temporary`]: it says nothing of the album.
pub fn parse_release_groups(text: &str) -> Result<Vec<ReleaseGroup>, Failure> {
    let answer: Answer =
        serde_json::from_str(text).map_err(|e| Failure::Temporary(format!("bad answer: {e}")))?;
    if let Some(error) = answer.error {
        return Err(Failure::Temporary(error));
    }
    let groups = answer
        .release_groups
        .ok_or_else(|| Failure::Temporary("an answer with no release groups".into()))?;
    Ok(groups
        .into_iter()
        .map(|g| ReleaseGroup {
            title: g.title,
            year: g.first_release_date.as_deref().and_then(year_of),
            primary_type: g.primary_type,
            artists: g
                .artist_credit
                .into_iter()
                .flat_map(|c| c.name.into_iter().chain(c.artist.map(|a| a.name)))
                .filter(|n| !n.trim().is_empty())
                .collect(),
        })
        .collect())
}

/// The year `album` by `artist` first came out, from `groups`, or nothing when they do not say it for sure: only the groups
/// titled as the album (remaster notes aside, folded) and credited to the artist (folded) count, and they must agree on one
/// year. When they do not, the albums and EPs among them must; a single of the same name is another release group.
pub fn original_year(artist: &str, album: &str, groups: &[ReleaseGroup]) -> Option<u16> {
    let title = fold(&strip_remaster(album));
    let by = fold(artist);
    if title.is_empty() || by.is_empty() {
        return None;
    }
    let matching: Vec<&ReleaseGroup> = groups
        .iter()
        .filter(|g| fold(&strip_remaster(&g.title)) == title)
        .filter(|g| g.artists.iter().any(|a| fold(a) == by))
        .collect();
    let one_year = |groups: &[&ReleaseGroup]| {
        let mut years: Vec<u16> = groups.iter().filter_map(|g| g.year).collect();
        years.sort_unstable();
        years.dedup();
        (years.len() == 1).then(|| years[0])
    };
    one_year(&matching).or_else(|| {
        let long: Vec<&ReleaseGroup> = matching
            .iter()
            .copied()
            .filter(|g| matches!(g.primary_type.as_deref(), Some("Album" | "EP")))
            .collect();
        one_year(&long)
    })
}

/// The search that asks for the release groups of `album` by `artist`, in MusicBrainz's query syntax: both as phrases, with
/// the characters the syntax gives a meaning escaped.
pub fn query(artist: &str, album: &str) -> String {
    let phrase = |text: &str| {
        let mut out = String::from("\"");
        for c in text.trim().chars() {
            if matches!(c, '"' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    };
    format!(
        "releasegroup:{} AND artistname:{}",
        phrase(&strip_remaster(album)),
        phrase(artist)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The shape of the docs' example: `score` a string, the artist's name under `artist`.
    const ANSWER: &str = r#"{"created":"2026-12-11T00:00:00Z","count":3,"offset":0,"release-groups":[
        {"id":"1","score":"100","title":"Dummy","first-release-date":"1994-08-22","primary-type":"Album",
         "artist-credit":[{"artist":{"id":"a","name":"Portishead","sort-name":"Portishead"}}]},
        {"id":"2","score":"96","title":"Dummy","first-release-date":"2003","primary-type":"Album",
         "artist-credit":[{"artist":{"id":"b","name":"Dummy Tribute Band"}}]},
        {"id":"3","score":"80","title":"Dummy (Remastered)","primary-type":"Album",
         "artist-credit":[{"name":"Portishead","artist":{"id":"a","name":"Portishead"}}]}
    ]}"#;

    #[test]
    fn an_answer_gives_each_group_with_its_first_year_and_its_artists() {
        let groups = parse_release_groups(ANSWER).unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].year, Some(1994));
        assert_eq!(groups[0].artists, ["Portishead"]);
        assert_eq!(groups[2].year, None);
        assert!(matches!(
            parse_release_groups("<html>"),
            Err(Failure::Temporary(_))
        ));
        assert!(matches!(
            parse_release_groups(r#"{"error":"busy"}"#),
            Err(Failure::Temporary(_))
        ));
    }

    #[test]
    fn the_year_is_the_one_of_the_groups_titled_and_credited_as_the_album_and_never_the_top_hit_alone(
    ) {
        let groups = parse_release_groups(ANSWER).unwrap();
        assert_eq!(
            original_year("Portishead", "Dummy (Remastered 2014)", &groups),
            Some(1994)
        );
        assert_eq!(original_year("portishead", "dummy", &groups), Some(1994));
        // Another artist's album of that name is not it, whatever its score.
        assert_eq!(original_year("Someone Else", "Dummy", &groups), None);
        assert_eq!(original_year("Portishead", "Third", &groups), None);
        assert_eq!(original_year("Portishead", "Dummy", &[]), None);
    }

    #[test]
    fn groups_that_disagree_decide_nothing_unless_the_albums_among_them_agree() {
        let group = |year: u16, kind: &str| ReleaseGroup {
            title: "Roads".into(),
            year: Some(year),
            primary_type: Some(kind.into()),
            artists: vec!["Band".into()],
        };
        assert_eq!(
            original_year(
                "Band",
                "Roads",
                &[group(1995, "Single"), group(1994, "Album")]
            ),
            Some(1994)
        );
        assert_eq!(
            original_year(
                "Band",
                "Roads",
                &[group(1990, "Album"), group(2010, "Album")]
            ),
            None
        );
    }

    #[test]
    fn the_query_names_both_as_phrases_and_escapes_what_the_syntax_reads() {
        assert_eq!(
            query("AC/DC", "Live \"At\" Donington (Remastered)"),
            r#"releasegroup:"Live \"At\" Donington" AND artistname:"AC/DC""#
        );
    }
}

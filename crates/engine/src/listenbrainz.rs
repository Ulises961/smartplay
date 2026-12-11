//! Bringing a user's ListenBrainz history in as plays: opt-in, run by the operator, and never on its own.
//!
//! Two ways, as ListenBrainz asks (<https://listenbrainz.readthedocs.io/en/latest/users/api/core.html>): the whole history from
//! the archive its export gives (downloaded by the user, unzipped, and read from disk here: nothing leaves the engine), and
//! the listens since the last one kept from its API, which the docs ask not to use to walk a whole history. The API is asked
//! at most once a second, with a User-Agent that names a contact the operator gives, as its docs require.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use smartplay_core::{
    enrich::Failure,
    listens::{self, Page},
    plays::Play,
};

const API: &str = "https://api.listenbrainz.org/1/user/";

/// ListenBrainz asks for at most one call a second from each client.
const GAP: Duration = Duration::from_millis(1100);

/// The most listens one answer may hold (`MAX_ITEMS_PER_GET` in its docs).
const COUNT: usize = 1000;

/// A busy answer (429) is waited out and asked again this many times; other failures end the run.
const RETRIES: u32 = 3;

/// Asking for the listens of a user, the newest first, before `max_ts` when given.
pub trait Listens {
    fn page(&self, user: &str, max_ts: Option<i64>) -> Result<Page, Failure>;
}

/// ListenBrainz over HTTP, one request at a time, at least `GAP` apart.
pub struct Client {
    agent: ureq::Agent,
    base: String,
    last: std::cell::Cell<Option<Instant>>,
}

impl Client {
    /// A client that tells ListenBrainz who runs it: `contact` is a URL or an email the operator gives.
    pub fn new(contact: &str) -> Client {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(user_agent(contact))
            .build()
            .into();
        Client {
            agent,
            base: API.into(),
            last: std::cell::Cell::new(None),
        }
    }

    fn get(&self, url: &str, max_ts: Option<i64>) -> Result<(u16, Option<u64>, String), Failure> {
        if let Some(wait) = self.last.get().and_then(|l| GAP.checked_sub(l.elapsed())) {
            std::thread::sleep(wait);
        }
        self.last.set(Some(Instant::now()));
        let mut request = self.agent.get(url).query("count", COUNT.to_string());
        if let Some(max) = max_ts {
            request = request.query("max_ts", max.to_string());
        }
        let mut response = request
            .call()
            .map_err(|e| Failure::Temporary(e.to_string()))?;
        let status = response.status().as_u16();
        let reset_in = response
            .headers()
            .get("X-RateLimit-Reset-In")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|e| Failure::Temporary(e.to_string()))?;
        Ok((status, reset_in, body))
    }
}

/// What the client calls itself: `smartplay/VERSION ( CONTACT )`, the form ListenBrainz and MusicBrainz ask for.
pub fn user_agent(contact: &str) -> String {
    format!(
        "smartplay/{} ( {} )",
        env!("CARGO_PKG_VERSION"),
        contact.trim()
    )
}

impl Listens for Client {
    fn page(&self, user: &str, max_ts: Option<i64>) -> Result<Page, Failure> {
        let url = format!("{}{}/listens", self.base, path_segment(user));
        for _ in 0..=RETRIES {
            let (status, reset_in, body) = self.get(&url, max_ts)?;
            match status {
                200 => return listens::parse_listens(&body),
                404 => return Err(Failure::Unknown),
                429 => std::thread::sleep(Duration::from_secs(reset_in.unwrap_or(10).min(120) + 1)),
                _ => return Err(Failure::Temporary(format!("status {status}"))),
            }
        }
        Err(Failure::Temporary("still too many requests".into()))
    }
}

/// `text` as one segment of a URL path: everything but the unreserved characters percent-encoded.
fn path_segment(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The plays of `user` heard after `since` (seconds since the epoch), newest answers first, going back a page at a time.
/// When ListenBrainz cannot answer part-way, the plays read so far are still returned, with why it stopped.
pub fn fetch_since(source: &dyn Listens, user: &str, since: i64) -> (Vec<Play>, Option<String>) {
    let mut plays = vec![];
    let mut max_ts = None;
    loop {
        let page = match source.page(user, max_ts) {
            Ok(page) => page,
            Err(Failure::Unknown) => {
                return (plays, Some("ListenBrainz does not know that user".into()))
            }
            Err(Failure::Temporary(why)) => return (plays, Some(why)),
        };
        plays.extend(page.plays.into_iter().filter(|p| p.at > since));
        match page.oldest {
            // A short answer is the last one; an answer that does not go back further would be asked again forever.
            Some(oldest) if page.listens >= COUNT && oldest > since && max_ts != Some(oldest) => {
                max_ts = Some(oldest);
            }
            _ => return (plays, None),
        }
    }
}

/// The plays of an unzipped ListenBrainz export: every `.jsonl` file under its `listens` folder, one listen a line. Lines that
/// are not listens are counted, not fatal; a folder that is not an export is an error.
pub fn read_export(dir: &Path) -> Result<(Vec<Play>, usize), String> {
    let listens = dir.join("listens");
    if !listens.is_dir() {
        return Err(format!(
            "{} has no listens folder: give the folder the export was unzipped into",
            dir.display()
        ));
    }
    let mut files = vec![];
    let mut folders = vec![listens];
    while let Some(folder) = folders.pop() {
        let entries =
            std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "jsonl") {
                files.push(path);
            }
        }
    }
    files.sort();
    let (mut plays, mut bad) = (vec![], 0);
    for file in files {
        let text =
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            match listens::from_export_line(line) {
                Ok(play) => plays.push(play),
                Err(_) => bad += 1,
            }
        }
    }
    Ok((plays, bad))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Listens on the minutes from `newest` down to `oldest`, served `COUNT` an answer like the API.
    struct Fake {
        times: Vec<i64>,
        asked: RefCell<Vec<Option<i64>>>,
        fail_after: Option<usize>,
    }

    impl Listens for Fake {
        fn page(&self, _user: &str, max_ts: Option<i64>) -> Result<Page, Failure> {
            self.asked.borrow_mut().push(max_ts);
            if self
                .fail_after
                .is_some_and(|n| self.asked.borrow().len() > n)
            {
                return Err(Failure::Temporary("down".into()));
            }
            let listens: Vec<String> = self
                .times
                .iter()
                .filter(|&&t| max_ts.is_none_or(|m| t < m))
                .take(COUNT)
                .map(|t| {
                    format!(
                        r#"{{"listened_at":{t},"track_metadata":{{"artist_name":"A","track_name":"T{t}"}}}}"#
                    )
                })
                .collect();
            listens::parse_listens(&format!(
                r#"{{"payload":{{"listens":[{}]}}}}"#,
                listens.join(",")
            ))
        }
    }

    fn fake(n: i64, fail_after: Option<usize>) -> Fake {
        Fake {
            times: (1..=n).rev().map(|i| i * 60).collect(),
            asked: RefCell::new(vec![]),
            fail_after,
        }
    }

    #[test]
    fn the_listens_after_the_last_one_kept_are_read_page_by_page_and_no_further() {
        let source = fake(2500, None);
        let (plays, stopped) = fetch_since(&source, "someone", 100 * 60);
        assert_eq!(stopped, None);
        assert_eq!(plays.len(), 2400, "the listens after minute 100");
        assert!(plays.iter().all(|p| p.at > 100 * 60));
        assert_eq!(
            *source.asked.borrow(),
            [None, Some(1501 * 60), Some(501 * 60)],
            "each page starts before the oldest of the one before"
        );
    }

    #[test]
    fn a_service_that_stops_answering_keeps_what_was_read() {
        let (plays, stopped) = fetch_since(&fake(2500, Some(1)), "someone", 0);
        assert_eq!(plays.len(), COUNT);
        assert_eq!(stopped.as_deref(), Some("down"));
    }

    #[test]
    fn the_user_agent_names_the_contact_and_a_user_name_is_one_path_segment() {
        assert_eq!(
            user_agent(" https://example.org/me "),
            format!(
                "smartplay/{} ( https://example.org/me )",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert_eq!(path_segment("a b/c?d"), "a%20b%2Fc%3Fd");
        assert_eq!(path_segment("rob_1.x~"), "rob_1.x~");
    }

    #[test]
    fn an_export_is_read_from_its_listens_folder_and_a_folder_that_is_not_one_is_refused() {
        let dir = std::env::temp_dir().join(format!("smartplay-lb-{}", std::process::id()));
        let month = dir.join("listens").join("2026");
        std::fs::create_dir_all(&month).unwrap();
        std::fs::write(
            month.join("11.jsonl"),
            "{\"listened_at\":5,\"track_metadata\":{\"artist_name\":\"A\",\"track_name\":\"T\"}}\nnot a listen\n\n",
        )
        .unwrap();
        std::fs::write(dir.join("feedback.jsonl"), "{\"not\":\"a listen\"}\n").unwrap();
        let (plays, bad) = read_export(&dir).unwrap();
        assert_eq!((plays.len(), bad), (1, 1));
        assert!(read_export(&month).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

# Running the engine, and its commands

The engine is a small HTTP service: it pairs with your server through a one-time code and answers each user the plugin sends
it with playlists. On a Navidrome stack it runs as a container (see [deploy/README.md](../deploy/README.md)). To run it
without Docker:

```bash
cargo build --release -p smartplay-engine
mkdir -p data
./target/release/smartplay-engine serve --bind 0.0.0.0:7788 --data ./data
```

On first start the engine creates a server entry called `default` and prints a banner with a one-time code, valid for 15
minutes. It prints a new one on every start while no server is paired. Do not publish the engine's port to the internet; if
the engine runs on another host than Navidrome, put it behind HTTPS.

```bash
smartplay-engine servers list              # paired or waiting for enrollment
smartplay-engine servers add NAME          # another server entry, with a fresh code
smartplay-engine servers remove NAME       # revokes its token at once; deletes its library copies, decisions, plays and play counts
```

The commands take `--data DIR` for the engine's data folder (`/state` in the container).

## Artist names

A library often names one artist several ways (`Los Redondos`, `Patricio Rey y sus Redonditos de Ricota`). The engine joins
the spellings that differ only in case, accents or `&`/`y`/`and`, and the ones with strong evidence; the rest it only suggests.
You decide the rest, per user, and the decision is kept in the engine's data folder (names in the library are never changed):

```bash
smartplay-engine artists list SERVER USER                    # decisions, joined spellings, suggestions
smartplay-engine artists same SERVER USER "NAME" "NAME"      # one artist
smartplay-engine artists different SERVER USER "NAME" "NAME" # two artists, and stop suggesting them
```

`SERVER` is the name from `servers list`; `USER` is the Navidrome user name. The next playlist uses the decision.

## Plays and data

```bash
smartplay-engine import SERVER USER FILE [--source NAME]   # plays from a file of JSON lines, no network
smartplay-engine purge SERVER USER                          # deletes everything held about one user
```

`import` reads lines like `{"at": seconds, "artist": ..., "title": ...}`; a play already kept is not added again.

## Last.fm (optional)

Two commands use Last.fm, and nothing else does. Both are run by the operator, with the operator's own API key (passed for the
one command in `SMARTPLAY_LASTFM_KEY`, so that it is not kept on the machine), and neither runs on its own:

- `enrich SERVER USER [--limit N]` asks Last.fm for the tags, the close artists and the most played tracks of the artists of a
  library, a few hundred a run (three requests each), the ones the user hears most first. It sends artist names and your API
  key, and nothing else. What it answers widens the mixes for every user, and the play counts rank the `Hits` mood.
- `import-lastfm SERVER USER --lastfm-user NAME [--pages N]` brings the history of a user's Last.fm account in as plays. It
  sends the Last.fm user name and your API key, and nothing of the library.

What Last.fm gives is Last.fm's, and its [API terms](https://www.last.fm/api/tos) apply to your key: non-commercial use, and
credit to Last.fm. smartplay stores the tags, close artists and most played tracks for the artists of your own library, a
small part of the 100 MB the terms allow.

## MusicBrainz: the years albums came out (optional)

The year a file carries is often a reissue's: a 1975 album remastered in 2011 says 2011. The mixes weigh years a little (artists
far apart in years fit less well) and a mood may keep to recent songs, so the year the album first came out is better:

```bash
SMARTPLAY_CONTACT=you@example.org smartplay-engine enrich-years SERVER USER [--limit N]
```

It asks MusicBrainz about the albums of the library, the albums of the artists heard most first, 200 a run by default and one a
second, as MusicBrainz asks. It sends artist names and album titles, and nothing else; MusicBrainz requires every client to
name a contact in its User-Agent, so set `SMARTPLAY_CONTACT` to a URL or an email of yours for the one command. A year is kept
only when the release groups titled as the album and credited to its artist agree on it (the albums and EPs among them, when a
single has the same name): MusicBrainz's top hit is never taken alone. What it finds is kept in `enrichment-musicbrainz.json`,
shared by every user; run it again to go on where it stopped. An album it could not name is asked again after 90 days.

What MusicBrainz gives is under its own licences: <https://musicbrainz.org/doc/About/Data_License>.

## ListenBrainz (optional)

Plays heard elsewhere (another server, a phone, a streaming service whose player sends its listens to ListenBrainz) can come
in from a ListenBrainz account. Like the Last.fm commands, it is run by the operator and never on its own:

```bash
smartplay-engine import-listenbrainz SERVER USER --export DIR              # the whole history, no network
SMARTPLAY_CONTACT=you@example.org \
smartplay-engine import-listenbrainz SERVER USER --listenbrainz-user NAME  # what came since the last listen kept
```

- `--export DIR` reads the archive ListenBrainz's export gives (ask for it in your ListenBrainz settings, download it and
  unzip it into `DIR`). It is read from disk: nothing is sent. Use it for the whole history: ListenBrainz asks clients not to
  walk a whole history through its API.
- `--listenbrainz-user NAME` asks the ListenBrainz API for the listens after the newest one already kept from ListenBrainz (the
  last 30 days the first time, or `--days N`), at most one request a second. It sends the ListenBrainz user name and nothing
  of the library. ListenBrainz requires every client to name a contact in its User-Agent: set `SMARTPLAY_CONTACT` to a URL or
  an email of yours for the one command; it is sent to ListenBrainz and kept nowhere.

Run the second one on a timer (cron, a systemd timer) to keep the history current. A listen that says how long the track is and
how much of it was played tells a skip from a play; the others count as plays. Songs the server does not hold still count:
they say who is heard together, but they never start a mix.

## Using a playlist as a source for a smart playlist

`smartplay` is an ordinary playlist, so Navidrome's smart playlists can use it as their source with `inPlaylist`, for example to
keep only unplayed songs, or songs of one genre, in random order:

```json
{
  "name": "Fresh from smartplay",
  "all": [
    { "inPlaylist": { "id": "<id of the smartplay playlist>" } },
    { "is": { "genre": "Rock" } },
    { "lt": { "playcount": 1 } }
  ],
  "sort": "random",
  "limit": 10
}
```

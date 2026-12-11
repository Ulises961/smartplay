# Privacy

smartplay is self-hosted software. Its authors run no service, receive no data, keep no accounts and include no telemetry.
Whoever runs the engine (the operator) holds all the data and decides what, if anything, is sent to the outside services
below. This is a description of what the software does, not legal advice.

## Who it acts for

Nothing runs for a user the Navidrome admin has not granted to the plugin. A granted user cannot opt out alone: ask the admin
to remove the grant, and the operator to `purge` the user. One user's listening never feeds another user's playlists.

## What is stored

Everything is stored on the machine that runs the engine, in its data folder:

- each granted user's library (their songs as the server lists them) and their decisions about artist names;
- **a history of their plays, kept for two years and then dropped**: for each play, the song, its artists, the time it started
  and, when the source says, the title, album, length, how much was heard, and where the play was reported from (the
  Navidrome plugin, a file, Last.fm, ListenBrainz). This is a history of listening, and the playlists are made from it;
- the play counts of the first copy of the library the engine received, and the artists of the albums the plugin last listed
  as recent;
- what Last.fm said of artist names, if `enrich` was run (`enrichment-lastfm.json`), and the years albums first came out, as
  MusicBrainz gave them, if `enrich-years` was run (`enrichment-musicbrainz.json`). Both are about artists and albums, not
  about anyone, and are shared by every user. Delete a file to remove what it holds.

`servers remove NAME` deletes the library copies, decisions, plays, play counts and recent artists of that server's users;
`purge SERVER USER` does the same for one user.

## What is sent, and to whom

The plugin talks only to the engine. The engine talks to an outside service only when the operator runs one of these
commands, and never on its own:

| Command | Service | What it sends |
|---|---|---|
| `enrich` | Last.fm | Artist names of the library, and the operator's API key. |
| `import-lastfm` | Last.fm | The Last.fm user name, and the operator's API key. Nothing of the library. |
| `import-listenbrainz --listenbrainz-user` | ListenBrainz | The ListenBrainz user name, and the contact the operator gives in `SMARTPLAY_CONTACT` (in the User-Agent, as ListenBrainz requires). Nothing of the library. |
| `import-listenbrainz --export` | none | Nothing: the export is read from disk. |
| `enrich-years` | MusicBrainz | Artist names and album titles of the library, and the contact in `SMARTPLAY_CONTACT` (in the User-Agent, as MusicBrainz requires). |
| `import` | none | Nothing: the file is read from disk. |

Each service's own terms and privacy policy apply to what it receives. API keys and contacts are passed for the one command
in environment variables and are not written to disk by smartplay.

## The operator's part

The operator is responsible for how the software is used, including telling the users of their server that their listening
is kept and what it is used for.

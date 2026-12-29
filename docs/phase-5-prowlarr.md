# Phase 5: Prowlarr

Work order for the fourth personality (issue #12). Read `docs/DESIGN.md`
first (sections 2, 4 to 9 for the goals, the architecture and the targets,
7 and 21.13 for the user agents, 15 to 18 for what the Radarr milestones
decided, 19 for what is open), then `docs/audit/README.md` (what goldens
cannot see), then `docs/phase-4-radarr.md`, the template this document
follows. Prowlarr differs from the two earlier personalities more than
Radarr differed from Sonarr: it has no media, no parser, no decision engine
and no import, and its core is a part Unarr has no twin of, the indexer
definitions and the engine that runs them.

## Goal

`unarrd --personalities sonarr,radarr,prowlarr` also replaces Prowlarr: port
9696, `/api/v1`, `prowlarr.db` and `config.xml` imported, the official
Prowlarr web UI embedded, the same API key. The applications it feeds,
inside Unarr or outside it, keep being synced and keep searching and
grabbing through it.

## The map

Taken on 1 December 2026 from `main` at `3cfb375` and from Prowlarr's source
at `v3.1.0.5799`, the latest stable release (`master` branch of the
Servarr update server, 23 November 2026). The maintainer's NAS runs that
release (linuxserver image `3.1.0.5799-ls170`, database at migration 44):
it is the pin. The facts about the installation below are read from the
maintainer's backup, which stays out of the tree (it carries credentials).

### Prowlarr in numbers

| Area | In Prowlarr 3.1.0 | Unarr has |
|------|-------------------|-----------|
| API | 129 operations on 93 paths (`src/Prowlarr.Api.V1/openapi.json`), against 280 routes counted for Sonarr and 259 for Radarr by audits 3 and 8 | the shared ones, below |
| Database | 20 tables, 44 migrations; the log in `logs.db` beside `prowlarr.db` | the shared tables |
| Code | `NzbDrone.Core` 82 thousand lines of C#, of which `Indexers/` 37 thousand (the Cardigann engine 3.5), `Applications/` 5.2; `Prowlarr.Api.V1` 4.6 | |
| Cardigann definitions | 583 YAML files (schema v11; v12 holds one more, the update service falls back to v11 for the rest): 445 private, 59 semi-private, 79 public; answers parsed as HTML 406, JSON 148, XML 29; login by `get` 155, `cookie` 140, `form` 124, `post` 83, none 81; 48 mention a captcha; 21 kinds of filter | none |
| Native indexers | 64 classes under `Indexers/Definitions`: Newznab (18 presets and a generic one), Torznab (3 and a generic one), Cardigann itself, Torrent RSS, TorrentPotato, five base classes (Gazelle, UNIT3D, AvistaZ, SpeedApp...) and some 50 sites | the Newznab and Torznab consumer (`unarr-core/src/indexers`, 3.5 thousand lines of Rust) |
| Applications | Sonarr, Radarr, Lidarr, Readarr, Whisparr, Mylar, LazyLibrarian; sync levels Disabled, AddOnly, FullSync; app profiles | the server side of the sync (`scripts/prowlarr-replay.py` replays Prowlarr's calls into it) |
| Indexer proxies | FlareSolverr, HTTP, SOCKS4, SOCKS5, applied by tag | one proxy for the whole personality (`outbound.rs`, `config/host`) |
| Download clients (for a grab from Prowlarr's search) | 16 kinds | SABnzbd, NZBGet, qBittorrent, Transmission |
| Notifications | 20 kinds; events: grab, health issue and restored, application update | Discord, webhook, Plex transports |
| Health checks | 20, of which 11 about indexers, applications, proxies and definitions | the machinery and the shared checks |
| Scheduled tasks | 9: messaging cleanup, cache, update check, health, housekeeping, history cleanup, definitions update (daily), application indexer sync (6 hours), backup | the queue, executor and scheduler |
| Housekeepers | 15 | the machinery |
| UI strings | 822 in `en.json` | the localisation machinery |

### The API, by what Unarr already serves

- **Shared with Sonarr and Radarr, reusable with Prowlarr's shapes checked
  by goldens**: `system/status`, `system/task`, `system/backup` and the
  restore, `system/restart`, `system/shutdown`, `system/routes`, `health`,
  `command`, `tag` and `tag/detail`, `customfilter`, `config/host`,
  `config/ui`, `config/downloadclient`, `log`, `log/file`, `update`,
  `localization`, `filesystem`, `downloadclient` and `notification` with
  their `schema`, `test`, `testall`, `action` and `bulk`, `/ping`, `/login`,
  `/logout`, `/api`, `/content`, the SignalR hub.
- **Prowlarr's own**: `indexer` (its resource carries the definition name,
  privacy, protocol, capabilities, app profile and the definition's fields),
  `indexer/categories`, `indexerstatus`, `indexerstats`, `indexerproxy`,
  `applications`, `appprofile`, `history` (`indexer`, `since`), `search`
  (`GET`, `POST`, `bulk`), `config/development`.
- **The served side, outside the API prefix and keyed by `apikey`**:
  `GET /{id}/api` (also `/api/v1/indexer/{id}/newznab`): Newznab or Torznab
  `t=caps`, `search`, `tvsearch`, `movie`, `music`, `book`, answered in the
  protocol's XML with Prowlarr's categories; `GET /{id}/download` (also
  `/api/v1/indexer/{id}/download`): the release fetched through Prowlarr,
  the link carried AES-encrypted with the `DownloadProtectionKey` of the
  `Config` table, or a redirect when the indexer allows it. This is what the
  applications' indexers point at (`http://prowlarr:9696/{id}/`), and what
  the maintainer's Sonarr and Radarr in Unarr call today.

### The tables

`Config`, `Users`, `Tags`, `ScheduledTasks`, `Commands`, `CustomFilters`,
`UpdateHistory`, `DownloadClients`, `DownloadClientStatus`, `Notifications`,
`NotificationStatus` have counterparts in Unarr's schema and importers.
New: `Indexers` (settings are JSON whose fields come from the definition),
`IndexerStatus` (with the cookies a login left, and their expiry),
`IndexerDefinitionVersions`, `IndexerProxies`, `Applications`,
`ApplicationStatus`, `ApplicationIndexerMapping` (Prowlarr's indexer id to
each application's indexer id), `AppSyncProfiles`, `History` (one row per
query, RSS, grab or auth, with its `Data`: source, host, query, categories,
elapsed time, results, the URL of a grab).

### The definitions and where they come from

- **The engine** (`Indexers/Definitions/Cardigann`): a definition gives
  links, capabilities and categories, the settings the UI shows, a login
  (method, path, inputs, selectors for errors and for success, a captcha),
  search paths with inputs and a Go-template syntax for the query, the rows
  and fields to read (CSS selectors over HTML, JSON paths, XML), the filters
  applied to each field, and the download (selectors, infohash, a request
  before). Unarr has no part of it: the consumer side it has reads Newznab
  and Torznab XML only.
- **The server**: on start and every 24 hours the original asks
  `https://indexers.prowlarr.com/master/12` for the list, fetches a missing
  definition one by one and the whole set as `package.zip`, keeps them under
  `<AppData>/Definitions`, and reads `<AppData>/Definitions/Custom` for the
  user's own. Without the server it reads what is on disk. Eighteen
  definitions are blocked from the server because they moved to C#.
- **The public repository** (`github.com/Prowlarr/Indexers`,
  `definitions/v11` and `v12`) is what the server serves. 69 commits touched
  `definitions/v11` between 1 September and 1 December 2026, on 61 distinct
  days: almost all are the automated sync from Jackett's definitions,
  near daily. Prowlarr itself released four times in the same months.
  The definitions change about fifteen times as often as the releases.
- **A backup does not carry them**: `<AppData>/Definitions` is in the
  original's data folder, but the zip of its backups holds only
  `prowlarr.db`, `config.xml` and `INFO` (checked on the maintainer's), and
  `IndexerDefinitionVersions` is empty. Which version of each definition the
  installation ran is not recorded anywhere Unarr imports: after a restore
  the original fetches them again, and Unarr's Prowlarr has to have
  definitions of its own from its first start (decision 7).

### The maintainer's installation

From the backup (row counts): `Indexers` 20, `IndexerStatus` 20,
`IndexerProxies` 1, `Applications` 3, `ApplicationStatus` 3,
`ApplicationIndexerMapping` 55, `AppSyncProfiles` 2, `DownloadClients` 2,
`DownloadClientStatus` 1, `Notifications` 1, `Tags` 5 (`flaresolverr`,
`music`, `books`, `movies`, `tv`), `CustomFilters` 2, `Config` 9,
`ScheduledTasks` 9, `Users` 1, `Commands` 408, `IndexerDefinitionVersions`
0, `History` 21,185 (one month, 1 November to 1 December: 188 of event type
1, 4,781 of type 2, 16,216 of type 3). `config.xml`: forms authentication,
disabled for local addresses, allowed hosts and trusted networks set, no URL
base.

The twenty indexers, fed to Unarr's Sonarr and Radarr and to the original
Lidarr:

| Indexers | Kind in 3.1.0 | What Unarr needs |
|----------|---------------|------------------|
| NZBgeek, NZBFinder, NzbPlanet, altHUB, Miatrix, NinjaCentral, NzbNoob, DrunkenSlug | Newznab presets | the Newznab consumer Unarr has, and an API key |
| Usenet Crawler, Treasure Maps | Newznab, not presets | the same |
| TheRarBg (`therarbg.com/api/torznab`), Mularr (on the LAN) | Torznab | the Torznab consumer Unarr has |
| Knaben | native C# (`Knaben.cs`, a JSON API) | a port of one class |
| The Pirate Bay | Cardigann, public, a JSON API | the engine, JSON |
| LimeTorrents, kickasstorrents (`kickasstorrents-ws`) | Cardigann, public, HTML | the engine, HTML |
| TorrentDownload, Uindex, EZTV | Cardigann, public, HTML, tagged `flaresolverr` | the engine, HTML, FlareSolverr |
| Il Corsaro Blu | Cardigann, semi-private, a form login (user name and password), tagged `flaresolverr` | the engine, the login, the cookies kept, FlareSolverr |

So 12 Newznab and Torznab, 1 native, 7 Cardigann definitions, one of them
with a login, four behind the solver. The solver is Byparr, configured as
the one indexer proxy, of the FlareSolverr implementation, on the
`flaresolverr` tag. The seven definitions together use 14 of the 21 filters
(`andmatch`, `append`, `dateparse`, `diacritics`, `prepend`, `querystring`,
`re_replace`, `regexp`, `replace`, `split`, `timeago`, `tolower`,
`toupper`, `trim`), HTML and JSON answers (no XML), and one login method
(`form`). No captcha.

Applications: Sonarr and Radarr (both Unarr's) and Lidarr (the original),
all three at full sync; app profiles "Standard" and "Search only". Download
clients: NZBGet and qBittorrent, both among Unarr's four. Notifications:
Discord.

Tags and app profiles, which the sync's goldens follow:

| Tags | Applications | Indexers |
|------|--------------|----------|
| `movies`, `tv`, `music` | Radarr `movies`, Sonarr `tv`, Lidarr `music` | NZBgeek, NZBFinder, NzbPlanet, The Pirate Bay, Knaben, TheRarBg, altHUB, Miatrix, NinjaCentral, Usenet Crawler, NzbNoob, DrunkenSlug, Treasure Maps |
| `flaresolverr`, `music`, `movies`, `tv` | | TorrentDownload, Uindex, Il Corsaro Blu |
| `movies`, `tv` | | kickasstorrents.ws |
| `flaresolverr`, `tv` | | EZTV |
| `tv` | | LimeTorrents (so kept out of Radarr and Lidarr: issue #31's workaround) |
| `books`, `music`, `movies`, `tv` | | Mularr |

App profile "Search only":
NZBFinder, EZTV, LimeTorrents, TheRarBg, NzbNoob, DrunkenSlug, Treasure
Maps; "Standard" for the other thirteen.

Issue #31 belongs here: LimeTorrents' latest releases are lost between the
indexer and the apps. Prowlarr 3.1.0's changelog has "Multiple categories
support for Cardigann definitions", which may be the cause or the cure; the
recording of 5c settles which, with the original at the pin.

## Where the earlier phases left things

From `main` at `3cfb375` (1 December 2026): 147 thousand lines of Rust (core
96, API 38, mocks 8, importer 3, daemon 3), 882 tests, some 850 golden
requests for Sonarr and 1,000 for Radarr, CI green. Sonarr and Radarr run on
the maintainer's NAS in one container (issue #10, the soak counting since 23
November).

**Already parameterised by personality:** ports, API prefix, application
name, database and log file names, data directory, backup names, the
emulated version and migration (`upstream/<app>.pin`,
`unarr-core/src/pin.rs`), the importer and the defaults (`unarrd` `open_database`),
the migration sets (`unarr-core/src/db.rs`), the router and feed
(`routes::api_router`, `feed_router`), the schema catalogue
(`unarr-api/src/schemas.rs`), the strings, the embedded UI (`ui.rs`), the
`PUT` resources (`lib.rs`), one set of HTTP clients with the personality's
proxy, certificates and user agent (`http::Clients`, `http::user_agent`),
one runtime, scheduler and log dispatcher per personality, the panic
boundary (section 20). `Personality::Lidarr` exists and falls back to
Sonarr's tables in each `match` on the type (some thirty); a fourth variant follows the same
road, with its own arm in each.

**What `--personalities prowlarr` does today:** nothing; the daemon does not
know the name.

**Hard-wired, to be made a choice for Prowlarr:**

- `unarr-core/src/lib.rs`: the `Personality` type (port 9696, `/api/v1`,
  `Prowlarr`, `prowlarr.db`, `unarr-prowlarr.db`), and `docs/DESIGN.md`
  section 4's diagram. The first task of 5a.
- `unarrd/src/main.rs`: the personality's name, the importer, the defaults.
- `unarr-api`: the router has no notion of routes outside the API prefix
  other than the calendar feed and `/api`: `/{id}/api` and `/{id}/download`
  are new, keyed by the `apikey` parameter. `ui.rs` embeds `ui/sonarr/` and
  `ui/radarr/`; the login form's `rememberMe` differs by personality.
- `unarr-core/src/http.rs`: one set of clients per personality. Prowlarr
  chooses a proxy per indexer (indexer proxies by tag) and keeps cookies per
  indexer: a client per proxy, and a cookie store per indexer.
- `unarr-core/src/pin.rs` and `build.rs`: `upstream/prowlarr.pin`.
- Tooling: `scripts/<app>-fixture.sh` (one per application),
  `scripts/arr-anonymize.py --app`, `record-golden.py`, `route-audit.py`,
  `http-audit.py`, `compare-originals.py`, `upstream-triage.py` and
  `pin-bump.py` (one upstream per application; the definitions are a second
  one), the Makefile, CI's UI cache, the image's health check.
- The mocks: `scripts/mock-servarr.py` and `unarr-mock` play the indexers
  (Newznab and Torznab) and the download clients; Prowlarr needs them to play
  the trackers (HTML, JSON and XML sites, a login) and the applications
  (Sonarr's, Radarr's and Lidarr's indexer API, for the sync).

**Reusable as they are:** authentication and users, allowed hosts, trusted
networks, forwarded headers, the HTTP layer outside the bodies (section 22),
the SignalR hub and its recording, `config.xml`, backups and the restore,
log files and the cleansing of keys in them, health, the command queue,
executor and scheduler, tags, custom filters, the provider CRUD on a schema
catalogue with status and back-off, the Discord and webhook transports, the
four download clients (to add a release, not to track it), the Newznab and
Torznab consumer (`indexers/{client,rss,caps}.rs`: Prowlarr's Newznab and
Torznab indexers are the same requests), the global proxy settings, the
contract harness, `record-golden.py`, the anonymiser's machinery.

**With no counterpart:** the definitions engine, the native indexers, the
definitions' source and update, the served Newznab and Torznab (Unarr reads
that XML, never writes it), the download proxy and its protected links,
query and grab limits per indexer, Prowlarr's search across indexers and
its release resource, the standard category tree and each indexer's mapping
to it, indexer proxies (FlareSolverr above all), the applications and their
sync, app profiles, the statistics, Prowlarr's history.

**What is not there at all:** the series and movie families. Nothing of
`tv/`, `movies/`, the parsers, the decision engine, the import or the
metadata providers is used by this personality. Its weight is in the
indexer layer.

## How the fourth personality is added

Decided in phase 4 and kept: parallel modules, shared generics, extraction
only on second use, the earlier goldens as the safety net (no Sonarr or
Radarr golden re-recorded by this phase), migrations per personality, router,
schemas, UI and strings per personality. Added for Prowlarr:

- **A `prowlarr/` family** in `unarr-core` (indexer definitions, engine,
  native indexers, search, the served protocol, applications, statistics,
  history) and `routes/prowlarr/` in `unarr-api`, as `movies/` and
  `routes/radarr/` were.
- **The consumer side moves only when shared.** Prowlarr's Newznab and
  Torznab indexers make the requests `unarr-core/src/indexers` already
  makes. What Prowlarr needs of it is moved to a neutral place in its own
  commit, with both earlier replays green before and after.
- **Sonarr and Radarr in the same process stay clients over HTTP**, as the
  originals are (decision 2 below, recommended).
- **The definitions are data, not code.** The engine reads the YAML as the
  original does; no definition is translated into Rust. A native indexer is
  ported as code, as the original has it.

## Scope, in five milestones

Issue #12 guessed three: read-only; indexers and engine; applications and
the rest. The map and decision 1 change it:

- **The served protocol does not depend on the engine.** Newznab and Torznab
  indexers, about a third of the known list, go through the same search,
  limits, history, categories and served XML as a Cardigann one, and Unarr
  can already reach them and mock them. Serving them first proves the whole
  chain between the applications and an indexer before the largest unknown
  is started.
- **The engine is the one part with no twin and no shape to copy.** In a
  milestone of its own its size is measured, not guessed, and the milestone
  can be cut again if it grows, as 4c was.
- **The application sync is not needed to replace Prowlarr on the NAS.**
  The applications already hold indexers pointing at
  `http://prowlarr:9696/{id}/` with Prowlarr's API key; the importer keeps
  the ids and the key, so those indexers keep working before any sync is
  run. The sync goes with the writes, last.
- **Every indexer the original supports** (decision 1): the whole engine
  in 5c, and the native indexers, some 65 classes in 26 thousand lines of
  C#, in a milestone of their own, 5d, after the engine and before the
  rest, so that 5e closes the phase on a complete catalogue.

Each milestone lands on `main` on its own, with its status table appended
here, as the Radarr milestones did.

### 5a. Prowlarr, read-only

1. **The fourth personality** (first, in its own commit): `Personality::Prowlarr`
   with port, prefix, names and files; `docs/DESIGN.md` section 4's diagram
   and table; the `prowlarr` name in `unarrd`. (`prowlarr` is a branch
   flavor, approved by the maintainer; `CLAUDE.md` is updated apart.)
2. **Oracle and fixture.** `upstream/prowlarr.pin` (3.1.0.5799);
   `scripts/prowlarr-fixture.sh` beside the other two: the tarball pinned
   by SHA-256, started without Docker, tasks frozen, the definitions server
   out of reach so the definitions come from a copy of `Prowlarr/Indexers`
   pinned for the fixture and put in its `Definitions` folder (the original
   falls back to the disk); `make ui-prowlarr`, `make
   golden-prowlarr`, `make prowlarr`. The anonymiser for `prowlarr.db`
   (decision 3). The fixture is the maintainer's backup (above), anonymised:
   twenty indexers, three applications, one proxy, a month of history.
3. **Per-personality plumbing**: migrations, router (with the routes outside
   the prefix), schemas, strings, UI embed, `PUT` resources, HTTP clients,
   importer and defaults selection, the test harness, CI fetching and caching
   three UIs, the image embedding them.
4. **The definitions, read and not run**: the YAML loaded (from the fixture's
   copy, or from the source of decision 7 at run time) for what the read endpoints show: the
   definition's settings as the indexer's fields, its capabilities and
   categories, its privacy and protocol. `indexer/schema` lists the whole
   catalogue, as the original does.
5. **Importer** (`unarr_import::prowlarr`): `prowlarr.db` at migration 44
   (state the accepted range), every table of the map, `config.xml`; the
   `Definitions` folder of a data directory when it imports one in place
   (a backup has none). Every table it skips is logged.
6. **Read endpoints** under `/api/v1`: `indexer`, `indexer/{id}`,
   `indexer/schema`, `indexer/categories`, `indexerstatus`, `indexerstats`,
   `indexerproxy`, `applications`, `appprofile`, `history` and its two
   forms, `downloadclient`, `notification`, `tag`, `tag/detail`,
   `customfilter`, every `config/*`, the providers' schemas, `system/*`,
   `health`, `log`, `update`, `localization`, `initialize.json`.
   Authentication, allowed hosts, SignalR and the embedded Prowlarr UI as for
   the others.

Exit: the Prowlarr UI browses indexers, search (the page, not a search),
history, statistics, every settings page and the system pages on 9696, with
Sonarr and Radarr on 8989 and 7878 in the same process; the read goldens
replay; three personalities' idle memory is measured.

Depends on the list: only through the fixture (which indexers and
definitions the importer and the goldens meet). The fixture is known.

### 5b. Search and the served protocol, on Newznab and Torznab indexers

1. **Search across indexers**: Prowlarr's `ReleaseSearchService` for the
   indexers of one request (by id, by tag, by protocol, by category), query
   types `search`, `tvsearch`, `movie`, `music`, `book`, the parameters each
   indexer's capabilities allow, the category mapping to the standard tree
   and back, the limits per indexer (queries and grabs), the time-out
   (per indexer since 3.1.0), the indexer status and back-off.
2. **Newznab and Torznab indexers**, generic and preset, on the consumer the
   other personalities use: requests, capabilities, the XML read, the test.
3. **The served side**: `/{id}/api` and `/api/v1/indexer/{id}/newznab`
   answering `t=caps` and each search type in the protocol's XML, as the
   original writes it (attributes, categories, dates, sizes, enclosures,
   errors as Newznab error codes); `/{id}/download` and its API twin, with the
   link protected as the original protects it, the redirect setting, the
   grab limits, the `Retry-After` of an indexer over its limits.
4. **Prowlarr's own search**: `GET` and `POST search`, `search/bulk`, a grab
   to one of the four download clients from Prowlarr's UI.
5. **History and statistics** of queries, RSS and grabs, as the original
   writes them, with the source read from the user agent (section 21.13) and
   the host.
6. **Health and commands** of the milestone: indexer status and long-term
   status, the download client check, `CheckHealth`, `CleanUpHistory`,
   `Housekeeping` for what is stored so far.
7. **Indexer writes** for Newznab and Torznab: add, update, delete, test,
   test all, bulk.

Exit: on the fixture with the mock indexers, Unarr's Sonarr and Radarr, in
the same process, search and grab through Unarr's Prowlarr over HTTP, with
the indexer URLs the import kept; the requests the real Sonarr and Radarr
make to Prowlarr (RSS, the searches of each kind, the test, the grab)
replay against Unarr with the original Prowlarr's answers; the served XML,
the history and the statistics equal the oracle.

Depends on the list: twelve of the twenty indexers (ten Newznab, two
Torznab) are served by the end of this milestone, so most of the
maintainer's Usenet searches already go through Unarr's Prowlarr.

### 5c. The definitions engine

1. **The source of the definitions** as decision 7 says, with the daily
   update task and the health checks about definitions
   (`IndexerNoDefinitionCheck`, `OutdatedDefinitionCheck`).
2. **The engine**: requests (paths, inputs, templates, the keywords'
   filters, the categories), the answer read as HTML, JSON or XML, rows and
   fields, the filters, the login methods with cookies kept in
   `IndexerStatus` and the relogin, the download (selectors, infohash,
   magnet, a request before), errors as the original words them. All of it
   (decision 1): every filter, HTML, JSON and XML answers, every login
   method (`get`, `post`, `form`, `cookie`), 2FA fields, the captcha shown
   to the UI as the original shows it.
3. **The native indexer of the maintainer's list**: Knaben, so that the
   list is complete at the end of this milestone; the other natives are
   5d's.
4. **FlareSolverr**, the indexer proxy of that implementation, applied by
   tag: four of the seven definitions (TorrentDownload, Uindex, EZTV, Il
   Corsaro Blu) go through it on the NAS, to Byparr. The solver's API is
   mocked as the trackers are; its cookies and user agent are handed to the
   indexer's requests as the original hands them. HTTP and SOCKS proxies in
   5e.
5. **Vectors**: each definition of the list, against the mock trackers, for
   search, RSS, login and download, recorded from the original at the pin
   (decision 4); the engine's own unit tests ported from
   `NzbDrone.Core.Test/IndexerTests` where the original has them. The
   features no definition of the list uses (XML, the other logins, the
   captcha, the 7 other filters) on hand-made definitions and pages, each
   run by the original first; and a sweep that loads every definition of
   the pinned copy and fails on a key or a filter the engine does not know.
6. **Issue #31** settled with the original at the pin, under the trace log
   the issue asks for. If the cause is Prowlarr's code, Unarr fixes it
   (decision 8), a deliberate difference recorded in `docs/DESIGN.md` as
   section 21.5 is, with a golden that shows both answers.

Exit: every Cardigann and native indexer of the maintainer's list searches,
reads its RSS, logs in when it has to and downloads against the mock
trackers, with the results, the served XML and the history equal to the
oracle; every definition of the pinned copy loads, and the features beyond
the list replay against the original on hand-made pages; the definitions
update runs as decision 7 says; the earlier goldens are untouched.

Depends on the list: for the recorded exchanges (seven definitions, Knaben,
FlareSolverr, the pages of eight sites); the engine itself is whole.

### 5d. The native indexers

Every native indexer of Prowlarr 3.1.0 but those already done (Newznab,
Torznab, Knaben): some 65 classes, 53 of them for private trackers, 5
semi-private, the rest public (`BinSearch`, `NZBIndex`, `SubsPlease`,
`TorrentsCSV`, Torrent RSS, TorrentPotato...); 26 thousand lines of C# with
their settings, parsers and request generators. Families first, each base
class with its sites: Gazelle (Redacted, Orpheus, DICMusic, GreatPosterWall,
Secret Cinema...), UNIT3D (and the definitions moved to C# that use it),
AvistaZ (AvistaZ, CinemaZ, ExoticaZ, PrivateHD), SpeedApp; then the
JSON APIs (BroadcasTheNet, PassThePopcorn, HDBits, AnimeBytes,
MyAnonamouse, BeyondHD, FileList, M-Team...); then the HTML scrapers
(IPTorrents, TorrentDay, RuTracker, Toloka...).

1. **Each class ported as the original has it**: settings and their
   validation (the schema of `indexer/schema` already shows them since 5a),
   capabilities and categories, the request generator for each search type,
   the parser, the download (with the headers, cookies or keys it adds),
   the login and its errors, the rate limits the class declares.
2. **Verification without credentials.** No account on a private tracker
   is used, recorded or asked for. For each class the mock serves pages or
   JSON written from the class's own parser (the fields it reads, the
   selectors it uses, the errors it recognises), checked against the
   original's unit tests and their fixture files where they exist
   (`NzbDrone.Core.Test/IndexerTests` and `Files/Indexers`: answers of the
   real sites for AnimeBytes, AvistaZ, ExoticaZ, PrivateHD, BroadcasTheNet,
   FileList, GazelleGames, HDBits, IPTorrents, NZBIndex, Orpheus,
   PassThePopcorn, Redacted, Secret Cinema and a few more; the others have
   none), and against the
   public documentation of the site's API where there is one. The real
   Prowlarr runs against the same mock (decision 4) and its answers are the
   goldens: the oracle is the original's code, the input is ours. The
   public sites (`BinSearch`, `NZBIndex`, `SubsPlease`, `TorrentsCSV`) may
   be captured as decision 4 allows.
3. **Settings with keys and passkeys** in the anonymiser's allowlist
   (decision 3): each class's fields reviewed once, the refusal kept.
4. **A cut if it grows**: the families and the JSON APIs first, the HTML
   scrapers second, as 4c was cut from 4d, if the first half alone is the
   size of 5c.

Exit: every native indexer searches (each search type its capabilities
declare), reads its RSS, logs in where it has to and downloads against the
mock, with the results, the served XML and the history equal to the
original's on the same mock; the original's indexer unit tests pass as
data; the schema of every native indexer equals the original's.

Depends on the list: no. This milestone is the catalogue.

### 5e. Applications and the rest

1. **Applications**: Sonarr, Radarr and Lidarr, the three the maintainer
   syncs, all at full sync, as providers, with their schemas, tests and statuses;
   the sync levels; the push of each indexer to each application through its
   API, the mapping table, the removal; `ApplicationIndexerSync` every six
   hours and on change; app profiles ("Standard" and "Search only" on the
   NAS). Recorded from the original Prowlarr
   syncing into the original Sonarr and Radarr (decision 5); the other way
   round from `scripts/prowlarr-replay.py`, which already replays it.
2. **The remaining writes**: indexers of every kind, indexer proxies, app
   profiles, applications, download clients, notifications, tags, custom
   filters, every `config/*`, with the originals' validation.
3. **Notifications**: grab, health, health restored and application update to
   Discord (the one the NAS has) and the webhook (for the tests, as in the
   other personalities); the other kinds keep their settings. The download
   clients for a grab from Prowlarr's search are NZBGet and qBittorrent,
   already among Unarr's four (5b).
4. **Indexer proxies** HTTP, SOCKS4 and SOCKS5 by tag.
5. **Backups, log files, housekeeping** for Prowlarr.
6. **The audit** of `docs/audit/` on Prowlarr: settings applied, routes
   declared, UI calls, events and commands; `make http-audit` against the
   original. High and medium findings closed before closing.
7. **Measurements**: three personalities idle and at work (a sync, a search
   fanned out to every indexer), `docs/originals-comparison.md` with
   Prowlarr's table.
8. **The homelab run**: Unarr replaces Prowlarr next to Sonarr and Radarr in
   one container; the homelab compose (in the maintainer's homelab
   repository) gains the `prowlarr` alias and its checklist.

Exit: the UI adds an indexer and saves every settings page; a sync into the
real Sonarr, Radarr and Lidarr equals the original's, and into Unarr's own;
the audit's high and medium findings are closed; on the homelab Unarr
replaces Prowlarr, and Sonarr, Radarr and the original Lidarr search and
grab through it unchanged.

Depends on the list: which applications at which level, which proxies,
download clients and notifications.

## Settled by the maintainer

Decided on 1 December 2026. Each decision keeps the options it was taken
from, with the work order's recommendation, and the option taken.

- **The pin**: 3.1.0.5799, the latest stable and what the NAS runs, so the
  fixture, the oracle and the installation agree.
- **The branch flavor** `prowlarr`, approved; `CLAUDE.md` is updated apart.
  This phase's branches: `prowlarr/phase-5a-readonly`,
  `prowlarr/phase-5b-served-protocol`,
  `prowlarr/phase-5c-definitions-engine`,
  `prowlarr/phase-5d-native-indexers`,
  `prowlarr/phase-5e-applications`.

### 1. Which indexers

- **A. The list's definitions, and only the engine features they use**, plus
  generic Newznab and Torznab. The others are imported, shown and kept, and
  answer a search with an error that names the missing feature. Cost: the
  smallest engine (14 filters, HTML and JSON, one login method on today's
  known list); a definition that starts to use a new feature upstream stops
  working until the engine follows; adding an indexer from the UI is a
  gamble.
- **B. The whole Cardigann engine; native indexers only as the list needs
  them.** Every filter, every answer type, every login method; a captcha
  shown to the UI as the original shows it. Cost: some 1 to 3 thousand lines
  more than A (the 7 filters left are small; the logins and XML are the
  bulk), and features no definition of the list exercises, tested on
  hand-made definitions and on others' recorded pages.
- **C. B and every native indexer** (some 50 sites). Cost: about 30
  thousand lines of C# to port, sites nobody here can test against, and
  credentials for private trackers the project will never hold. Doubles the
  phase.

Recommended: **B**. The list is now known: seven definitions using 14
filters, HTML and JSON, one form login, no captcha and no XML, and one
native class (Knaben). A would build roughly two thirds of the engine; B
adds the 7 small filters, the XML answers and the three other login methods
(`get`, `post`, `cookie`), with the captcha shown to the UI. The engine's
size is driven by the format, not by the number of definitions; the
definitions change daily upstream, and under A a definition of the list
that starts using a feature the engine lacks stops working until a port.
Natives: Knaben only.

**Taken: C**, every indexer the original supports, against the
recommendation (B). The maintainer's reason: there is no knowing which
indexers will be needed tomorrow. So the whole engine (5c) and every native indexer
(5d, a milestone of its own).

### 2. In-process or over HTTP

- **A. Over HTTP, as the original**: Unarr's Prowlarr syncs and serves its
  own Sonarr and Radarr through their APIs and its `/{id}/api`, through the
  network alias, as it serves the original Lidarr. Cost: a loopback hop per
  query; nothing else, and what is tested is what the originals do.
- **B. A shortcut inside the process** for Unarr's own personalities. Cost:
  a second path to keep equal to the first, which no original can be the
  oracle of.

Recommended: **A**, as #12 already says ("drop-in first").

**Taken: A**, over HTTP, as recommended: what is tested is what the
originals do.

### 3. Credentials in `prowlarr.db`

Where they hide: `Indexers.Settings` (API keys, user names, passwords,
cookies, passkeys, 2FA codes, RSS keys, and any field a definition declares:
names vary by definition); `IndexerStatus.Cookies`; `Applications.Settings`
(each application's API key and URL, Prowlarr's own URL);
`DownloadClients`, `Notifications`, `IndexerProxies` settings; `Config`
(`DownloadProtectionKey`); `History.Data` (grab URLs with keys or passkeys in
the query, hosts); `Users`; `config.xml`; the logs.

- **A. A list of the fields known to be secret**, extended per definition.
  Cost: a definition with a field of a new name leaks it.
- **B. An allowlist**: every settings field is replaced unless it is known to
  be harmless (base URL left as the definition's public link, categories,
  booleans, numbers); URLs in history and status rebuilt without query; the
  anonymiser refuses to write if an original value survives, as it does
  today. Cost: some fields the goldens would like to keep are replaced and
  have to be allowed one by one.

Recommended: **B**, with the refusal kept. The definitions are many and
change daily; an allowlist fails closed.

**Taken: B**, the allowlist with the refusal kept, as recommended: it
fails closed on fields no list foresaw, which matter more with every native
indexer in scope.

### 4. Trackers are never contacted by tests

The oracle is the real Prowlarr pointed at mock trackers; the same mocks
serve Unarr. How to point it:

- **A. Custom definitions**: the list's definitions copied under
  `Definitions/Custom` with their `links` rewritten to the mock. Cost: the
  definitions under test differ from upstream by their links, which the
  original reads and checks.
- **B. An HTTP proxy that is the mock**: the original's indexer proxy (or
  its global proxy) set to the mock, which answers for the real host names;
  for HTTPS the mock terminates TLS with the test CA of
  `tests/fixtures/tls`, trusted by the oracle. Cost: TLS interception in the
  harness, and the original's own handling of proxies under test as well.
- **C. A or B, and pages captured from the public trackers** on the NAS by a
  capture script like `scripts/downloadclient-capture.py`, the pages
  cleansed and checked, the private and semi-private ones (Il Corsaro Blu)
  hand-made from the definition's selectors.

Recommended: **B with C's captures for public trackers**. The definitions
stay upstream's byte for byte, which is what decision 7 relies on.

**Taken: B and C**, as recommended: the mock as the proxy, with the test
CA, so the definitions stay upstream's byte for byte; captures for the
public trackers only.

### 5. The clients of this personality

- **A. The real Sonarr and Radarr** (already pinned, with their fixture
  scripts) synced by the real Prowlarr and searching through it, the
  exchange recorded on both sides; replayed against Unarr's Prowlarr with
  Unarr's Sonarr and Radarr in the same process.
- **B. A also with the real Lidarr**, which has no fixture script yet: one
  written for this (a pin, a tarball, no library). Cost: a fourth original
  in the tooling before phase 6 needs it.
- **C. Lidarr replayed only**: its requests read from Prowlarr's
  `LidarrV1Proxy` and the maintainer's logs, as `scripts/prowlarr-replay.py`
  was first written for Sonarr.

Recommended: **A and C** now, B when phase 6 brings Lidarr's fixture.

**Taken: A and C**, as recommended: the real Sonarr and Radarr recorded
on both sides, Lidarr replayed from Prowlarr's `LidarrV1Proxy` and the logs
until phase 6 brings its fixture.

### 6. Following upstream (issue #9)

- **A. Definitions follow the pin**: a copy of the definitions at the date of
  the pinned release in the image, changed only by `make bump-prowlarr`.
  Cost: fixes upstream (as #31 may need) wait for a port; the installation
  differs from the original's, which updates daily.
- **B. Their own schedule**: the definitions as a second upstream of the
  personality, with their own cursor in `upstream/` and a weekly triage that
  runs the list's definitions against the mocks. Cost: a second workflow;
  the definitions the image ships move without a release of Prowlarr.
- **C. As the original at run time** (decision 7, A or C), and B in the
  repository to know before the users which change breaks the engine.

Recommended: **C**. The users get what the original gives them; the
repository's copy and its triage are what tests and warns.

**Taken: C**, as recommended: the users get what the original gives them;
the repository's pinned copy and its triage are what tests and warns.

Done (issue #9, its last step): the releases are followed as Sonarr's and
Radarr's are, from `upstream/prowlarr.lock` on the stable branch `master`,
whose `develop` builds GitHub publishes as pre-releases (`make
upstream-prowlarr`, `make bump-prowlarr`, the Prowlarr chain of the
workflow `upstream`); the definitions have their cursor in
`upstream/prowlarr-definitions.pin` and a daily triage (the
workflow `prowlarr-definitions`) that runs the
list's definitions against the mocks (`make upstream-prowlarr-definitions
RUN=1`; `upstream/README.md`, "Prowlarr's definitions"). The pin moves by
itself: when the engine reads every definition, the workflow moves it to
the triage's target, records again with the pinned original the goldens
the new copy changes, runs the tests and opens a draft PR from
`prowlarr/definitions-<commit>`, one at a time (`make
bump-prowlarr-definitions`, `scripts/definitions-bump.py`); when the tests
still fail, it opens the issue and moves nothing.

### 7. Where the definitions come from

The same choice as the metadata servers (section 7), under the user agent
rule as it stands (the original's, section 21.13 and section 7's hold).

- **A. The Servarr server**, `indexers.prowlarr.com`, as the original: on
  start and daily, the list, the files, `package.zip`, the disk as fallback,
  `Definitions/Custom` read. Cost: a run-time dependency on a server run for
  the official clients, the same risk as Skyhook; the version served is
  `12` with v11 as fallback, which the engine has to match.
- **B. A pinned copy of `Prowlarr/Indexers` in the image**, nothing fetched.
  Cost: definitions age between releases of Unarr; a tracker that changes
  its pages breaks until the next image.
- **C. Both**: the copy in the image as the first content of
  `Definitions/`, the server as the original uses it, the disk as fallback,
  the maintainer's imported folder kept.

Recommended: **C**. It is the original's behaviour with a floor under it.

**Taken: C**, as recommended: the copy in the image, the Servarr server as
the original uses it, the disk as fallback.

### 8. Issue #31, if the cause is Prowlarr's code

- **A. As the original**: the releases are dropped as they are, and the
  maintainer's tags keep LimeTorrents out of Radarr as today.
- **B. Fixed in Unarr**, a deliberate difference recorded in
  `docs/DESIGN.md` as section 21.5 is.

Recommended: **A**, reported upstream; B only if the maintainer wants it.
If the pin (3.1.0.5799, with the multiple categories of Cardigann
definitions) already fixes it, there is nothing to decide.

**Taken: B**, against the recommendation (A): if the cause is Prowlarr's
code, Unarr fixes it, a deliberate difference recorded in
`docs/DESIGN.md` as section 21.5 is (5c, point 6). If the pin already fixes
it, there is nothing to do.

## Asked of the maintainer

Answered on 1 December 2026: the version, the backup, the indexers and
their logins and solver, the proxy, the applications and their levels, the
download clients and the notification, the tags and the app profiles (the
map above); the backup holds no `Definitions` folder (the map, and decision
7); decisions 1 to 8 (above). Nothing is left open.

## Out of scope

Lidarr as a personality (phase 6); Bazarr; Readarr, Whisparr, Mylar and
LazyLibrarian beyond syncing to them if the maintainer does; download
clients outside Unarr's four; notification kinds beyond Discord and the
webhook; indexer proxies other than FlareSolverr until 5e; accounts on
private trackers, for any purpose;
HTTPS serving; the switch of the user agents to
Unarr's own (section 7, on hold); doing in-process what the originals do
over HTTP.

## Sizing

Earlier phases: phase 2 came to 32 thousand lines and 219 goldens; phase 4,
revised after 4b, to about 40 thousand lines, and Radarr has some 1,000
golden requests. Prowlarr's personality has no media family to twin: no
parser, no decision engine, no import, no metadata. Its weight is the
indexer layer and the served protocol.

| Milestone | Lines of Rust | Goldens |
|-----------|---------------|---------|
| 5a read-only, plumbing, importer, definitions read | 5 to 6 thousand | about 180 |
| 5b search, served protocol, Newznab and Torznab | 5 to 7 thousand | about 120, and the served XML |
| 5c engine, Knaben, FlareSolverr, definitions source | 7 to 10 thousand | about 60, and some 25 exchanges with the mock trackers (eight sites: search, RSS and download each, the one login) |
| 5c, the whole engine (decision 1) | 2 to 3 thousand more | about 20 more, on hand-made definitions |
| 5d native indexers (some 65 classes, 26 thousand lines of C#) | 18 to 24 thousand | about 250 exchanges (each class: search, RSS, download, the login where it has one) and the original's indexer tests as data |
| 5e applications, writes, notifications, audit | 6 to 8 thousand | about 200 |
| **Phase 5** | **43 to 58 thousand** | **about 580, and some 275 exchanges with the mocks** |

Sized on the maintainer's list (twenty indexers: twelve Newznab and
Torznab, one native, seven definitions of which one logs in and four go
through FlareSolverr; three applications; two download clients Unarr
already has; Discord), then widened by decision 1 to every indexer the
original supports. Without the natives the phase would be near phase 2;
with them it is above phase 4 (about 40 thousand), and 5d alone is the size
of 5a to 5c together. The natives are the least certain line: the base
classes share a third of the code and may bring 5d down; private trackers
whose answers the original's tests do not hold have to be written from the
parser alone. An application beyond the three is about a thousand lines.

## Verification strategy

As every phase: record from the original before writing a shape; port the
original's tests as data; mocks, never the maintainer's credentials; no
Docker in the cloud session. Added for Prowlarr:

- **Mock trackers.** `unarr-mock` and `scripts/mock-servarr.py` gain the
  trackers of the list (HTML, JSON and XML pages, a login form, cookies, a
  `.torrent` and a magnet), and the applications' indexer API for the sync.
  How the oracle reaches them is decision 4.
- **The real Prowlarr as the oracle**, at the pin, with the definitions of
  the fixture and the server out of reach (decision 7 decides what the
  replay's Unarr reads).
- **Recordings** on both sides of Prowlarr: the applications' requests to it
  (`/{id}/api`, `/{id}/download`, the sync's calls answered by Sonarr and
  Radarr) and its requests to the trackers. Captures from the NAS (decision
  4, C) for the public trackers only, cleansed by the anonymiser's rules and
  refused if a key, a passkey or a cookie survives.
- **Credentials never in the tree**, in fixtures, recordings, logs read for
  facts or the branch's history; checked before every merge, as for Radarr.
- **The audit method per milestone** for what it adds, as phase 4 learnt,
  rather than once at the end.

## Conventions

`make ui && make check` green before every push (three UIs from 5a); `unarr`
in identifiers and Unarr in prose; commits with an imperative subject and a
body that says why; one branch per milestone, named as `CLAUDE.md` asks
(`prowlarr/...`, above); `docs/DESIGN.md` kept current, a decisions section per
milestone, the open questions last; the status table appended here;
`docs/originals-comparison.md` with Prowlarr's table from 5a.

## Status of 5a, December 2026

Recorded and replayed on the maintainer's Prowlarr 3.1.0.5799 installation
(migration 44), anonymised: 20 indexers, 3 applications, 1 indexer proxy,
21,185 history rows; the definitions of `Prowlarr/Indexers` at
`e33e63b` (1 December 2026), 583 files.

| Exit criterion | Status |
|----------------|--------|
| `make ui && make check` green | Yes, with the Sonarr and Radarr replays unchanged: no golden of theirs re-recorded. |
| The Prowlarr UI browses indexers, search (the page), history, statistics, every settings page and the system pages on 9696, Sonarr and Radarr beside it in one process | Yes, with `make ui-smoke` (Playwright, headless Chromium) against the release binary running the three personalities in one process on their fixtures: 19 Prowlarr pages, 30 Sonarr's, 31 Radarr's, no console error, no failed request, no page left loading. The smoke test listens on free ports; the three on 8989, 7878 and 9696 at once were measured by hand (below). |
| The read goldens replay | 105 of 105 (`tests/contract_prowlarr.rs`), recorded from the original before each shape was written (nine of them, history's refused filters, after the review); `indexer/schema` compared as a multiset (the original lists the definitions in its folder's order). |
| Three personalities' idle memory is measured | Yes: 63 MiB with the three, 59 with Sonarr and Radarr, 24 with Prowlarr alone; the original Prowlarr 303 MiB on the same fixture (`docs/originals-comparison.md`, Prowlarr; DESIGN.md section 9). |

What 5a delivered against its six points:

1. **The fourth personality.** `Personality::Prowlarr` (9696, `/api/v1`,
   `prowlarr.db`, `unarr-prowlarr.db`), in its own commit; DESIGN.md
   section 4.
2. **Oracle and fixture.** `upstream/prowlarr.pin`,
   `upstream/prowlarr-definitions.pin` (a second pin: the definitions),
   `scripts/prowlarr-fixture.sh`, `make ui-prowlarr`,
   `make prowlarr-definitions`, `make golden-prowlarr`, `make prowlarr`
   (the sync replay became `make prowlarr-sync`);
   `scripts/arr-anonymize.py --app prowlarr`, by allowlist with the refusal
   kept, and its tests; `tests/fixtures/prowlarr/`.
3. **Plumbing.** Migration set, router, schemas and strings, embedded UI,
   HTTP clients, importer and defaults (the Standard app profile of an
   empty database), the replay, CI caching the third tarball and the
   definitions, the image embedding the three UIs and the definitions.
4. **The definitions, read.** `unarr_core::prowlarr`: the YAML parsed when
   needed, the Cardigann mapping, the category tree, the resources of
   `indexer` and `indexer/schema`; the 78 non-Cardigann entries recorded.
   Unarr reads the data folder's `Definitions` when it holds any, the copy
   built in for what the folder lacks, and the copy alone otherwise.
5. **Importer.** `unarr_import::prowlarr`, migrations 37 to 44 accepted,
   44 verified; every table of the map; the `Definitions` folder of a data
   directory imported in place; nothing skipped on the fixture
   (`Commands`, the queue's past, is not imported and would be logged).
6. **Read endpoints.** All of the list. Deviations, all deliberate: no
   command runtime, so `command` and `health` answer empty and
   `system/task` shows the imported rows; every write answers 405.

Size: some 4,300 lines of Rust and 105 goldens, under the estimate (5 to 6
thousand lines, about 180 goldens). The goldens cover every endpoint of
point 6; the estimate counted more variants per endpoint than the
read-only endpoints have.

Not done, left to the milestones that own them: the hub's messages are
recorded (`signalr.json`) but not compared; `system/routes` is not
recorded; a provider whose implementation is gone is not removed at
start for Prowlarr's kinds (the original's `ProviderFactory` does it);
the definitions server and its daily update (5c); a scaled Prowlarr
fixture, and Prowlarr in `scripts/compare-originals.py`.

## Status of 5b, December 2026

Recorded and replayed on the same fixture as 5a, the fixture's Newznab and
Torznab hosts answered by the mock as the original's proxy (decision 4),
its two download clients pointed at the mock (`golden/setup.sql`).

| Exit criterion | Status |
|----------------|--------|
| On the fixture with the mock indexers, Unarr's Sonarr and Radarr, in the same process, search and grab through Unarr's Prowlarr over HTTP, with the indexer URLs the import kept | Yes: `tests/prowlarr_through.rs` serves Unarr's Prowlarr on a port and points Unarr's Sonarr and Radarr indexer clients at `http://<it>/{id}/`, as the sync writes them: Sonarr's RSS and episode search on a Newznab and a Torznab indexer, Radarr's movie search, the NZB grabbed through Prowlarr's redirect and the torrent through Prowlarr itself, the history naming each by its user agent. The alias is the loopback and the port a free one. |
| The requests the real Sonarr and Radarr make to Prowlarr (RSS, the searches of each kind, the test, the grab) replay against Unarr with the original Prowlarr's answers | Yes: 79 goldens of 5b (`tests/contract_prowlarr.rs`), with the 107 of 5a unchanged: RSS and paging, searches by TVDB, IMDb and TMDB id and by text, Torznab and Newznab, movie, music and book, `{key:value}` queries, age and size filters, unsupported categories; the downloads (redirect, through, magnet, refused links, grab limit, disabled indexer); Prowlarr's own search, grabs and bulk grabs; the indexer test, add, update, bulk and delete; an unreachable indexer, the health and the three commands. Lidarr's (`t=music`, RSS and by artist and album) are written by hand in the form of a Newznab music search: there is no Lidarr fixture before phase 6 (decision 5). |
| The served XML, the history and the statistics equal the oracle | Yes: the served XML compared as text, the protected links read back with the fixture's key; the history and the statistics after the searches and grabs compared whole, except the clocks, ids and response times, and the order of rows the original writes from concurrent searches. |
| `make ui && make check` green | Yes. |

What 5b delivered against its seven points:

1. **Search across indexers.** `ReleaseSearchService`: the indexers by
   id, by protocol (`-1`, `-2`) and by category, the five query types,
   the parameters each indexer's capabilities allow (`HttpIndexerBase`'s
   checks, `NewznabRequestGenerator`'s request), the category mapping
   both ways (`IndexerCapabilitiesCategories`), the query and grab limits,
   the time-out per indexer, the status and back-off, the age, size and
   category filters, the duplicates by priority.
2. **Newznab and Torznab indexers.** Their capabilities fetched and kept
   (`t=caps`, a week, and in the settings on save), their feeds read into
   Prowlarr's release (`NewznabRssParser`, `TorznabRssParser`), the test
   with the original's messages. On a parser of their own: Prowlarr's
   releases carry more than Sonarr's and Radarr's.
3. **The served side.** `/{id}/api` and its twin: `t=caps` (the aggregate
   id 0 too), each search type, the Newznab errors; `/{id}/download` and
   its twin, the links protected with the fixture's key, the redirect,
   the file through Prowlarr, a magnet, the grab limit, the `Retry-After`.
4. **Prowlarr's own search.** `GET` and `POST /search`, `/search/bulk`,
   the release kept half an hour for the grab, NZBGet and SABnzbd by
   link and the torrent clients by file or magnet.
5. **History and statistics** of queries, RSS and grabs as the original
   writes them, the source from the user agent (section 21.13) and the
   host by reverse DNS; the statistics read them as in 5a.
6. **Health and commands.** The command runtime runs for Prowlarr with
   its tasks; `CheckHealth` with the indexers' status and long-term
   status, the download clients' status, the indexers' clients, the
   notifications; `CleanUpHistory`; `Housekeeping` for what is stored.
7. **Indexer writes** for Newznab and Torznab: add, update (a disabled
   indexer losing its capabilities, as there), delete, test, test all,
   bulk.

Size: some 6,300 lines of Rust (500 of them tests) and 79 goldens, within
the estimate (5 to 7 thousand lines, about 120 goldens and the served
XML).

Deliberate differences (DESIGN.md section 24): the history is written
before the answer, so two grabs in one instant cannot both pass a grab
limit of one; no indexer key in an error served to a client; a download
reads at most 64 MiB; the Cardigann and native indexers are left out of
a search until 5c and 5d.

Not done, left to the milestones that own them: the Cardigann engine and
FlareSolverr (5c), the native indexers (5d), the indexer proxies by tag,
the applications' sync and the other writes (5e); `indexer/action`
(the definitions' `getUrls`); a scaled Prowlarr fixture, and Prowlarr in
`scripts/compare-originals.py`.

## Status of 5c, December 2026

Recorded and replayed on the same fixture as 5a and 5b, the trackers of
the list and the FlareSolverr proxy answered by the mock as the original's
proxy (decision 4): pages hand-made from each definition's selectors at
the pinned copy, no tracker contacted, no real account (Il Corsaro Blu's
login takes the anonymiser's placeholders).

| Exit criterion | Status |
|----------------|--------|
| Every Cardigann and native indexer of the list searches, reads its RSS, logs in when it has to and downloads against the mock trackers, with the results, the served XML and the history equal to the oracle | Yes: 42 goldens of 5c in `golden/` (`tests/contract_prowlarr.rs`), the seven definitions and Knaben: caps, RSS and a search each, Sonarr's, Radarr's and Lidarr's requests, Prowlarr's own search, five downloads (a details page to a magnet, a torrent through Prowlarr, a magnet), the test of three, `getUrls` and `checkCaptcha`, then the history, the statistics and the statuses. Il Corsaro Blu logs in by its form behind FlareSolverr; the four tagged `flaresolverr` go through the mock solver. Relative dates ("2 hours ago") are compared without their clock, the history as a multiset. |
| Every definition of the pinned copy loads | Yes: `tests/cardigann_sweep.rs` loads the 583 and checks their keys, filters, setting types, logins, 8,566 selectors, JSON paths and patterns, and renders their RSS search; three fail as the original fails until their settings are saved (DESIGN.md section 25). |
| The features beyond the list replay against the original on hand-made pages | Yes: 20 goldens of the engine suite (`engine/`), five hand-made definitions in `Definitions/Custom`: XML, the `get`, `post`, `cookie` and `form` logins, a 2FA field, the captcha shown to the UI, and every filter no definition of the list uses, each recorded from the original first. |
| The definitions update runs as decision 7 says | Yes: on start and every day (`IndexerDefinitionUpdate`), `package.zip` from the Servarr server laid over `<data>/Definitions`, the built-in copy under it; `tests/prowlarr_definitions.rs` against a local server. Not run against the real server from the cloud session. |
| The earlier goldens are untouched | Yes: no golden of 5a, 5b, Sonarr or Radarr re-recorded; `make ui && make check` green. |

What 5c delivered against its six points:

1. **The source of the definitions**: the built-in copy, the folder over
   it, its `Custom` folder, the daily update from the Servarr server;
   `IndexerNoDefinitionCheck` and `OutdatedDefinitionCheck`.
2. **The engine** (`unarr_core::prowlarr::cardigann`): the definitions
   read as the original reads them, the Go templates, every filter, HTML,
   XML and JSON answers, rows and fields, every login method and the
   relogin, the cookies kept in the status, the captcha, the download
   (selectors, info hash, magnet, a request before), the original's
   error messages. AngleSharp's selectors, Newtonsoft's paths and dates,
   and `DateTimeUtil` are ported with it; the original's
   `ApplyGoTemplateTextFixture`, `DateTimeUtilFixture`,
   `ParseUtilFixture` and `CookieUtilFixture` are its unit tests.
3. **Knaben**, ported from `Knaben.cs`.
4. **FlareSolverr**, by tag, as the original applies it (DESIGN.md
   section 25).
5. **Vectors and the sweep**: the 42 and 20 goldens above, the sweep.
6. **Issue #31**: settled with the original at the pin under the trace
   log. The cause is LimeTorrents' keyword-less page, whose releases
   carry the site's `Other` and `TV shows` categories, which Prowlarr's
   search rightly filters out of Radarr's `cat=2000` RSS ("4 releases
   from LimeTorrents (Cardigann) which didn't contain search categories
   [2000] were filtered"); not Prowlarr's code, so decision 8 asks for no
   difference, and none is made (DESIGN.md section 25).

Size: some 16,300 lines of Rust, of which the ported libraries (selectors
and DOM, JSON paths, dates) about 9,000 with their tests; 62 goldens and
the sweep. Within the estimate (7 to 10 thousand lines, and 2 to 3
thousand more for the whole engine) once the libraries the original
takes from .NET are counted, which the estimate did not.

Measured (`docs/originals-comparison.md`): the real library with the
script, and Prowlarr at work by hand: idle 28 MiB against the original's
417, the Cardigann and Knaben searches as fast or faster, the calls that
wait for the rate limit within 0.1 s. In the script's run Radarr's `/movie`
came out slower than the original's (16.3 ms against 13.0, the
original's warm-up not settled); 5c changes no Radarr route.

Not done, left to the milestones that own them: the other native
indexers (5d); HTTP and SOCKS proxies, the indexer proxies' writes and
their status check, the remaining writes (adding a Cardigann indexer from
the UI), the applications' sync (5e). Not done here: captures of the
public trackers from the NAS (decision 4, C): the pages are hand-made;
the catalogue read from the server's list on each call (the folder the
package fills is read instead).

## Status of 5d, December 2026

Recorded and replayed on the same fixture as 5a to 5c, one natives suite
per family (`tests/fixtures/prowlarr/natives`): each class's indexers
added to a copy, its trackers answered by the mock as the original's
proxy (decision 4), every page hand-made from the class's own parser.
No tracker was contacted, no account used; the credentials are
`fixture` placeholders the mock accepts. Not cut: the families and the
JSON APIs came to some 10,700 lines, under 5c's 16,000, so the HTML
scrapers are in this milestone too.

| Exit criterion | Status |
|----------------|--------|
| Every native indexer searches (each search type its capabilities declare), reads its RSS, logs in where it has to and downloads against the mock, with the results, the served XML and the history equal to the original's on the same mock | Yes: 453 goldens in 40 suites, each class's caps, RSS, search types, login (and a refused one where the class has a login), download, its suite's indexer status and history; the served XML compared as text, the history as a multiset. |
| The original's indexer unit tests pass as data | Yes, for every native class the original tests: AnimeBytes, AvistaZ, ExoticaZ, PrivateHD, BroadcasTheNet, FileList, GazelleGames, HDBits, IPTorrents, NZBIndex, Orpheus, PassThePopcorn, Redacted, Secret Cinema and the RSS parser, with their answers under `natives/unit`. |
| The schema of every native indexer equals the original's | Yes, since 5a (`indexer-schema`, recorded); 5d changes no field. |
| `make ui && make check` green | Yes. |

What 5d delivered against its four points:

1. **Each class ported as the original has it**: 53 classes, in
   `unarr_core::prowlarr::natives`, run by `service::native`
   (DESIGN.md section 26). Families: Gazelle (AlphaRatio,
   BrokenStones, DesiGaane, DICMusic, GreatPosterWall, Secret Cinema),
   AvistaZ (AvistaZ, AnimeZ, CinemaZ, ExoticaZ, PrivateHD), SpeedApp
   (SpeedApp, RetroFlix). JSON APIs and feeds: Redacted, Orpheus,
   GazelleGames, PassThePopcorn, BroadcasTheNet, HDBits, FileList,
   AnimeBytes, MyAnonamouse, BeyondHD, M-Team, Nebulance,
   TorrentSyndikat, TorrentDay, SceneHD, NZBIndex, TorrentsCSV,
   SubsPlease, TorrentPotato, Headphones, Torrent RSS. HTML scrapers:
   RuTracker, Toloka, IPTorrents, Anidub, Anidex, BakaBT, Shazbat,
   SpeedCD, XSpeeds, Libble, NorBits, ImmortalSeed, UniOtaku,
   HD-Torrents, PreToMe, RevolutionTT, Torrent Bytes, BitHDTV, PiXELHD.
2. **Verification without credentials**: the natives suites above;
   the original's tests as data.
3. **The anonymiser**: every native class's string settings reviewed
   (all secrets or a user agent sent with a cookie): none allowed, the
   refusal kept; `NATIVE_STRING_SETTINGS_REVIEWED` is checked against
   the recorded schema.
4. **The cut**: not needed (above).

Size: some 19,300 lines of Rust (the 5d estimate: 18 to 24 thousand),
453 goldens (estimate: about 250 exchanges).

Not done: the settings validators of the classes but Shazbat's (5e
writes the indexers); no `POST indexer/test` golden for a native class
(the test runs, as the original's `TestConnection`); AnimeBytes'
three-minute query cache; the eleven obsolete classes and `Unit3dBase`,
which the original cannot add or no class extends; captures of the
public sites (hand-made instead). The deliberate differences are in
DESIGN.md section 26.

## Status of 5e, December 2026

Recorded and replayed on the same fixture as 5a to 5d. The sync was
recorded from the original Prowlarr syncing into the original Sonarr
4.0.20.3014 and Radarr 7.0.3.10918 running beside it, each on its own
fixture, and into the mock's Lidarr, written from `LidarrV1Proxy`
(decision 5, A and C); the remaining writes from the original alone. No
tracker, indexer or Discord was contacted by a test; the credentials are
the fixture's placeholders.

| Exit criterion | Status |
|----------------|--------|
| The UI adds an indexer and saves every settings page | Yes: 62 goldens of `writes/` (`tests/contract_prowlarr.rs`, suite Writes): a Cardigann indexer added from its definition, a Newznab and a native one refused by their class validators, a warning saved with `forceSave`; tags, custom filters, `config/host`, `ui`, `development`, `downloadclient`; download clients, notifications and indexer proxies (HTTP, SOCKS5, FlareSolverr) created, updated, tested, deleted; applications and app profiles the same way in the sync's goldens; the hub's messages compared with the original's. |
| A sync into the real Sonarr, Radarr and Lidarr equals the original's, and into Unarr's own | Yes: 64 goldens of `sync/` (`tests/prowlarr_sync.rs`): every request Prowlarr sends to the three applications, in order, equal to the original's (`prowlarr_sync_matches_the_original`), and the same sync into Unarr's own Sonarr and Radarr in the same process, read back from them (`prowlarr_sync_into_unarr_matches_the_originals`). |
| The audit's high and medium findings are closed | Yes: `docs/audit/10-prowlarr.md`, one medium (`ClearHistory`), closed; the low ones closed or said why. |
| On the homelab Unarr replaces Prowlarr, and the applications search and grab through it unchanged | Not run: the maintainer's run. Everything up to it is ready: the `prowlarr` alias and the checklist in the homelab compose (in the maintainer's homelab repository since `5516b40`). |
| `make ui && make check` green | Yes. |

What 5e delivered against its eight points:

1. **Applications** (`prowlarr::applications`): Sonarr, Radarr and Lidarr
   as providers with their schemas, tests and statuses; the sync levels;
   the push, update and removal of each indexer with the mapping table;
   `ApplicationIndexerSync` every six hours, on demand and on each change;
   app profiles (DESIGN.md section 27).
2. **The remaining writes**: every provider kind, tags, custom filters,
   every `config/*`, with the original's validation, Prowlarr's
   placeholders and the class validators of every indexer
   (`prowlarr::validators`); providers of a class the original no longer
   has removed at start.
3. **Notifications**: grab, health, health restored and application update
   to Discord and the webhook, as Prowlarr words them.
4. **Indexer proxies** HTTP, SOCKS4 and SOCKS5 by tag, with their test.
5. **Backups, log files, housekeeping**: the shared backup (a zip of
   `prowlarr.db`, `config.xml`), the restore of an original's backup
   through the importer, the log files, Prowlarr's housekeepers and
   `CleanUpHistory`, and the History page's `ClearHistory`.
6. **The audit**: `docs/audit/10-prowlarr.md`.
7. **Measurements**: `scripts/compare-prowlarr.py` (`make
   compare-prowlarr`), the three originals beside Unarr's three
   personalities, idle, a sync and a search fanned out to every indexer;
   `docs/originals-comparison.md`.
8. **The homelab run**: prepared, not run (above).

Not done: the homelab run; the captures of the public trackers and a
definitions update against `indexers.prowlarr.com`, which the cloud
session cannot do, are on the checklist for the NAS; `LogIndexerResponse`
is not applied (audit 10, low).

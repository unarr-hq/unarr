# Development

How to build and test Unarr. [DESIGN.md](DESIGN.md) holds the reasoning
and every decision, [releasing.md](releasing.md) how a version is cut,
[../ROADMAP.md](../ROADMAP.md) where the work stands.

## Make targets

`make help` lists them all. The usual ones:

    make ui            # fetch the official Sonarr, Radarr and Prowlarr UIs and Prowlarr's definitions (needed by make check)
    make check         # fmt check, clippy, tests, the scripts' tests (what CI runs)
    make panic-test    # what a panic costs, on a release build with the test-only switch (CI runs it too)
    make ui-smoke      # every page of the embedded UIs in a headless browser, on the fixtures (CI runs it too)
    make run           # run unarrd from source on the Sonarr fixture
    make run-both      # Sonarr on 8989, Radarr on 7878 and Prowlarr on 9696, on the fixtures
    make compare-unusual  # the same unusual requests to the originals and to Unarr, what differs (APP=sonarr|radarr|lidarr|prowlarr)
    make compare-unusual-data  # the same with usual requests on unusual data: feeds, files on disk, rows of the database
    make compare-unpackerr  # the same packed downloads through Unpackerr and through Unarr, what reaches the library (its workflow runs it, on request)
    make golden        # re-record the Sonarr contract-test goldens (golden-radarr, golden-prowlarr for the others)
    make bazarr        # replay Bazarr's requests against a running unarrd (bazarr-radarr for movies)
    make anonymize     # anonymised copy of a backup zip or config dir (FROM=..., APP=sonarr|radarr|prowlarr, OUT=...)
    make docker        # build ghcr.io/unarr-hq/unarr:dev locally

## The web UIs

The official web UIs are embedded at build time. `make ui` fetches them
from the pinned releases (`upstream/<app>.pin`) into
`crates/unarr-api/ui/<app>/`, and Prowlarr's indexer definitions into
`crates/unarr-core/definitions/prowlarr/`, before `cargo build`. Without
them the binary serves the API and a placeholder page.

## Contract tests

The contract tests replay requests recorded from the real originals
(`tests/fixtures/<app>/golden/`) against Unarr on the imported fixture, an
anonymised real database (`make anonymize` produces one from a backup).
`make golden` re-records the responses by running the pinned official
release.

## Unusual requests

The goldens replay usual requests. `make compare-unusual` sends unusual ones
to the pinned original and to `unarrd`, each on its own fresh copy of the
fixture: parameters altered, one field altered in every settings page and
kind of resource that can be saved, bodies that are not the object expected,
ids that do not exist. The values are one of each class of the field's type
(`CLASSES` and `ENUMS` in the script), and the limits, each with its neighbour
on the wrong side, that the original names when it refuses one. After a save
it also compares what is stored. Both
sides reach the mock and nothing else.

    make compare-unusual                              # the four applications
    make compare-unusual APP=radarr                   # one
    make compare-unusual APP=radarr ARGS="--only 'config/*'"
    make compare-unusual ARGS="--against original"    # the check of the check: no difference

It needs `make ui` and root, for the fixtures' folders. The report is
`.cache/compare-unusual/<app>/report.md`: the differences grouped by cause,
lost data first, each with a request to repeat it (`report.json` has every
case). The exit status is 1 when a difference is not in
`scripts/compare-unusual-known.json`, the list of the wanted ones, each with
its reason and its applications (`app`: `*`, or names between spaces). A
defect does not go there.

`make compare-unusual-data` keeps the requests usual and makes the data
unusual. It takes the same arguments, writes the same report (under
`.cache/compare-unusual-data`) and shares the known list, where its entries
say `"of": "data"`. Each scene (`--only`) plants the same data for both
sides, has them work on it and compares what comes out:

| Scene | What is planted | What is compared |
|---|---|---|
| `releases` | dates, sizes, titles, attributes and languages in the feeds | the search, its rejections and scores, RSS, health |
| `formats` | patterns and languages of custom formats | which formats match which title |
| `library` | links, folders missing or unreadable, odd names, two files for one item | the files and the media linked to them after a rescan, *Manual Import* |
| `files` | the same, before an import, a rename, a move, a deletion | what is left on the disk, history |
| `state` | dates missing or far, ids of nothing, disabled lists and indexers | every list, wanted, calendar, health, a refresh |
| `broken` | rows that a list cannot be read with | the lists, and whether the application starts |
| `queue` | delays, the blocklist, finished downloads, *Clean Library* | the queue and its messages, the library, the disk |

Each side has its own disk: `/tv`, `/movies`, `/music` and `/downloads` are
folders of `/dev/shm` in a mount namespace, so that every machine lists their
files in the same order. To look at a scene by hand, add `--keep`: both servers
stay up after the first one.

### Every week

`.github/workflows/compare-unusual.yml` runs both on the four applications,
on `main`, every Thursday and on request. It opens an issue for each
application where something **new** differs, unless its own is open. A
comparison that could not finish fails the run and opens nothing. The pull
request of a new version of an original gets the same comparison, as a line
of the comment of `upstream-checks.yml`; it blocks nothing.

New means not in `scripts/compare-unusual-baseline.json`: what differs and is
not fixed yet, one line for each cause, with the number of cases in each
resource. One case more than that number is new. One fixed and another broken
by the same cause in the same resource is not seen.

    make compare-unusual-new APP=radarr   # both comparisons, and what is new
    make compare-unusual-baseline         # write the baseline from the reports in .cache

A branch that fixes differences need not touch the baseline: the report lists
the entries that can go. A known case of a request may also turn into another
difference that is no worse (a save that lost data is now refused, in other
words); one that turns into a worse one is new.

## What a request body may hold

The originals read a body into a C# class before the action runs: a value of
another type is refused, a name is read in any case, a member that is left
out has its default. Unarr does the same in one place
(`crates/unarr-api/src/bodies.rs`), from a table for each application of the
classes, their enums and the actions that read them
(`crates/unarr-api/src/bodies/<app>.txt`). The table also has the type of each
setting of a provider or a condition, which a save sends in `fields`. The
tables are written from the original's sources and the recorded schemas, never
by hand. After a new pin, and after the schemas are recorded again:

    python3 -I scripts/body-types.py --app sonarr --source ../Sonarr

with a checkout of the original at the tag of `upstream/<app>.pin`. A type
the script cannot follow is an error or a line on the standard error.

## Workspace

- `unarr-core`: the domain.
- `unarr-api`: the compatible HTTP surface.
- `unarr-import`: reads the originals' databases.
- `unarr-mock`: test doubles for indexers, download clients and metadata
  servers.
- `unarrd`: the daemon.

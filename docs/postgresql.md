# PostgreSQL

Unarr can run Sonarr, Radarr, Lidarr and Prowlarr directly on
PostgreSQL. Each uses its own schema in the configured main database,
named `unarr_sonarr`, `unarr_radarr`, `unarr_lidarr` or `unarr_prowlarr`.
The original application's tables stay in `public`. Setting only the
connection details starts a **fresh library** in an empty schema.
To bring over existing data, enable the import on the **first start**.

## Build

Build this checkout with the optional `postgres` feature. Run `make ui`
first for the web interfaces and Prowlarr definitions.

```sh
make ui
docker build --target full --build-arg UNARR_FEATURES=postgres -t unarr:postgres .
```

The `full` image includes tools for custom scripts. Use `--target slim`
for the smaller image. For a local binary, run
`cargo build --locked --release -p unarrd --features postgres`.

## Moving an existing library

1. Stop the originals and back up each main database with `pg_dump -Fc`
   and each config directory. Test with a restored copy first. The
   originals and Unarr can both act on the same media and download clients.
   Review the connections in the copy before importing. Enabled Email and
   Telegram connections can send messages, and Emby and Jellyfin connections
   can update the media server.
2. Make a separate writable `/config` for Unarr. Copy the original
   `config.xml` into each matching subdirectory, e.g.
   `/config/sonarr/config.xml`, to keep the API key, authentication
   settings, port and URL base. Copy any needed `MediaCover` directories,
   Prowlarr definitions and custom scripts separately. Check script paths
   and permissions before starting, since imported connections can run
   scripts. Keep media and download mounts at the same container paths.
3. Configure the original main databases and list the personalities to
   import in `UNARR_IMPORT_POSTGRES`. The example below uses a dedicated
   database role. See [Permissions](#permissions) for the grants.
4. Check the import counts and skipped items in the logs. Verify library
   and history counts, profiles, users, clients, paths and monitoring in
   the UI. Remove `UNARR_IMPORT_POSTGRES` and revoke access to the
   original tables and sequences when satisfied.

```yaml
services:
  unarr:
    image: unarr:postgres
    user: "1000:1000"  # owner of ./unarr
    environment:
      UNARR_PERSONALITIES: sonarr,radarr
      UNARR_IMPORT_POSTGRES: sonarr,radarr
      SONARR__POSTGRES__HOST: db.example.org
      SONARR__POSTGRES__MAINDB: tv_library
      SONARR__POSTGRES__USER: unarr
      SONARR__POSTGRES__PASSWORD_FILE: /run/secrets/db_password
      RADARR__POSTGRES__HOST: db.example.org
      RADARR__POSTGRES__MAINDB: movie_library
      RADARR__POSTGRES__USER: unarr
      RADARR__POSTGRES__PASSWORD_FILE: /run/secrets/db_password
    secrets:
      - db_password
    ports:
      - "8989:8989"
      - "7878:7878"
    volumes:
      - ./unarr:/config
      - /data:/data
secrets:
  db_password:
    file: ./db_password
```

Keep the Compose file, password file and data directory outside the
source checkout so they stay out of Git and the Docker build context.
Replace the example hostname and database names with your own.
Attach the service to the database network. The example assumes
verified TLS. See `SSLMODE` below for servers without TLS.

### What carries over

The import reads a consistent, read-only snapshot of the original's
`public` tables in each main database. It checks the application and
schema version, then uses the same mappings as the file importer. These
include library and file records, IDs, monitoring, history, tags, profiles,
users, clients, indexers and supported settings. Coverage varies by app.
Unarr does not copy media files, the log database or unknown tables.
Some provider settings have no effect in Unarr. Check the import report.

Each personality imports in its own transaction. As with file imports,
Unarr can use defaults for malformed optional fields and skip individual
rows that violate a constraint. Check the warnings before switching over.
A missing required column or another fatal error rolls back the import
so you can correct the problem and retry. An existing
nonempty Unarr schema without a completed import is refused. A successful
import leaves a marker in the schema, so restarting with the flag still
set skips the import. Later changes stay in Unarr. To go back, stop
Unarr and start the originals with their own settings. Changes to media
files or download jobs are external to the database and may need review.

### Permissions

Use a login role with `CONNECT` on each database. It must own its Unarr
schema or have `CREATE` on the database to create the schema on startup.
For the initial import only, give the role `USAGE` on `public` and
`SELECT` on the original tables and sequences. No write access to the
originals is needed. For example, as the database owner in a database
dedicated to Sonarr, with the login role `unarr` already created, run

```sql
CREATE SCHEMA unarr_sonarr AUTHORIZATION unarr;
GRANT USAGE ON SCHEMA public TO unarr;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO unarr;
GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO unarr;
```

In the Radarr database use `unarr_radarr`, and likewise for the other
apps. Restrict grants to the relevant objects if `public` contains
unrelated data. You can reuse the originals' connection settings, but
their roles may also have permission to modify the original data.

## Database settings

Configure each personality separately. For example, these settings use
PostgreSQL for Sonarr. Other personalities keep SQLite unless you set
their own PostgreSQL host.

```yaml
environment:
  SONARR__POSTGRES__HOST: db.example.org
  SONARR__POSTGRES__MAINDB: tv_library
  SONARR__POSTGRES__USER: unarr
  SONARR__POSTGRES__PASSWORD_FILE: /run/secrets/sonarr_db_password
```

Mount the password file inside the container. Unarr reads it on startup and
removes trailing line breaks. To supply the password directly, replace
`PASSWORD_FILE` with `PASSWORD`. Setting both environment variables is an
error.

Use the prefix `SONARR__POSTGRES__`, `RADARR__POSTGRES__`,
`LIDARR__POSTGRES__` or `PROWLARR__POSTGRES__` with the suffixes below.
Environment names are case-insensitive. Each environment variable overrides
the corresponding element of that personality's `config.xml` under
`/config/<app>/`, including when a password file overrides an XML password.

| Suffix | XML element | Default or meaning |
|---|---|---|
| `HOST` | `PostgresHost` | One hostname, IP address or absolute path to a Unix socket directory. With no PostgreSQL settings the personality uses SQLite. |
| `PORT` | `PostgresPort` | `5432` |
| `MAINDB` | `PostgresMainDb` | `<app>-main`, using the lowercase application name. Create the database before startup. |
| `USER` | `PostgresUser` | The operating system username. Set the role explicitly in containers. |
| `PASSWORD` | `PostgresPassword` | No password |
| `PASSWORD_FILE` | None | Path to a UTF-8 password file |
| `SSLMODE` | `PostgresSslMode` | Verified TLS for TCP, plaintext for Unix sockets |
| `LOGDB` | `PostgresLogDb` | Ignored. Unarr continues to write log files. |

TCP connections verify the server certificate and hostname using the
platform trust store. Both `require` and `verify-full` enforce this check.
If a server on a trusted private network has no TLS, explicitly set
`SSLMODE` to `disable` to allow an unencrypted connection. The HTTP
certificate settings have no effect on PostgreSQL.

Use individual settings for the database connection. The Npgsql
`MainDbConnectionString` and `LogDbConnectionString` options are unsupported.
An incomplete configuration, a binary without the `postgres` feature or a
failed PostgreSQL connection stops that personality from starting. It
will not open a local SQLite file as a fallback.

## Operation and backups

Keep the data folder, including the `.postgres` marker. If the connection
settings disappear, this marker prevents starting with an empty SQLite
library. PostgreSQL personalities ignore stale SQLite databases.
`--import-from` is for SQLite personalities only.

Use a direct connection or a session pool. A personality holds a session
lock to prevent a second writer and opens another connection during import.
Restart Unarr if it loses its database session.

Back up the database with PostgreSQL tools and `/config` separately.
For example, `pg_dump -Fc -n unarr_sonarr -f sonarr.dump tv_library`
backs up just Unarr's Sonarr schema. Stop the personality before restoring
with `pg_restore` into an empty target and check ownership. SQLite ZIP
backups and restores are unavailable for PostgreSQL.

## Testing

With PostgreSQL's `initdb`, `pg_ctl` and `psql` on the path, run as a
non-root user. The scripts start disposable Unix-socket-only clusters
and populate them from the repository's anonymized fixtures.

```sh
cargo build --locked -p unarrd --features postgres
python3 scripts/test-postgres.py --fixtures
python3 scripts/test-postgres.py --fixtures python3 scripts/test-postgres-daemon.py
```

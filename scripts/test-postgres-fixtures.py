"""Generate disposable PostgreSQL sources from the anonymised test fixtures.

Loaded only by scripts/test-postgres.py --fixtures. The SQLite files are
the test oracle. The migration under test reads a real PostgreSQL server.
"""

import io
import re
import sqlite3
from contextlib import closing
from pathlib import Path

APPS = ("sonarr", "radarr", "prowlarr", "lidarr")

# SQLite stores flags and numbers alike as INTEGER. Cover both in the source
# databases, and keep sizes above 2 GiB intact.
FLAGS = {
    "Enable", "Enabled", "EnableAutomaticSearch", "EnableInteractiveSearch", "EnableRss",
    "EnableTorrent", "EnableUsenet", "Monitored", "RemoveCompletedDownloads",
    "RemoveFailedDownloads", "SeasonFolder", "Successful", "UpgradeAllowed",
    "UseSceneNumbering", "OnGrab", "OnDownload", "IncludeHealthWarnings",
}
TYPES = {"TEXT": "text", "NUMERIC": "numeric", "INTEGER": "integer", "DATETIME": "timestamp"}


def pg_type(column, kind, primary):
    if primary:
        return "serial PRIMARY KEY"
    if kind == "INTEGER":
        if column in FLAGS:
            return "boolean"
        if column in {"Size", "Version"}:
            return "bigint"
    return TYPES[kind]


def copy_field(value, kind):
    if value is None:
        return r"\N"
    text = str(value)
    if kind == "DATETIME":
        # .NET ticks have a seventh decimal place. Truncate it before
        # PostgreSQL rounds it up (possibly into the next second).
        text = re.sub(r"(\.\d{6})\d+", r"\1", text)
    return text.replace("\\", "\\\\").replace("\n", r"\n").replace("\r", r"\r").replace("\t", r"\t")


def fixture_sql(app):
    path = Path(__file__).resolve().parents[1] / "tests" / "fixtures" / app / f"{app}.db"
    sql = io.StringIO()
    sql.write("BEGIN; SET TIME ZONE 'UTC'; REVOKE CREATE ON SCHEMA public FROM PUBLIC;\n")
    with closing(sqlite3.connect(path.as_uri() + "?immutable=1", uri=True)) as db:
        sequences = dict(db.execute("SELECT name, seq FROM sqlite_sequence"))
        for (table,) in db.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"):
            cols = db.execute(f'PRAGMA table_info("{table}")').fetchall()
            definitions = [f'"{name}" {pg_type(name, kind, pk)}' for _, name, kind, _, _, pk in cols]
            sql.write(f'CREATE TABLE "{table}" ({", ".join(definitions)});\n')
            sql.write(f'COPY "{table}" FROM STDIN;\n')
            for row in db.execute(f'SELECT * FROM "{table}"'):
                sql.write("\t".join(copy_field(value, col[2]) for value, col in zip(row, cols)) + "\n")
            sql.write("\\.\n")
            # Some fixture tables have been emptied. Restore their high-water
            # marks as well, to catch accidental reuse of an issued ID.
            if seq := sequences.get(table):
                sql.write(f"""SELECT setval(pg_get_serial_sequence('"{table}"', 'Id'), {seq});\n""")
    if app == "radarr":
        # Radarr's AsDouble() maps to NUMERIC in SQLite and float8 in PostgreSQL.
        sql.write('ALTER TABLE "ScheduledTasks" ALTER COLUMN "Interval" TYPE double precision;\n')
    if app == "sonarr":
        # Native type coverage and an embedded quote in an identifier.
        # The legacy importer ignores extra columns.
        sql.write(r"""
ALTER TABLE "Tags"
    ADD "TestTimestamp" timestamptz,
    ADD "TestBytes" bytea,
    ADD "TestJson" jsonb,
    ADD "TestNumber" numeric,
    ADD "TestNull" text,
    ADD "TestUuid" uuid,
    ADD "TestBoolean" boolean,
    ADD "Test""Quote" text;
UPDATE "Tags" SET
    "TestTimestamp" = '2026-04-05 13:14:15.123456+02',
    "TestBytes" = '\x0001ff',
    "TestJson" = '{"a": 1}',
    "TestNumber" = 123.125,
    "TestUuid" = 'd876089a-6e91-4c5e-a716-6ab49aa363d4',
    "TestBoolean" = TRUE,
    "Test""Quote" = 'quoted value'
WHERE "Id" = 1;
""")
    # For the same-database daemon test the runtime role may create a
    # separate schema, but still cannot write the originals in public.
    sql.write(f"GRANT CREATE ON DATABASE {app} TO unarr_runtime;\n"
              "GRANT USAGE ON SCHEMA public TO reader, unarr_runtime;\n"
              "GRANT SELECT ON ALL TABLES IN SCHEMA public TO reader, unarr_runtime;\n"
              "GRANT SELECT ON ALL SEQUENCES IN SCHEMA public TO reader, unarr_runtime;\nCOMMIT;\n")
    return sql.getvalue()


def create(psql, dsn, env):
    psql("postgres", "CREATE ROLE reader LOGIN; ALTER ROLE reader SET default_transaction_read_only = on;")
    for app in APPS:
        print(f"Loading {app} fixture", flush=True)
        psql("postgres", f"CREATE DATABASE {app};")
        psql(app, fixture_sql(app))
        env[f"UNARR_TEST_{app.upper()}_POSTGRES"] = f"{dsn} user=reader dbname={app}"
        env[f"UNARR_TEST_{app.upper()}_POSTGRES_BACKEND"] = f"{dsn} user=unarr_runtime dbname={app}"
    # Keep the reference library untouched. A renamed column and a NULL in
    # that same column exercise different paths in the importer.
    variants = {
        "future": """
            UPDATE "VersionInfo" SET "Version" = 99999
            WHERE "Version" = (SELECT max("Version") FROM "VersionInfo");
        """,
        "missing_column": 'ALTER TABLE "Series" RENAME COLUMN "Added" TO "Renamed";',
        "unreadable": 'UPDATE "Series" SET "Path" = NULL;',
        "bad_rows": """
            ALTER TABLE "Series" ADD COLUMN "Unused" double precision DEFAULT 'NaN';
            UPDATE "Series" SET "Added" = NULL, "Actors" = '{', "Tags" = '[1, 1, 999]' WHERE "Id" = 1;
            UPDATE "EpisodeFiles" SET "Quality" = '{' WHERE "Id" = 361;
            INSERT INTO "Tags" ("Id", "Label") SELECT 900, "Label" FROM "Tags" WHERE "Id" = 1;
            GRANT CREATE ON DATABASE bad_rows TO unarr_runtime;
        """,
    }
    for name, sql in variants.items():
        psql("postgres", f"CREATE DATABASE {name} TEMPLATE sonarr;")
        psql(name, sql)
        env[f"UNARR_TEST_{name.upper()}_POSTGRES"] = f"{dsn} user=reader dbname={name}"
    env["UNARR_TEST_BAD_ROWS_POSTGRES_BACKEND"] = f"{dsn} user=unarr_runtime dbname=bad_rows"

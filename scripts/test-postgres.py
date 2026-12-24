#!/usr/bin/env python3
"""Run PostgreSQL tests against a disposable, Unix-socket-only cluster.

Run as a non-root user with initdb, pg_ctl, psql, cargo and Python 3 on PATH.
No existing server settings or passwords are used. For example:

    python3 scripts/test-postgres.py
    python3 scripts/test-postgres.py --fixtures
    python3 scripts/test-postgres.py cargo test -p unarr-core --features postgres --test postgres -- --ignored

A supplied command replaces the default tests. Each command receives
UNARR_TEST_POSTGRES_BACKEND for its own empty, writable database.
With --fixtures, also prepare read-only source databases and run the
import tests. The cluster is removed on exit.
"""

import argparse
import os
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TESTS = [
    ["cargo", "test", "-p", "unarr-core", "--features", "postgres", "--lib", "postgres_schema", "--", "--ignored"],
    ["cargo", "test", "-p", "unarr-core", "--features", "postgres", "--test", "postgres", "--", "--ignored"],
    ["cargo", "test", "-p", "unarr-api", "--features", "postgres", "--test", "http",
     "postgres_status_and_restore", "--", "--ignored", "--exact"],
]


IMPORT_TESTS = [
    ["cargo", "test", "-p", "unarr-import", "--features", "postgres", "--lib", "postgres", "--", "--ignored"],
    ["cargo", "test", "-p", "unarr-import", "--features", "postgres", "--test", "postgres", "--", "--ignored"],
]


def run(directory, commands, fixtures):
    # Ignore inherited libpq settings, especially PGHOSTADDR and PGSERVICE.
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("PG", "UNARR_TEST_"))}
    data = directory / "data"
    log = directory / "postgres.log"
    ctl = ["pg_ctl", "-D", str(data), "-w", "-s"]
    dsn = f"host={directory} port=5432 sslmode=disable"

    def psql(database, sql):
        subprocess.run(["psql", "-X", "-q", "-w", "-v", "ON_ERROR_STOP=1", "-d",
                        f"{dsn} user=unarr_admin dbname={database}"],
                       env=env, input=sql.encode("utf-8"), stdout=subprocess.DEVNULL, check=True)

    subprocess.run(["initdb", "-D", str(data), "-U", "unarr_admin", "--no-sync",
                    "--auth-local=trust", "--auth-host=reject", "--no-locale", "-E", "UTF8"],
                   env=env, stdout=subprocess.DEVNULL, check=True)
    try:
        subprocess.run(ctl + ["-o", f"-F -h '' -p 5432 -k {directory}", "-l", str(log), "start"],
                       env=env, check=True)
        # The application owns its database but has no cluster privileges.
        psql("postgres", "CREATE ROLE unarr_runtime LOGIN;")
        if fixtures:
            helper = runpy.run_path(str(ROOT / "scripts" / "test-postgres-fixtures.py"))
            helper["create"](psql, dsn, env)
        for i, command in enumerate(commands):
            database = "unarr_backend" if not i else f"unarr_backend_{i}"
            psql("postgres", f"CREATE DATABASE {database} OWNER unarr_runtime;")
            env["UNARR_TEST_POSTGRES_BACKEND"] = f"{dsn} user=unarr_runtime dbname={database}"
            subprocess.run(command, cwd=ROOT, env=env, check=True)
    except subprocess.CalledProcessError:
        if log.is_file():
            print(log.read_text()[-2000:], file=sys.stderr)
        raise
    finally:
        if (data / "postmaster.pid").exists():
            subprocess.run(ctl + ["-m", "fast", "stop"], env=env, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--fixtures", action="store_true", help="prepare anonymised PostgreSQL sources")
    parser.add_argument("command", nargs=argparse.REMAINDER, help="custom test command")
    args = parser.parse_args()
    commands = [args.command] if args.command else TESTS + (IMPORT_TESTS if args.fixtures else [])
    # A short, private socket path also fits the macOS unix socket limit.
    with tempfile.TemporaryDirectory(prefix="unarr-pg-", dir="/tmp") as tmp:
        run(Path(tmp), commands, args.fixtures)

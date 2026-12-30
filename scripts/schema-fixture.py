#!/usr/bin/env python3
"""Cut one of Unarr's databases down to a fixture of its schema level.

    scripts/schema-fixture.py DATABASE > tests/fixtures/databases/sonarr-12.sql

The SQL of the whole schema, with the first rows of every table and the rows
those refer to. DATABASE is only read; it must hold nothing private: have the
version import the originals' fixtures (`--import-from tests/fixtures/sonarr`).
docs/releasing.md says when one is needed.
"""

import sqlite3
import sys

ROWS = 2


def main(path: str) -> None:
    db = sqlite3.connect(":memory:")
    source = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    source.backup(db)
    source.close()
    level = db.execute("PRAGMA user_version").fetchone()[0]
    # The key of the session cookies stays with its installation.
    db.execute("DELETE FROM meta WHERE key = 'session.secret'")
    tables = [
        name
        for (name,) in db.execute(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY rowid DESC"
        )
    ]
    keep = {
        table: {rowid for (rowid,) in db.execute(f'SELECT rowid FROM "{table}" ORDER BY rowid LIMIT {ROWS}')}
        for table in tables
    }
    # A row kept keeps those it refers to, which may refer to others.
    grew = True
    while grew:
        grew = False
        for table in tables:
            for _, _, parent, column, key, *_ in db.execute(f'PRAGMA foreign_key_list("{table}")').fetchall():
                rowids = ",".join(map(str, keep[table]))
                found = {
                    rowid
                    for (rowid,) in db.execute(
                        f'SELECT rowid FROM "{parent}" WHERE "{key}" IN '
                        f'(SELECT "{column}" FROM "{table}" WHERE rowid IN ({rowids}))'
                    )
                }
                grew |= not found <= keep[parent]
                keep[parent] |= found
    for table in tables:
        db.execute(f'DELETE FROM "{table}" WHERE rowid NOT IN ({",".join(map(str, keep[table]))})')
    db.commit()
    # Tables come in the order of their names, not of what they refer to.
    print("PRAGMA foreign_keys = OFF;")
    print(f"PRAGMA user_version = {level};")
    for line in db.iterdump():
        print(line)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])

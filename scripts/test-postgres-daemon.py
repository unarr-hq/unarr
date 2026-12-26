"""Start all four personalities on a private cluster from test-postgres.py."""

import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET

APPS = ("sonarr", "radarr", "lidarr", "prowlarr")
VERSION = dict(sonarr="v3", radarr="v3", lidarr="v1", prowlarr="v1")
BINARY = Path("target/debug/unarrd").resolve()


def call(address, path, key, body=None):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"X-Api-Key": key, "Content-Type": "application/json"}
    req = urllib.request.Request(f"http://{address}{path}", data, headers)
    with urllib.request.urlopen(req, timeout=10) as response:
        return json.load(response)


def boot(data, env, restart, imports):
    listening = data / "listening"
    listening.unlink(missing_ok=True)
    with tempfile.TemporaryFile() as log:
        daemon = subprocess.Popen([BINARY, "--bind", "127.0.0.1", "--data", data,
                                   "--personalities", ",".join(APPS)],
                                  env=env, stdout=log, stderr=log)
        try:
            for _ in range(1200):
                if daemon.poll() is not None or listening.exists():
                    break
                time.sleep(0.1)
            servers = dict(row.split()[:2] for row in listening.read_text().splitlines())
            assert servers.keys() == set(APPS), servers
            for app, addr in servers.items():
                key = ET.parse(data / app / "config.xml").findtext("ApiKey")
                api = f"/api/{VERSION[app]}"
                assert call(addr, "/ping", key)["status"] == "OK"
                status = call(addr, api + "/system/status", key)
                assert status["databaseType"] == "postgreSQL", app
                assert call(addr, api + "/system/task", key)
                if app != "prowlarr":
                    assert call(addr, api + "/qualityprofile", key)
                tags = call(addr, api + "/tag", key)
                labels = [tag["label"] for tag in tags]
                if app in imports:
                    original = Path("tests/fixtures") / app / "config.xml"
                    assert key == ET.parse(original).findtext("ApiKey")
                    endpoint, expected = {"sonarr": ("series", 38), "radarr": ("movie", 193)}[app]
                    assert len(call(addr, api + "/" + endpoint, key)) == expected
                    assert len(call(addr, api + "/qualityprofile", key)) >= 10
                    assert call(addr, api + "/downloadclient", key)
                    assert call(addr, api + "/indexer", key)
                    assert call(addr, api + "/history", key)["totalRecords"] > 600
                    assert len(labels) == 2 + int(restart), labels
                else:
                    assert len(labels) == int(restart), labels
                if restart:
                    assert labels.count(app) == 1
                else:
                    assert call(addr, api + "/tag", key, {"label": app})["label"] == app
                assert not list((data / app).glob("*.db*")), app
            subprocess.run([BINARY, "--data", data, "healthcheck"], check=True, env=env)
        except Exception:
            log.seek(0)
            print(log.read().decode(errors="replace")[-6000:])
            raise
        finally:
            if daemon.poll() is None:
                daemon.send_signal(signal.SIGTERM)
                try:
                    daemon.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    daemon.kill()
                    daemon.wait()
                    raise


def main():
    # The launcher supplies a socket-only disposable server with a non-admin role.
    dsn = os.environ["UNARR_TEST_POSTGRES_BACKEND"]
    settings = dict(part.split("=", 1) for part in dsn.split())
    socket = settings["host"]
    assert socket.startswith("/tmp/unarr-pg-")
    assert (Path(socket) / "data" / "postmaster.pid").is_file()
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith(("UNARR_", *(app.upper() + "__" for app in APPS)))}
    env["UNARR_METADATA_UPSTREAM"] = "http://127.0.0.1:1"
    env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1,localhost"
    # Exercise same-database carryover on the two video fixtures. The
    # other two apps test blank bootstrapping in separate schemas in a
    # shared database. Their full imports are covered by the parity test.
    imports = ("sonarr", "radarr") if "UNARR_TEST_SONARR_POSTGRES_BACKEND" in os.environ else ()
    if imports:
        env["UNARR_IMPORT_POSTGRES"] = ",".join(imports)
    for app in APPS:
        source = os.environ[f"UNARR_TEST_{app.upper()}_POSTGRES_BACKEND"] if app in imports else dsn
        settings = dict(part.split("=", 1) for part in source.split())
        assert settings["host"] == socket and settings["user"] == "unarr_runtime"
        if app in imports:
            assert settings["dbname"] == app
        prefix = app.upper() + "__"
        env[prefix + "SERVER__PORT"] = "0"
        for key in ("host", "port", "user", "dbname"):
            suffix = "MAINDB" if key == "dbname" else key.upper()
            env[prefix + "POSTGRES__" + suffix] = settings[key]

    with tempfile.TemporaryDirectory() as tmp:
        data = Path(tmp)
        for app in imports:
            (data / app).mkdir()
            shutil.copyfile(Path("tests/fixtures") / app / "config.xml", data / app / "config.xml")
        boot(data, env, False, imports)
        # Keep the import flag set but remove all access to the original
        # data. A restart must use only Unarr's schema from here on.
        for app in imports:
            subprocess.run(
                ["psql", "-X", "-q", "-w", "-v", "ON_ERROR_STOP=1", "-h", socket, "-p", "5432",
                 "-U", "unarr_admin", "-d", app],
                input="REVOKE SELECT ON ALL TABLES IN SCHEMA public FROM unarr_runtime;\n"
                      "REVOKE SELECT ON ALL SEQUENCES IN SCHEMA public FROM unarr_runtime;\n",
                env={k: v for k, v in env.items() if not k.startswith("PG")},
                text=True, check=True,
            )
        boot(data, env, True, imports)
        env.pop("UNARR_IMPORT_POSTGRES", None)
        # Losing the PostgreSQL settings must not start an empty SQLite DB.
        result = subprocess.run([BINARY, "--bind", "127.0.0.1", "--data", data],
                                env={k: v for k, v in env.items() if "__POSTGRES__" not in k},
                                capture_output=True, timeout=10)
        assert result.returncode != 0 and not list(data.glob("*/*.db*"))
    print("All four PostgreSQL personalities passed initial startup, API writes and restart.")


if __name__ == "__main__":
    main()

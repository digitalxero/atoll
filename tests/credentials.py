"""Rotate one peer's credentials and check both native and SQL sessions."""

import stat
import subprocess

from cluster import Cluster, cli


def run():
    with Cluster(1) as db:
        home = db.home(1)
        db.request(
            1,
            "/v1/write",
            {
                "table": "orders",
                "mode": "insert",
                "rows": [{"customer_id": "private", "id": 1}],
            },
        )
        cluster = db.request(1, "/v1/status")["cluster"]
        before = db.auth(1)
        old_sql = [db.pg_env(1, reader) for reader in (False, True)]
        db.stop_all()
        result = cli("--home", home, "rotate-credentials")
        after = db.auth(1)
        assert before.keys() == after.keys()
        assert all(after[k] != before[k] for k in before)
        for key in [*after.values(), *before.values()]:
            assert key not in result.stdout + result.stderr
            assert key not in (home / "node.toml").read_text()
        for role, k in [
            ("reader", "reader"),
            ("writer", "writer"),
            ("admin", "admin"),
            ("metrics", "metrics"),
            ("pg-reader", "pg_reader_password"),
            ("pg-writer", "pg_password"),
        ]:
            assert cli("--home", home, "credential", role).stdout.strip() == after[k]
        for name in ("node.toml", "client.toml"):
            assert stat.S_IMODE((home / name).stat().st_mode) == 0o600
        db.start_all()
        assert db.request(1, "/v1/status")["cluster"] == cluster
        for role in ("reader", "writer", "metrics", "admin"):
            db.request(1, "/metrics", token=before[role], expected=401)
            db.request(1, "/metrics", role=role)
        assert len(db.request(1, "/v1/scan", {"table": "orders"})["rows"]) == 1
        for reader in (False, True):
            for is_old, env in (
                (True, old_sql[int(reader)]),
                (False, db.pg_env(1, reader)),
            ):
                proc = subprocess.run(
                    ["psql", "-XAtqw", "-c", "SELECT count(*) FROM orders"],
                    env=env,
                    capture_output=True,
                    timeout=10,
                )
                if is_old:
                    assert (
                        proc.returncode != 0 and b"authentication failed" in proc.stderr
                    )
                else:
                    assert proc.returncode == 0 and proc.stdout == b"1\n"
        db.stop_all()
        log = (db.root / "1.log").read_text()
        assert all(value not in log for value in [*before.values(), *after.values()])
        print(
            "Six new credentials, rejection of all previous credentials, SQL roles and stored rows verified"
        )


if __name__ == "__main__":
    run()

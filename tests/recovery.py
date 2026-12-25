"""Prove a fresh cluster recovers the expected cut and no forbidden files."""

import json
import uuid

from cluster import Cluster, cli


def run():
    with Cluster() as db:
        marker = "private-" + uuid.uuid4().hex
        restricted = db.request(
            2,
            "/v1/write",
            {
                "table": "orders",
                "mode": "insert",
                "rows": [{"customer_id": "x", "id": "199", "status": marker}],
            },
        )["group"]
        db.request(
            1,
            "/v1/sql",
            {"sql": "CREATE TABLE project (id bigint primary key, name text)"},
        )
        db.request(3, "/v1/sql", {"sql": "INSERT INTO project VALUES (6, 'atoll')"})
        before = db.request(1, "/v1/status")["cluster"]
        previous_password = db.auth(1)["reader"]
        db.request(2, "/v1/admin/backup", {}, role="writer", expected=403)
        db.request(1, "/v1/admin/backup", {"groups": [restricted]}, expected=403)
        db.request(
            2, "/v1/admin/checksums", {"table": "orders"}, role="writer", expected=403
        )
        db.request(
            1,
            "/v1/admin/checksums",
            {"table": "orders", "groups": [restricted]},
            expected=403,
        )
        db.request(
            2,
            "/v1/admin/checksums",
            {"table": "orders", "groups": [restricted, restricted]},
            expected=400,
        )
        snapshot = json.loads(cli("--home", db.home(2), "checksums", "orders").stdout)
        assert all(
            r["rows"] == int(r["group"] == restricted) for r in snapshot["groups"]
        )
        assert snapshot == db.request(3, "/v1/admin/checksums", {"table": "orders"})
        assert marker not in str(snapshot)
        description = json.loads(cli("--home", db.home(2), "backup").stdout)
        directory = db.home(2) / "backups" / description["backup"]
        manifest = directory / "manifest.json"
        assert json.loads(manifest.read_text()) == description
        assert marker not in manifest.read_text()
        db.request(1, "/v1/sql", {"sql": "DELETE FROM project WHERE id=6"})
        spec = db.data / "topology.toml"
        db.stop_all()
        wrong = db.root / "wrong.toml"
        wrong.write_text(spec.read_text().replace('equals = "x"', 'equals = "other"'))
        rejected = cli(
            "init",
            "--dir",
            db.root / "wrong",
            "--spec",
            wrong,
            "--restore-manifest",
            manifest,
            check=False,
        )
        assert rejected.returncode != 0 and "change placement" in rejected.stderr, (
            rejected.stderr
        )
        db.data = db.root / "restored"
        cli("init", "--dir", db.data, "--spec", spec, "--restore-manifest", manifest)
        missing = cli("--home", db.home(1), "serve", check=False)
        assert missing.returncode != 0 and "missing archive" in missing.stderr, (
            missing.stderr
        )
        archive = directory / f"group-{restricted}.atoll"
        content = archive.read_bytes()
        assert marker.encode() in content
        archive.write_bytes(content[:-1] + bytes([content[-1] ^ 1]))
        broken = cli("--home", db.home(3), "restore", "--from", directory, check=False)
        assert broken.returncode != 0 and "checksum mismatch" in broken.stderr, (
            broken.stderr
        )
        archive.write_bytes(content)
        for i in db.ids:
            restored = json.loads(
                cli("--home", db.home(i), "restore", "--from", directory).stdout
            )
            assert (restricted in restored["groups"]) == (i in (2, 3))
            assert ((db.home(i) / "restore" / archive.name).exists()) == (i in (2, 3))
        db.start_all()
        assert db.request(1, "/v1/status")["cluster"] != before
        db.request(1, "/v1/tables", token=previous_password, expected=401)
        for i in db.ids:
            assert db.request(i, "/v1/sql", {"sql": "SELECT * FROM project"})[
                "rows"
            ] == [["6", "atoll"]]
            rows = db.request(i, "/v1/scan", {"table": "orders"})["rows"]
            assert (marker in str(rows)) == (i in (2, 3))
        verified = db.request(2, "/v1/admin/checksums", {"table": "orders"})
        assert all(g["revision"] == 1 for g in verified["groups"])
        assert [{**g, "revision": 1} for g in snapshot["groups"]] == verified["groups"]
        db.request(
            3, "/v1/sql", {"sql": "UPDATE project SET name='resumed' WHERE id=6"}
        )
        assert (
            db.request(2, "/v1/scan", {"table": "project"})["rows"][0]["name"]
            == "resumed"
        )
        refused = cli("--home", db.home(1), "restore", "--from", directory, check=False)
        assert refused.returncode != 0 and "fresh recovery bootstrap" in refused.stderr
        print(
            "Recovery verified new identity, pre-backup data, schema and placement across 3 peers"
        )
        print(
            "Missing, corrupted, unauthorized, policy-changing and in-place restore requests were refused"
        )


if __name__ == "__main__":
    run()

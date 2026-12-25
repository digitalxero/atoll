"""Rotate trusted roots and voter pins without copying a peer's data or secrets to another peer."""

import http.client
import json
import ssl
import subprocess
from pathlib import Path

from cluster import Cluster, cli


def healthy(db, i, ca: Path, accepted: bool):
    context = ssl.create_default_context(cafile=ca)
    conn = http.client.HTTPSConnection(
        "127.0.0.1", db.port + 11 + 100 * (i - 1), context=context, timeout=5
    )
    try:
        try:
            conn.request("GET", "/health/ready")
            response = conn.getresponse()
        except ssl.SSLCertVerificationError:
            assert not accepted, (i, ca)
        else:
            assert accepted and response.status == 200, (i, ca, response.status)
            response.read()
    finally:
        conn.close()


def run():
    with Cluster(3) as db:
        original = db.data / "ca.pem"
        bundle = db.root / "bundle"
        new = bundle / "ca.pem"
        identity = db.request(1, "/v1/status")["cluster"]
        secrets = {i: db.auth(i) for i in db.ids}
        db.request(
            2,
            "/v1/write",
            {
                "table": "orders",
                "mode": "insert",
                "rows": [{"customer_id": "x", "id": "1234", "status": "private"}],
            },
        )
        cli("--home", db.home(1), "tls", "issue", "--dir", bundle)
        assert new.read_bytes() != original.read_bytes()
        assert (
            bundle / "trust.pem"
        ).read_bytes() == original.read_bytes() + new.read_bytes()
        for i in db.ids:
            folder = bundle / f"node-{i}"
            assert {p.name for p in folder.iterdir()} == {
                "node.key",
                "node.pem",
                "ca.pem",
                "identity.toml",
            }
            assert (folder / "node.key").stat().st_mode & 0o077 == 0
            healthy(db, i, new, False)
            assert (
                cli(
                    "--home",
                    db.home(i),
                    "tls",
                    "prepare",
                    "--bundle",
                    folder,
                    check=False,
                ).returncode
                != 0
            )
            assert (
                cli("--home", db.home(i), "rotate-credentials", check=False).returncode
                != 0
            )
        for number, phase in enumerate(["prepare", "activate", "finalize"]):
            for i in db.ids:
                home = db.home(i)
                folder = bundle / f"node-{i}"
                before = (home / "node.pem").read_bytes()
                db.stop(i)

                def update(step, source=folder, *, check=False, home=home):
                    return cli(
                        "--home", home, "tls", step, "--bundle", source, check=check
                    )

                assert update(phase, bundle / f"node-{i % 3 + 1}").returncode != 0
                if phase == "prepare":
                    assert update("activate").returncode != 0
                    assert update("finalize").returncode != 0
                if phase == "activate":
                    assert update("finalize").returncode != 0
                update(phase, check=True)
                assert update(phase).returncode != 0
                assert (before != (home / "node.pem").read_bytes()) == (
                    phase == "activate"
                )
                assert db.auth(i) == secrets[i]
                assert (home / "ca.pem").read_bytes() == (
                    new if phase == "finalize" else bundle / "trust.pem"
                ).read_bytes()
                db.start(i)
                db.wait_ready()
                healthy(db, i, bundle / "trust.pem", True)
                healthy(db, i, new, number >= 1)
                healthy(db, i, original, number == 0)
                status = db.request(i, "/v1/status")
                assert status["cluster"] == identity
                assert (
                    status["tls_phase"] == ["prepared", "activated", "steady"][number]
                )
                receipt = json.loads(
                    cli(
                        "--home",
                        home,
                        "write",
                        "orders",
                        json.dumps(
                            {
                                "customer_id": "test",
                                "id": number * 3 + i,
                                "status": phase,
                            }
                        ),
                    ).stdout
                )
                assert receipt["affected"] == 1
                env = db.pg_env(i)
                result = subprocess.run(
                    [
                        "psql",
                        "-XAtqw",
                        "-c",
                        "SELECT count(*) FROM orders WHERE customer_id='x'",
                    ],
                    check=True,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                assert int(result.stdout) == (0 if i == 1 else 1)
        for peer in db.ids:
            rows = db.request(peer, "/v1/scan", {"table": "orders"})["rows"]
            assert len(rows) == 9 + int(peer != 1)
            assert ("private" in str(rows)) == (peer != 1)
        print(
            "TLS prepare, activate and finalize passed across nine restarts with fresh roots, pinned voters, SQL and HTTPS"
        )


if __name__ == "__main__":
    run()

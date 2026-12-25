"""Exercise the release in three private network namespaces with separate voter volumes."""

import argparse
import ipaddress
import json
import os
import subprocess
import tempfile
import uuid
from pathlib import Path

from cluster import ROOT, eventually
from container import podman

# The probe shares only the first peer's network namespace. Give it the
# public CA, no client credentials and no access to any peer volume.
PROBE = r"""
import socket, ssl, struct, sys
ctx = ssl.create_default_context(cafile="/ca.pem")
for i, host in enumerate(sys.argv[1:]):
    for sql in (True, False):
        port = (7432 if sql else 7443) + 100 * i
        with socket.create_connection((host, port), timeout=5) as connection:
            assert connection.getsockname()[0] == sys.argv[1]
            try:
                if sql:
                    connection.sendall(struct.pack("!II", 8, 80877103))
                    reply = connection.recv(1)
                    if not reply:
                        assert i > 0
                        continue
                    assert reply == b"S"
                with ctx.wrap_socket(connection, server_hostname=host) as secure:
                    assert i == 0, (host, port, "unexpected TLS connection")
                    if not sql:
                        secure.sendall(b"GET /health/ready HTTP/1.1\r\nHost: atoll\r\nConnection: close\r\n\r\n")
                        assert secure.recv(4096).startswith(b"HTTP/1.1 200")
            except (ConnectionResetError, BrokenPipeError, ssl.SSLEOFError, ssl.SSLZeroReturnError):
                assert i > 0
print("PASS local PostgreSQL and HTTPS TLS, remote clients refused before authentication")
"""
HOME = "/var/lib/atoll"
SAFE = [
    "--pull=never",
    "--read-only",
    "--cap-drop=all",
    "--security-opt=no-new-privileges",
]


def exercise(folder, base, reference, network, containers, probe):
    net = json.loads(podman("network", "inspect", network))[0]
    subnet = ipaddress.ip_network(net["subnets"][0]["subnet"])
    assert net["internal"] and subnet.is_private and subnet.version == 4
    addresses = [str(subnet[n]) for n in [10, 11, 12]]
    spec = json.loads((base / "image/image.json").read_text())
    image = podman("pull", "--quiet", reference or "oci:" + str(base / "image/oci"))
    details = json.loads(podman("image", "inspect", image))[0]
    assert details["Digest"] == spec["manifest_digest"]
    assert details["Config"]["User"] == "10001:10001"
    binary = base / "candidate/atoll"
    topology = subprocess.check_output([binary, "example"], text=True)
    for addr in addresses:
        topology = topology.replace('host = "127.0.0.1"', f'host = "{addr}"', 1)
        topology = topology.replace(
            "client_networks = []", f'client_networks = ["{addr}/32"]', 1
        )
    spec_file = folder / "topology.toml"
    spec_file.write_text(topology)
    root = folder / "cluster"
    subprocess.run(
        [binary, "init", "--spec", spec_file, "--dir", root, "--bind", "0.0.0.0"],
        check=True,
    )
    for i, addr in enumerate(addresses, 1):
        node = root / f"node-{i}"
        containers[i] = podman(
            "run",
            *SAFE,
            "--userns=keep-id:uid=10001,gid=10001",
            "--network",
            network,
            "--ip",
            addr,
            "-d",
            "--name",
            f"{network}-{i}",
            "-v",
            f"{node}:{HOME}",
            image,
            "--home",
            HOME,
            "serve",
        )

    def command(i, *args, rejected=False):
        proc = subprocess.run(
            [
                "podman",
                "exec",
                containers[i],
                "/usr/local/bin/atoll",
                "--home",
                HOME,
                *args,
            ],
            capture_output=True,
            text=True,
            timeout=45,
        )
        if rejected:
            assert proc.returncode != 0 and "42501" in proc.stderr, proc.stderr
            return None
        assert proc.returncode == 0, proc.stderr
        return json.loads(proc.stdout)

    for i in containers:
        eventually(lambda i=i: command(i, "status")["ready"], timeout=60)
    podman_args = [
        "run",
        "--rm",
        *SAFE,
        "--network",
        "container:" + containers[1],
        "-v",
        f"{root / 'ca.pem'}:/ca.pem:ro",
        probe,
        "python3",
        "-c",
        PROBE,
        *addresses,
    ]
    print(podman(*podman_args))
    for i in containers:
        row = json.dumps({"customer_id": "global", "id": i, "status": f"from-{i}"})
        assert command(i, "write", "orders", row)["affected"] == 1
    marker = uuid.uuid4().hex
    private = json.dumps({"customer_id": "x", "id": 4, "status": marker})
    group = command(2, "write", "orders", private)["group"]
    command(1, "write", "orders", '{"customer_id":"x","id":9}', rejected=True)
    for i in containers:
        rows = command(i, "scan", "orders")["rows"]
        assert len(rows) == (3 if i == 1 else 4)
        assert {r["status"] for r in rows if r["customer_id"] == "global"} == {
            "from-1",
            "from-2",
            "from-3",
        }
        assert (marker in str(rows)) == (i != 1)
    podman("kill", "--signal=KILL", containers[1])

    def elected():
        # Readiness can be cached from just before the crash. Wait for
        # both surviving voters to observe the replacement leader.
        states = [command(i, "status") for i in (2, 3)]
        leaders = [{g["id"]: g["leader"] for g in state["groups"]} for state in states]
        return (
            leaders[0] == leaders[1]
            and leaders[0].get(1) in (2, 3)
            and all(s["ready"] for s in states)
        )

    eventually(elected, timeout=60)
    row = '{"customer_id":"global","id":5,"status":"survived"}'
    assert command(3, "write", "orders", row)["affected"] == 1
    command(2, "checkpoint")
    command(3, "checkpoint")
    podman("start", containers[1])
    eventually(lambda: command(1, "status")["ready"], timeout=60)
    assert command(1, "sql", "SELECT status FROM orders WHERE id=5")["rows"] == [
        ["survived"]
    ]
    assert (
        command(1, "sql", "SELECT status FROM orders WHERE customer_id='x'")["rows"]
        == []
    )
    command(1, "backup")
    assert command(2, "checksums", "orders") == command(3, "checksums", "orders")
    for container in containers.values():
        podman("stop", "--time=20", container)
    excluded = root / "node-1"
    assert not (excluded / f"group-{group}.redb").exists()
    for path in excluded.rglob("*"):
        if path.is_file():
            assert marker.encode() not in path.read_bytes(), path
    print(
        "PASS three containers, active writes, CIDR isolation, restricted stores, recovery and digest comparison",
        spec["manifest_digest"],
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--base", type=Path, default=ROOT / ".dev/release")
    parser.add_argument("--reference")
    parser.add_argument(
        "--probe",
        default=os.environ.get("ATOLL_PROBE", "docker.io/library/python:3.13-slim"),
    )
    args = parser.parse_args()
    network = "atoll-test-" + uuid.uuid4().hex[:12]
    containers = {}
    with tempfile.TemporaryDirectory() as tmp:
        podman("network", "create", "--internal", "--disable-dns", network)
        try:
            exercise(
                Path(tmp),
                args.base.resolve(),
                args.reference,
                network,
                containers,
                args.probe,
            )
        except BaseException:
            for container in containers.values():
                print(podman("logs", "--tail=8", container, check=False))
            raise
        finally:
            for container in containers.values():
                podman("rm", "--force", container, check=False)
            podman("network", "rm", network)


if __name__ == "__main__":
    main()

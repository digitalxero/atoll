#!/usr/bin/env python3
"""Install checksum-pinned Linux amd64 qualification tools into a private directory."""

# Adapted from digitalxero/rustty-rabbit (MIT), see docs/release.md.
import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

RELEASES = {
    "jdbc": [
        (
            "org.postgresql",
            "42.7.15",
            "postgresql-42.7.15.jar",
            "9776fca62dfc84f312d5c1aff9791f6f3cf56d518a8eca4a3a8dca7a95ef8881",
            ["postgresql.jar"],
        )
    ],
    "packaging": [
        (
            "goreleaser/nfpm",
            "2.49.2",
            "nfpm_2.49.2_Linux_x86_64.tar.gz",
            "494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15",
            ["nfpm"],
        ),
    ],
    "security": [
        (
            "aquasecurity/trivy",
            "0.77.0",
            "trivy_0.77.0_Linux-64bit.tar.gz",
            "c9504e6ff8184b91e8e7266c84ad8538f76347f1e5488e07cb083855883cd9a6",
            ["trivy"],
        ),
        (
            "gitleaks/gitleaks",
            "8.30.1",
            "gitleaks_8.30.1_linux_x64.tar.gz",
            "551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb",
            ["gitleaks"],
        ),
    ],
    "distribution": [
        (
            "sigstore/cosign",
            "3.1.6",
            "cosign-linux-amd64",
            "318a99ade4156a0c4113aa983b46c0a0830fa7896a096c63121ee47b610a94c6",
            ["cosign"],
        ),
        (
            "google/go-containerregistry",
            "0.22.1",
            "go-containerregistry_Linux_x86_64.tar.gz",
            "0ab7a1d6932a213aed964ce97666c3077fe691c8606413674a8b3e0b9ec4cda0",
            ["crane"],
        ),
    ],
    "inventory": [
        (
            "anchore/syft",
            "1.57.2",
            "syft_1.57.2_linux_amd64.tar.gz",
            "ad92bd3ec1b94a3df01d4d0aec199afa9c42b72e86da436ff5f837914d32706b",
            ["syft"],
        ),
    ],
    "receivers": [
        (
            "open-telemetry/opentelemetry-collector-releases",
            "0.167.0",
            "otelcol_0.167.0_linux_amd64.tar.gz",
            "e8a6ff7207221f7db70772c3eb9fdacee8d90153c8809fb34cfc2bf3037b02b2",
            ["otelcol"],
        ),
        (
            "prometheus/prometheus",
            "3.17.0",
            "prometheus-3.17.0.linux-amd64.tar.gz",
            "9a73a05033c76ccec9dba2285eabdd897d347186908fa79417356f915fdb9427",
            ["prometheus", "promtool"],
        ),
    ],
    "cloud": [
        (
            "open-telemetry/opentelemetry-collector-releases",
            "0.167.0",
            "otelcol-contrib_0.167.0_linux_amd64.tar.gz",
            "d18d46290e760f6bdd3bed1a5d867e3431609532f429976d70082f37418872b8",
            ["otelcol-contrib"],
        ),
    ],
}


def install(destination, repo, version, name, digest, binaries):
    url = f"https://github.com/{repo}/releases/download/v{version}/{name}"
    print(f"Verifying {name}", flush=True)
    if repo == "org.postgresql":
        url = f"https://repo.maven.apache.org/maven2/org/postgresql/postgresql/{version}/{name}"
    with tempfile.TemporaryDirectory(dir=destination) as tmp:
        archive = Path(tmp) / "upstream"
        subprocess.run(
            [
                "curl",
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--retry",
                "3",
                "--connect-timeout",
                "30",
                "--max-time",
                "300",
                "--output",
                archive,
                url,
            ],
            check=True,
        )
        with archive.open("rb") as src:
            if hashlib.file_digest(src, "sha256").hexdigest() != digest:
                raise RuntimeError(f"{name} SHA-256 mismatch")
        if not name.endswith(".tar.gz"):
            (binary,) = binaries
            archive.chmod(0o644 if name.endswith(".jar") else 0o755)
            archive.replace(destination / binary)
            return
        with tarfile.open(archive) as tar:
            for binary in binaries:
                (member,) = [
                    m
                    for m in tar.getmembers()
                    if Path(m.name).name == binary and m.isfile()
                ]
                path = Path(tmp) / binary
                with tar.extractfile(member) as src, path.open("xb") as dst:
                    shutil.copyfileobj(src, dst)
                path.chmod(0o755)
                path.replace(destination / binary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("groups", choices=RELEASES.keys(), nargs="+")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("the verified release toolchain targets Linux x86_64")
    output = Path(os.environ.get("ATOLL_TOOLS_DIR", ".dev/tools")).resolve()
    output.mkdir(parents=True, exist_ok=True)
    for group in args.groups:
        for release in RELEASES[group]:
            install(output, *release)
    print(f"Installed into {output}")

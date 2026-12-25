"""Run selected SDKs against a local test peer without tokens on command lines."""

import argparse
import os
import subprocess
import sys
import tomllib
from pathlib import Path

root = Path(__file__).resolve().parents[1]
commands = {
    "python": [sys.executable, "-m", "unittest", "-v", "test_client"],
    "go": ["go", "test", "-race", "-count=1", "-v", "./..."],
    "typescript": ["npm", "test"],
}


def sdk_env(home: Path) -> dict[str, str]:
    node = tomllib.loads((home / "node.toml").read_text())
    credentials = tomllib.loads((home / "client.toml").read_text())
    peer = next(p for p in node["topology"]["peers"] if p["id"] == node["node"])
    ca = str((home / "ca.pem").resolve())
    return {
        **os.environ,
        "ATOLL_URL": f"https://{peer['host']}:{peer['api']}",
        "ATOLL_TOKEN": credentials["writer"],
        "ATOLL_TEST_ADMIN": credentials["admin"],
        "ATOLL_CA": ca,
        "ATOLL_TEST_CA_PEM": Path(ca).read_text(),
        "NODE_EXTRA_CA_CERTS": ca,
        "GOWORK": "off",
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("clients", nargs="*", default=list(commands))
    args = parser.parse_args()
    env = sdk_env(Path(os.environ["ATOLL_HOME"]))
    for sdk in args.clients:
        subprocess.run(
            commands[sdk], env=env, cwd=root / "clients" / sdk, check=True, timeout=240
        )

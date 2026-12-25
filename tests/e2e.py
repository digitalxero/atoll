"""Independently runnable acceptance suites for a release binary."""
import argparse
import subprocess
import sys

from cluster import Cluster, ROOT


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--drivers", action="store_true")
    parser.add_argument("--sdks", nargs="+", choices=["go","typescript","python"])
    parser.add_argument("--console", action="store_true")
    choices = parser.parse_args()
    with Cluster(3) as db:
        if choices.drivers:
            subprocess.run(
                [sys.executable, ROOT / "tests/drivers.py"],
                env=db.pg_env(1), check=True, timeout=100,
            )
        if choices.sdks:
            subprocess.run(
                [sys.executable, ROOT / "tests/sdks.py", *choices.sdks],
                env=db.pg_env(2), check=True, timeout=600,
            )
        if choices.console:
            subprocess.run(
                ["node", ROOT / "web/tests/console.mjs"], env={**db.pg_env(2), "NODE_EXTRA_CA_CERTS":str(db.home(2)/"ca.pem")},
                check=True, timeout=180,
            )

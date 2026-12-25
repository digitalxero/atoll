"""Independently runnable acceptance suites for a release binary."""

import argparse
import os
import subprocess
import sys

from cluster import ROOT, Cluster

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--drivers", action="store_true")
    parser.add_argument("--sdks", nargs="+", choices=["go", "typescript", "python"])
    parser.add_argument("--console", action="store_true")
    parser.add_argument("--node-pg", action="store_true")
    parser.add_argument("--pgx", action="store_true")
    parser.add_argument("--jdbc", action="store_true")
    choices = parser.parse_args()
    with Cluster(3) as db:
        if choices.drivers:
            subprocess.run(
                [sys.executable, ROOT / "tests/drivers.py"],
                env=db.pg_env(1),
                check=True,
                timeout=100,
            )
        if choices.node_pg:
            subprocess.run(
                ["node", ROOT / "tests/node-pg/driver.mjs"],
                env=db.pg_env(2),
                check=True,
                timeout=60,
            )
        if choices.pgx:
            subprocess.run(
                ["go", "test", "-count=1", "-v", "./..."],
                cwd=ROOT / "tests/pgx",
                env={**db.pg_env(2), "ATOLL_PGX_TEST": "1", "GOWORK": "off"},
                check=True,
                timeout=300,
            )
        if choices.jdbc:
            jar = (
                ROOT
                / os.environ.get("ATOLL_TOOLS_DIR", ".dev/tools")
                / "postgresql.jar"
            )
            subprocess.run(
                ["java", "--class-path", jar, ROOT / "tests/PostgresDriver.java"],
                env=db.pg_env(3),
                check=True,
                timeout=100,
            )
        if choices.sdks:
            subprocess.run(
                [sys.executable, ROOT / "tests/sdks.py", *choices.sdks],
                env=db.pg_env(2),
                check=True,
                timeout=600,
            )
        if choices.console:
            subprocess.run(
                ["node", ROOT / "web/tests/console.mjs"],
                env={**db.pg_env(2), "NODE_EXTRA_CA_CERTS": str(db.home(2) / "ca.pem")},
                check=True,
                timeout=180,
            )

"""Run out-of-tree consumers against three real processes, using installed packages only."""

import subprocess
import sys
from pathlib import Path

from cluster import Cluster
from sdks import sdk_env

if __name__ == "__main__":
    with Cluster(3) as db:
        env = sdk_env(db.home(2))
        env.pop("PYTHONPATH", None)
        env.pop("NODE_PATH", None)
        subprocess.run(sys.argv[1:], env=env, cwd=Path.cwd(), timeout=240, check=True)
        print("PASS installed client against three peers")

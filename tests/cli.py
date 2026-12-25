"""Check CLI output when a pipe reader exits, a stream closes or a write fails."""

import os
import subprocess
from pathlib import Path

from cluster import BINARY, Cluster


def check_output(home, sink, *args, success=True):
    proc = subprocess.run(
        [BINARY, "--home", home, *args],
        stdout=sink,
        stderr=subprocess.PIPE,
        timeout=10,
    )
    assert b"panicked" not in proc.stderr, (args, proc.stderr)
    assert proc.returncode == (0 if success else 1), (args, proc.stderr)
    if not success:
        assert proc.stderr, args


def run():
    with Cluster(1) as db:
        home = db.home(1)
        # Close the read end before spawning the writer, avoiding any race
        # between a small response fitting in the pipe and grep -q exiting.
        reader, writer = os.pipe()
        os.close(reader)
        with os.fdopen(writer, "wb") as pipe:
            check_output(home, pipe, "example")
            check_output(home, pipe, "status")
            check_output(home, pipe, "sql", "SELECT count(*) FROM orders")
            check_output(home, pipe, "watch", "orders", "--snapshot")
            check_output(home, pipe, "sql", "SELECT * FROM missing", success=False)
        if Path("/dev/full").is_char_device():
            with open("/dev/full", "wb") as full:
                check_output(home, full, "example", success=False)
        print("CLI exits on closed pipes and reports SQL and output errors")


if __name__ == "__main__":
    run()

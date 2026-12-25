"""Run the verified OCI image, including SIGTERM and persistent state, with rootless Podman."""

import argparse
import json
import subprocess
import tempfile
import uuid
from pathlib import Path

from cluster import ROOT, eventually


def podman(*args, check=True):
    return subprocess.run(
        ["podman", *map(str, args)],
        stdout=subprocess.PIPE,
        text=True,
        check=check,
        timeout=180,
    ).stdout.strip()


def run(base, reference):
    spec = json.loads((base / "image/image.json").read_text())
    image = podman("pull", "--quiet", reference or "oci:" + str(base / "image/oci"))
    image_data = json.loads(podman("image", "inspect", image))[0]
    assert image_data["Digest"] == spec["manifest_digest"]
    assert image_data["Config"]["User"] == "10001:10001"
    with tempfile.TemporaryDirectory() as tmp:
        data = Path(tmp)
        for i in range(2):
            name = "atoll-smoke-" + uuid.uuid4().hex[:10]
            container = podman(
                "run",
                "--pull=never",
                "--userns=keep-id:uid=10001,gid=10001",
                "--read-only",
                "--cap-drop=all",
                "--security-opt=no-new-privileges",
                "--network=none",
                "-d",
                "--name",
                name,
                "-v",
                f"{data}:/var/lib/atoll",
                image,
            )

            def request(*args, container=container):
                return podman(
                    "exec",
                    container,
                    "/usr/local/bin/atoll",
                    "--home",
                    "/var/lib/atoll/node-1",
                    *args,
                )

            try:

                def ready(container=container):
                    assert (
                        podman("inspect", "--format", "{{.State.Running}}", container)
                        == "true"
                    )
                    if not (data / "node-1/initialized").exists():
                        return False
                    try:
                        return json.loads(request("status"))["ready"]
                    except subprocess.CalledProcessError:
                        return False

                eventually(ready)
                if i == 0:
                    assert (
                        json.loads(
                            request(
                                "write",
                                "orders",
                                '{"customer_id":"example","id":13,"status":"first"}',
                            )
                        )["affected"]
                        == 1
                    )
                else:
                    assert json.loads(request("sql", "select status from orders"))[
                        "rows"
                    ] == [["first"]]
                podman("stop", "--time=20", container)
                assert (
                    podman("inspect", "--format", "{{.State.ExitCode}}", container)
                    == "0"
                )
            except BaseException:
                print(podman("logs", "--tail=10", container, check=False))
                raise
            finally:
                podman("rm", "--force", container)
    print(
        "PASS rootless, read-only filesystem, all capabilities dropped, SIGTERM and persistent restart",
        spec["manifest_digest"],
    )


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--base", type=Path, default=ROOT / ".dev/release")
    cli.add_argument(
        "--reference", help="Published image to verify instead of the local layout"
    )
    options = cli.parse_args()
    run(options.base.resolve(), options.reference)

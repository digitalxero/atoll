#!/usr/bin/env python3
"""Plan numbered previews and publish through a protected, explicit GitLab pipeline."""

# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
import argparse
import json
import os
import re
import sys
import tempfile
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import candidate
import distribution
import packages
import registry as containers
import repositories
import signing
from candidate import BASE, ROOT, dump, require

sys.path.insert(0, str(ROOT / ".repo-policy"))
from release import next_version, run, versioned_tags  # noqa: E402

PROJECT = "digitalxero/atoll"
ORIGIN = "https://gitlab.com/" + PROJECT
API = "https://gitlab.com/api/v4/projects/"
IMAGE = "registry.gitlab.com/" + PROJECT
PREVIEW = re.compile(r"v(\d+\.\d+\.\d+)-preview\.([1-9]\d*)")


def protected_branch(env):
    return (
        env.get("GITLAB_CI") == "true"
        and env.get("CI_PROJECT_PATH") == PROJECT
        and env.get("CI_PROJECT_URL") == ORIGIN
        and env.get("CI_REGISTRY_IMAGE") == IMAGE
        and env.get("CI_REGISTRY") == "registry.gitlab.com"
        and env.get("CI_COMMIT_BRANCH") == env.get("CI_DEFAULT_BRANCH") == "main"
        and not env.get("CI_COMMIT_TAG")
        and env.get("CI_COMMIT_REF_PROTECTED") == "true"
        and env.get("CI_PIPELINE_SOURCE") in {"web", "api"}
        and env.get("CI_ENVIRONMENT_NAME") == "release"
        and env.get("CI_PROJECT_ID", "").isdigit()
    )


def changelog(folder, tags, tag):
    ledger = folder / "changelog.yml"
    # chglog init ignores prereleases. Replay numbered previews in an
    # ordinary temporary clone. Never rewrite the user's checkout or tags.
    versions = sorted(
        (t for t in tags if PREVIEW.fullmatch(t)),
        key=lambda t: tuple(map(int, re.findall(r"\d+", t))),
    )
    ledger.write_text("[]\n")
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "source"
        run(
            "git",
            "clone",
            "--quiet",
            "--no-hardlinks",
            "--no-checkout",
            "--no-tags",
            str(ROOT),
            str(source),
        )
        revisions = []
        for version in versions:
            ref = "refs/tags/" + version
            sha = run("git", "rev-parse", ref + "^{commit}")
            run("git", "-C", str(source), "update-ref", ref, sha)
            revisions.append((version, sha))
        if tag not in versions:
            revisions.append((tag, run("git", "rev-parse", "HEAD")))
        for version, sha in revisions:
            run("git", "-C", str(source), "update-ref", "--no-deref", "HEAD", sha)
            run(
                "chglog",
                "add",
                str(source),
                "--conventional-commits",
                "--exclude-merge-commits",
                "--version",
                version,
                "--input",
                str(ledger),
                "--output",
                str(ledger),
                capture=False,
            )
            stamp = run("git", "show", "-s", "--format=%cI", sha)
            ledger.write_text(
                re.sub(
                    r"(?m)^  date: .+$", "  date: " + stamp, ledger.read_text(), count=1
                )
            )
    for template, name in (("repo", "CHANGELOG.md"), ("release", "RELEASE_NOTES.md")):
        run(
            "chglog",
            "format",
            "--input",
            str(ledger),
            "--template",
            template,
            "--output",
            str(folder / name),
            capture=False,
        )
        require((folder / name).read_text().strip(), f"empty {name}")


def prepare(folder):
    require(
        run("git", "rev-parse", "--is-shallow-repository") == "false",
        "fetch full Git history before release planning",
    )
    sha = run("git", "rev-parse", "HEAD")
    version = candidate.version()
    packages.coordinates(version)
    tag = "v" + version
    tags = versioned_tags()
    suggested = next_version()
    # Cargo and all clients pin the numbered preview. The first base version
    # comes from svu. Later previews on the same line increment separately.
    same_line = [
        int(m[2])
        for t in tags
        if (m := PREVIEW.fullmatch(t)) and m[1] == PREVIEW.fullmatch(tag)[1]
    ]
    points_here = tag in run("git", "tag", "--points-at", sha).splitlines()
    base_version = "v" + PREVIEW.fullmatch(tag)[1]
    eligible = points_here or (
        tag not in tags
        and base_version not in tags
        and (bool(same_line) or suggested.split("-")[0] == base_version)
        and int(PREVIEW.fullmatch(tag)[2]) == max(same_line, default=0) + 1
    )
    if os.environ.get("ATOLL_RELEASE"):
        require(
            eligible and os.environ["ATOLL_RELEASE"] == tag,
            "release must match the next numbered preview",
        )
    folder.mkdir(parents=True, exist_ok=True)
    changelog(folder, tags, tag)
    plan = dict(commit=sha, version=version, tag=tag, svu=suggested, eligible=eligible)
    dump(folder / "plan.json", plan)
    print(f"Prepared {tag} for {sha}. svu suggests {suggested}. Eligible: {eligible}.")
    return plan


def request(method, url, body=None):
    """Use the job credential only on the initial GitLab request, including on download redirects."""
    req = Request(url, method=method)
    req.add_unredirected_header("JOB-TOKEN", os.environ["CI_JOB_TOKEN"])
    if body is not None:
        req.add_header(
            "Content-Type",
            "application/json" if method == "POST" else "application/octet-stream",
        )
    try:
        with urlopen(req, data=body, timeout=180) as response:
            return response.read()
    except HTTPError as exc:
        if method == "GET" and exc.code == 404:
            return None
        raise RuntimeError(f"GitLab {method} failed with HTTP {exc.code}") from None


def upload(registry, files):
    # Avoid duplicate files on a retry. Verify already uploaded parts before
    # sending anything else, and read back every new file before publishing.
    missing = []
    for path in files:
        url = registry + "/" + path.name
        existing = request("GET", url)
        if existing is None:
            missing.append((url, path))
        else:
            require(
                existing == path.read_bytes(),
                "registry contains different bytes for " + path.name,
            )
    for url, path in missing:
        content = path.read_bytes()
        request("PUT", url, content)
        require(
            request("GET", url) == content,
            "registry verification failed for " + path.name,
        )
        print("Uploaded and verified " + path.name)


def check_refs(branch, sha, tag):
    head = "refs/heads/" + branch
    ref = "refs/tags/" + tag
    remote = run("git", "ls-remote", "origin", head, ref, ref + "^{}")
    refs = {r: oid for oid, r in (row.split() for row in remote.splitlines())}
    require(refs.get(head) == sha, "superseded pipeline")
    require(
        refs.get(ref + "^{}", refs.get(ref, sha)) == sha,
        "preview tag already belongs to a different commit",
    )


def distribute(base, tag, registry, api):
    with signing.signing_keys() as keys, tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        subject = distribution.prepare(
            base,
            folder,
            keys,
            lambda name: request("GET", registry + "/" + name),
            release=True,
        )
        files = sorted((folder / "packages").iterdir())
        with containers.registry(IMAGE, subject, keys) as client:
            client.login()
            require(client.resolve(tag) in (None, subject), "conflicting image tag")
            upload(registry, files)
            client.push(base / "image/oci", tag)
            repositories.publish(
                folder / "repo",
                api + "/packages/generic/" + repositories.CHANNEL,
                request,
            )
            return [p.name for p in files], client.ref


def publish(base):
    require(
        protected_branch(os.environ),
        "requires an explicit protected release pipeline on GitLab",
    )
    sha, branch = os.environ["CI_COMMIT_SHA"], os.environ["CI_DEFAULT_BRANCH"]
    meta = candidate.verify(base, release=True)
    plan = json.loads((base / "plan/plan.json").read_text())
    tag = "v" + meta["version"]
    require(
        PREVIEW.fullmatch(tag)
        and plan["tag"] == tag == os.environ["ATOLL_RELEASE"]
        and plan["commit"] == meta["commit"] == sha
        and plan["version"] == meta["version"]
        and plan["eligible"] is True,
        "release plan differs from this candidate",
    )
    check_refs(branch, sha, tag)
    api = API + os.environ["CI_PROJECT_ID"]
    registry = api + "/packages/generic/atoll/" + tag
    existing = request("GET", api + "/releases/" + tag)
    if existing is not None:
        result = json.loads(existing)
        require(result["commit"]["id"] == sha, "release belongs to a different commit")
    notes = (base / "plan/RELEASE_NOTES.md").read_text().strip()
    require(notes, "empty release notes")
    files, reference = distribute(base, tag, registry, api)
    links = [
        dict(
            name=name,
            url=registry + "/" + name,
            link_type="package",
            direct_asset_path="/" + name,
        )
        for name in files
    ]
    if existing is None:
        description = f"""**Developer preview for test data.** This build supports fixed peer sets and transactions within one placement group. PostgreSQL compatibility is partial. Storage and API formats may change.

[Try three peers]({ORIGIN}/-/blob/{tag}/docs/quickstart.md) · [Install and verify]({ORIGIN}/-/blob/{tag}/docs/install.md) · [Compatibility]({ORIGIN}/-/blob/{tag}/docs/compatibility.md)

The Linux amd64 archive, signed APT and RPM packages and non-root container use the same tested executable. Verify the keys and detached signature before using the checksums. The attached clients cover Rust, Go, TypeScript and Python.

`{reference}`

[GitLab CI]({os.environ["CI_PIPELINE_URL"]}) tested commit `{sha}`.

{notes}
"""
        payload = dict(
            name="Atoll " + tag + " · Developer preview",
            tag_name=tag,
            tag_message="Atoll developer preview " + tag,
            ref=sha,
            description=description,
            assets=dict(links=links),
        )
        check_refs(branch, sha, tag)
        result = json.loads(
            request("POST", api + "/releases", json.dumps(payload).encode())
        )
    require(
        result["tag_name"] == tag and result["commit"]["id"] == sha,
        "published commit mismatch",
    )
    found = {(r["name"], r["url"]) for r in result["assets"]["links"]}
    require(
        all((item["name"], item["url"]) in found for item in links),
        "missing release links",
    )
    dump(
        base / "plan/published.json",
        dict(commit=sha, tag=tag, image=reference, files=files),
    )
    print(f"Verified {tag} at {sha} with {len(files)} release assets")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=BASE)
    parser.add_argument("command", choices=["prepare", "publish"])
    args = parser.parse_args()
    root = args.base.resolve()
    if args.command == "prepare":
        prepare(root / "plan")
    else:
        publish(root)

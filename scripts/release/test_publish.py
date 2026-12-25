"""Exercise real release tools in a private Git repository, with no network writes."""

import gzip
import io
import json
import os
import shutil
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import candidate
import distribution
import packages
import publish
import release
import sdks
import signing


class SourceArchives(unittest.TestCase):
    def test_safe_source_members(self):
        for name, kind in [
            ("src/lib.rs", tarfile.REGTYPE),
            ("../escape", tarfile.REGTYPE),
            ("/unexpected", tarfile.REGTYPE),
            ("link", tarfile.SYMTYPE),
            ("hardlink", tarfile.LNKTYPE),
        ]:
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                archive = io.BytesIO()
                member = tarfile.TarInfo(name)
                member.type = kind
                member.size = 1
                with tarfile.open(fileobj=archive, mode="w") as output:
                    output.addfile(member, io.BytesIO(b"x"))
                archive.seek(0)
                with tarfile.open(fileobj=archive) as source:
                    if name == "src/lib.rs":
                        candidate.unpack_source(source, Path(tmp))
                        self.assertEqual((Path(tmp) / name).read_bytes(), b"x")
                    else:
                        with self.assertRaisesRegex(ValueError, "invalid source"):
                            candidate.unpack_source(source, Path(tmp))


class Planning(unittest.TestCase):
    def test_preview_and_go_tag(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.dict(os.environ, {"ATOLL_RELEASE": ""}),
        ):
            root = Path(tmp)
            out = root / ".dev/plan"
            for name in (".svu.yml", ".chglog.yml"):
                shutil.copyfile(release.ROOT / name, root / name)
            (root / ".gitignore").write_text(".dev/\n")

            def git(*args):
                return release.run(
                    "git",
                    "-c",
                    "user.name=Release Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "tag.gpgsign=false",
                    *args,
                )

            def change(suffix, message):
                (root / "Cargo.toml").write_text(
                    '[workspace.package]\nversion = "0.1.0-preview.' + suffix + '"\n'
                )
                git("add", ".")
                git("commit", "--allow-empty", "-qm", message)

            with (
                patch.object(release, "ROOT", root),
                patch.object(publish, "ROOT", root),
                patch.object(candidate, "ROOT", root),
            ):
                git("init", "-q", "-b", "main")
                change("1", "feat: ship three peers")
                first = publish.prepare(out)
                self.assertTrue(first["eligible"])
                self.assertEqual(first["tag"], "v0.1.0-preview.1")
                self.assertIn(
                    "ship three peers", (out / "RELEASE_NOTES.md").read_text()
                )
                self.assertEqual(git("tag"), "")
                for tag in [first["tag"], "clients/go/" + first["tag"]]:
                    git("tag", "-a", tag, "-m", "developer preview")
                self.assertTrue(publish.prepare(out)["eligible"])
                change("1", "docs: explain the row rule")
                self.assertFalse(publish.prepare(out)["eligible"])
                change("3", "fix: test skipped version")
                self.assertFalse(publish.prepare(out)["eligible"])
                change("2", "feat: resume clients")
                self.assertTrue(publish.prepare(out)["eligible"])
                self.assertIn("resume clients", (out / "RELEASE_NOTES.md").read_text())
                self.assertNotIn(
                    "ship three peers", (out / "RELEASE_NOTES.md").read_text()
                )
                self.assertIn("ship three peers", (out / "CHANGELOG.md").read_text())
                self.assertEqual(git("status", "--porcelain"), "")
                with (
                    patch.dict(os.environ, {"ATOLL_RELEASE": "v0.1.0"}),
                    self.assertRaises(ValueError),
                ):
                    publish.prepare(out)

    def test_numbered_previews_only(self):
        for version in [
            "0.1.0",
            "v1.2.3",
            "0.1.0-preview.0",
            "0.1.0-preview.01",
            "0.1.0-preview.1/a",
        ]:
            for func in [packages.coordinates, sdks.names]:
                with self.assertRaises(ValueError):
                    func(version)
        self.assertEqual(packages.coordinates("1.2.3-preview.11")[1], "0.preview.11")
        self.assertIn("1.2.3a11", sdks.names("1.2.3-preview.11")["python"])

    def test_refuse_trial_and_changed_sdk(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "candidate").mkdir()
            meta = dict(trial=True, version="0.1.0-preview.1")
            candidate.dump(root / "candidate/provenance.json", meta)
            with self.assertRaisesRegex(ValueError, "trial"):
                candidate.verify(root, release=True)
            for sdk, name in sdks.names(meta["version"]).items():
                folder = root / "sdks" / sdk
                folder.mkdir(parents=True)
                if sdk == "python":
                    with zipfile.ZipFile(folder / name, "x") as wheel:
                        for filename in (
                            "atoll/__init__.py",
                            "atoll/py.typed",
                            "atoll.dist-info/RECORD",
                        ):
                            wheel.writestr(filename, b"")
                    sdks.normalize_wheel(folder / name, 1700000000)
                else:
                    (folder / name).write_bytes(gzip.compress(sdk.encode()))
                candidate.dump(
                    folder / "checks.json",
                    dict(
                        subject=meta, name=name, sha256=candidate.digest(folder / name)
                    ),
                )
            sdks.copy_verified(root, root, meta)
            self.assertEqual(
                len(json.loads((root / "clients.json").read_text())["clients"]), 4
            )
            (root / "sdks/go" / sdks.names(meta["version"])["go"]).write_text("changed")
            with self.assertRaisesRegex(ValueError, "go"):
                sdks.copy_verified(root, root, meta)


class Publication(unittest.TestCase):
    def test_crash_evidence_binds_to_the_binary_and_all_voters(self):
        data = dict(
            mode="insert",
            peers=3,
            shards=1,
            sha256="a" * 64,
            commits=8,
            acknowledged_rows=8,
            transactions_per_request=4,
            requests=2,
            replicas=[
                dict(peer=n, rows=8, rows_written=8, commits=8) for n in range(1, 4)
            ],
            verified_after_sigkill={"1": dict(revision=8, rows=8, sha256="b" * 64)},
        )
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "traffic.json"
            path.write_text(json.dumps(data))
            distribution.verify_traffic(path, data["sha256"])
            with self.assertRaises(ValueError):
                distribution.verify_traffic(path, "c" * 64)
            data["replicas"][0]["rows"] = 7
            path.write_text(json.dumps(data))
            with self.assertRaises(ValueError):
                distribution.verify_traffic(path, data["sha256"])

    def test_only_release_environment(self):
        env = dict(
            GITLAB_CI="true",
            CI_COMMIT_BRANCH="main",
            CI_DEFAULT_BRANCH="main",
            CI_PIPELINE_SOURCE="api",
            CI_COMMIT_REF_PROTECTED="true",
            CI_ENVIRONMENT_NAME="release",
            CI_PROJECT_ID="101",
            CI_PROJECT_PATH=publish.PROJECT,
            CI_PROJECT_URL=publish.ORIGIN,
            CI_REGISTRY_IMAGE=publish.IMAGE,
            CI_REGISTRY="registry.gitlab.com",
        )
        self.assertTrue(publish.protected_branch(env))
        for key in env:
            self.assertFalse(publish.protected_branch({**env, key: "different"}), key)
        self.assertFalse(
            publish.protected_branch({**env, "CI_COMMIT_TAG": "v0.1.0-preview.1"})
        )
        with patch.dict(os.environ, {}, clear=True), self.assertRaises(ValueError):
            publish.publish(Path("/unused"))
        with (
            patch.dict(os.environ, {next(iter(signing.VARIABLES)): "dummy"}),
            self.assertRaises(ValueError),
        ):
            with signing.signing_keys(rehearsal=True):
                self.fail("real release variables reached rehearsal")

    def test_remote_head_and_tag(self):
        with patch.object(publish, "run", return_value="old refs/heads/main"):
            with self.assertRaisesRegex(ValueError, "superseded"):
                publish.check_refs("main", "new", "v1")
        with patch.object(
            publish,
            "run",
            return_value="current refs/heads/main\nobj refs/tags/v1\nother refs/tags/v1^{}",
        ):
            with self.assertRaisesRegex(ValueError, "different"):
                publish.check_refs("main", "current", "v1")
        with patch.object(
            publish,
            "run",
            return_value="current refs/heads/main\nobj refs/tags/v1\ncurrent refs/tags/v1^{}",
        ):
            publish.check_refs("main", "current", "v1")

    def test_partial_upload_is_verified_and_not_overwritten(self):
        store = {"registry/b": b"conflict"}

        def request(method, url, data=None):
            if method == "GET":
                return store.get(url)
            self.assertEqual(method, "PUT")
            self.assertNotIn(url, store)
            store[url] = data

        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(publish, "request", side_effect=request),
        ):
            files = [Path(tmp) / name for name in ("a", "b")]
            for p in files:
                p.write_text(p.name)
            with self.assertRaisesRegex(ValueError, "different bytes"):
                publish.upload("registry", files)
            self.assertEqual(list(store), ["registry/b"])
            store["registry/b"] = b"b"
            publish.upload("registry", files)
            publish.upload("registry", files)
            self.assertEqual(store, {"registry/a": b"a", "registry/b": b"b"})

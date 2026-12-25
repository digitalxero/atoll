"""Fail closed on missing, duplicate or unexpected public assets."""

import gzip
import io
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import packages
import sdks
import verify_release


class DownloadTests(unittest.TestCase):
    version = "0.1.0-preview.1"

    def test_go_package_uses_commit_time_and_regular_modes(self):
        def tree(timestamp):
            archive = io.BytesIO()
            with tarfile.open(fileobj=archive, mode="w") as source:
                item = tarfile.TarInfo("go.mod")
                item.mode = 0o666
                item.size = 6
                item.mtime = timestamp
                source.addfile(item, io.BytesIO(b"module"))
            return archive.getvalue()

        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "go.tar.gz"
            meta = {"epoch": 1700000000, "commit": "abc"}
            builds = []
            for timestamp in [1, 2]:
                with patch(
                    "sdks.subprocess.check_output", return_value=tree(timestamp)
                ):
                    sdks.go_sources(sample, "go", meta)
                builds.append(sample.read_bytes())
            self.assertEqual(*builds)
            with tarfile.open(sample) as package:
                [member] = package.getmembers()
                self.assertEqual(member.name, "go/go.mod")
                self.assertEqual(member.mode, 0o644)
                self.assertEqual(member.mtime, meta["epoch"])
                self.assertEqual(package.extractfile(member).read(), b"module")

    def test_wheel_normalization_preserves_payload_across_umasks(self):
        files = {
            "atoll/__init__.py": b"import sys",
            "atoll/py.typed": b"",
            "atoll.dist-info/RECORD": b"test",
        }
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "client.whl"
            builds = []
            for mode in [0o100666, 0o100664]:
                with zipfile.ZipFile(sample, "w") as z:
                    for name, body in files.items():
                        item = zipfile.ZipInfo(name)
                        item.external_attr = mode << 16
                        z.writestr(item, body)
                with self.assertRaisesRegex(ValueError, "permissions"):
                    sdks.verify_wheel(sample)
                sdks.normalize_wheel(sample, 1700000000)
                sdks.verify_wheel(sample)
                with zipfile.ZipFile(sample) as z:
                    self.assertEqual({n: z.read(n) for n in z.namelist()}, files)
                builds.append(sample.read_bytes())
            self.assertEqual(*builds)
            with zipfile.ZipFile(sample, "a") as z:
                z.writestr("../escape", "bad")
            with self.assertRaisesRegex(ValueError, "path"):
                sdks.normalize_wheel(sample, 1700000000)

    def test_sdk_archives_are_single_complete_gzip_streams(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "client.crate"
            packed = gzip.compress(b"client package")
            path.write_bytes(packed)
            sdks.verify_archive(path)
            for altered in [
                packed[:-3],
                packed + b"stale",
                packed * 2,
                b"",
                b"invalid",
            ]:
                path.write_bytes(altered)
                with self.assertRaises(ValueError):
                    sdks.verify_archive(path)

    def test_manifest_requires_an_exact_set_of_unique_names(self):
        files = [
            f"atoll-{self.version}-linux-amd64.tar.gz",
            "atoll.asc",
            "cosign.pub",
            "checks.json",
            "clients.json",
            "image.json",
            "provenance.json",
            "report.json",
            "traffic.json",
            "go.cdx.json",
            "source.spdx.json",
            "source.cdx.json",
            "CHANGELOG.md",
            "changelog.yml",
            *sdks.names(self.version).values(),
            *packages.coordinates(self.version)[2].values(),
        ]
        expected = {name: "a" * 64 for name in files}
        lines = [f"{sha}  {name}\n" for name, sha in expected.items()]
        valid = "".join(lines)
        self.assertEqual(verify_release.parse_manifest(valid, self.version), expected)
        for altered in (
            valid + lines[-1],
            "".join(lines[1:]),
            valid.replace("  atoll.asc", "  ../atoll.asc"),
            valid.replace("  report.json", "  unsigned.json"),
            valid[1:],
        ):
            with self.subTest(entry=altered[:72]), self.assertRaises(ValueError):
                verify_release.parse_manifest(altered, self.version)

    def test_ambiguous_inputs_never_start_a_download(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(verify_release, "fetch") as fetch,
        ):
            output = Path(tmp)
            for folder, tag in [
                (output, "v" + self.version),
                (output / "new", "latest"),
                (output / "new", "v0.1.0-preview.1/elsewhere"),
                (output / "new", "v0.1.0"),
            ]:
                with self.subTest(tag=tag), self.assertRaises(ValueError):
                    verify_release.download(folder, tag)
            fetch.assert_not_called()

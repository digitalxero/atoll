"""Fail closed on missing, duplicate or unexpected public assets."""

import gzip
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import packages
import sdks
import verify_release


class DownloadTests(unittest.TestCase):
    version = "0.1.0-preview.1"

    def test_sdk_archives_are_single_complete_gzip_streams(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "client.crate"
            packed = gzip.compress(b"client package")
            path.write_bytes(packed)
            sdks.verify_archive(path)
            for altered in [packed[:-3], packed + b"stale", packed * 2, b"", b"invalid"]:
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

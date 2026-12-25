#!/usr/bin/env python3
"""Run the source and test dependency gates. Never upload code to a scanner."""

import json

# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
import os
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = Path(os.environ.get("ATOLL_REPORT_DIR", ROOT / ".dev/security")).resolve()
ENV = {
    **os.environ,
    "GOWORK": "off",
    "SYFT_CHECK_FOR_APP_UPDATE": "false",
    "GOTOOLCHAIN": "go1.27.5",
    "TRIVY_DISABLE_VEX_NOTICE": "true",
}
FINDINGS = {}


def run(*args, cwd=ROOT, ok=(0,), stdout=None, env=ENV):
    result = subprocess.run(args, cwd=cwd, env=env, stdout=stdout)
    if result.returncode not in ok:
        raise RuntimeError(f"{args[0]} exited {result.returncode}")
    return result.returncode


def report(file):
    return json.loads((OUTPUT / file).read_text())


def add(tool, issue, severity, where, description):
    FINDINGS[tool, issue, where] = dict(
        scanner=tool,
        id=issue,
        severity=severity.upper(),
        location=where,
        description=description,
    )


def files():
    # Use the same relative paths in GitLab and locally. Avoid scanning
    # downloaded tools, temporary peers, local credentials or build output.
    listing = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=ROOT,
    )
    for path in listing.split(b"\0"):
        if path:
            rel = Path(os.fsdecode(path))
            if (ROOT / rel).is_file() and not (ROOT / rel).is_symlink():
                yield rel


def secrets(cwd, scope):
    name = f"gitleaks-{scope}.json"
    args = [
        "gitleaks",
        scope,
        "--no-banner",
        "--redact",
        "--report-format",
        "json",
        "--report-path",
        OUTPUT / name,
    ]
    if scope == "git":
        args.append("--log-opts=HEAD")
    code = run(*args, ".", cwd=cwd, ok=(0, 1))
    data = report(name)
    if code and not data:
        raise RuntimeError(f"{scope} scan failed without a report")
    for leak in data:
        where = f"{leak['File']}:{leak['StartLine']}"
        add(
            "gitleaks",
            leak["RuleID"],
            "CRITICAL",
            where,
            "Review redacted finding and rotate if necessary",
        )


def inventory(source):
    run(
        "trivy",
        "fs",
        "--include-dev-deps",
        "--scanners",
        "vuln",
        "--format",
        "json",
        "--output",
        OUTPUT / "trivy.json",
        ".",
        cwd=source,
    )
    results = report("trivy.json")["Results"]
    if not {
        "Cargo.lock",
        "clients/go/go.mod",
        "tests/pgx/go.mod",
        "tests/node-pg/package-lock.json",
        "web/package-lock.json",
        "clients/typescript/package-lock.json",
    }.issubset({r["Target"] for r in results}):
        raise RuntimeError("missing Rust, JavaScript or Go dependency coverage")
    for row in results:
        for item in row.get("Vulnerabilities", []):
            add(
                "trivy",
                item["VulnerabilityID"],
                item["Severity"],
                f"{row['Target']} {item['PkgName']}@{item['InstalledVersion']}",
                item.get("Title", "dependency finding"),
            )
    run(
        "syft",
        "dir:.",
        "--source-name",
        "atoll-source",
        "-o",
        f"spdx-json={OUTPUT / 'source.spdx.json'}",
        "-o",
        f"cyclonedx-json={OUTPUT / 'source.cdx.json'}",
        cwd=source,
    )
    for file, key in [
        ("source.spdx.json", "packages"),
        ("source.cdx.json", "components"),
    ]:
        names = {p["name"] for p in report(file)[key]}
        if not {"rmqtt-raft-core", "protobuf", "tokio"} <= names:
            raise RuntimeError(f"incomplete Rust inventory in {file}")
        print(f"{file} contains {len(report(file)[key])} entries")


def go(work):
    run("go", "test", "-mod=readonly", "./...", cwd=work)
    run("go", "mod", "verify", cwd=work)
    run(
        "cyclonedx-gomod",
        "mod",
        "-test",
        "-std",
        "-json",
        "-output",
        OUTPUT / "go.cdx.json",
        cwd=work,
    )
    with (OUTPUT / "govulncheck.json").open("wb") as out:
        run("govulncheck", "-test", "-json", "./...", cwd=work, stdout=out)
    # govulncheck JSON is a stream. A successful exit can still include
    # reachable findings. Classify those conservatively as release blockers.
    data = (OUTPUT / "govulncheck.json").read_text().strip()
    decoder = json.JSONDecoder()
    config = False
    descriptions = {}
    while data:
        row, end = decoder.raw_decode(data)
        data = data[end:].lstrip()
        config |= "config" in row
        if "osv" in row:
            osv = row["osv"]
            descriptions[osv["id"]] = osv.get("summary", "reachable vulnerability")
        if "finding" in row:
            finding = row["finding"]
            frame = finding["trace"][0]
            if frame.get("function"):
                add(
                    "govulncheck",
                    finding["osv"],
                    "HIGH",
                    frame["module"] + "@" + frame["version"],
                    descriptions.get(finding["osv"], "reachable vulnerability"),
                )
    if not config:
        raise RuntimeError("missing govulncheck configuration")
    code = run(
        "gosec",
        "-tests",
        "-fmt",
        "json",
        "-out",
        OUTPUT / "gosec.json",
        "./...",
        cwd=work,
        ok=(0, 1),
    )
    results = report("gosec.json")
    if results.get("Golang errors") or results["Stats"]["files"] < len(
        list(work.glob("*.go"))
    ):
        raise RuntimeError("incomplete gosec coverage")
    if code and not results.get("Issues"):
        raise RuntimeError("gosec failed without reporting findings")
    for issue in results.get("Issues") or []:
        add(
            "gosec",
            issue["rule_id"],
            issue["severity"],
            f"clients/go/{Path(issue['file']).name}:{issue['line']}",
            issue["details"],
        )


def main():
    OUTPUT.mkdir(parents=True, exist_ok=True)
    # A failed dependency download must never leave a previous PASS in place.
    (OUTPUT / "report.json").unlink(missing_ok=True)
    if (
        subprocess.check_output(
            ["git", "rev-parse", "--is-shallow-repository"], cwd=ROOT
        ).strip()
        != b"false"
    ):
        raise RuntimeError("full Git history is required for the release scan")
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp)
        for rel in files():
            (source / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / rel, source / rel)
        secrets(source, "dir")
        secrets(ROOT, "git")
        inventory(source)
    go(ROOT / "clients/go")
    totals = Counter(row["severity"] for row in FINDINGS.values())
    failed = bool(totals["CRITICAL"] + totals["HIGH"])
    result = "FAIL" if failed else "PASS"
    summary = dict(
        gate=result,
        commit=subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
        ).strip(),
        totals=dict(totals),
        findings=list(FINDINGS.values()),
        scanners=["gitleaks", "trivy", "govulncheck", "gosec"],
    )
    (OUTPUT / "report.json").write_text(
        json.dumps(summary, indent=2, sort_keys=True) + "\n"
    )
    print(f"GATE: {result} {dict(totals)}")
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()

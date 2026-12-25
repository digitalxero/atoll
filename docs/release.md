# Build and verify a preview

Atoll adapts the MIT-licensed [Rustty Rabbit release process](https://gitlab.com/digitalxero/rustty-rabbit/-/blob/69fec646313d52207ebd4e3b432e55b6d4c04399/.repo-policy/RELEASING.md) by Dj Gilcrease. The release scripts use the same pattern for version planning, reproducible packages, isolated signing, registry verification and GitLab Pages. Atoll ships one static Linux amd64 executable across the tarball, DEB, RPM and non-root container.

## Develop locally

Use a full Git clone, Task v3, Rust 1.93.1 with Clippy and rustfmt, CMake, a C toolchain, Go 1.27.5, Node 24, npm, Python 3.11+ with venv, a JDK 17+ and psql. The pinned Linux test tools target x86-64. Chromium needs its usual system libraries. Set `CHROME_PATH` to an existing Chromium executable if desired.

```sh
task setup
task check
task build
```

`task test` runs the Rust workspace. `task integration` exercises real peer processes, driver and client traffic, failure, recovery, credentials, telemetry and the live console. `task web:check` builds the Pages directory and checks the browser sandbox. `task console` rebuilds the checked-in console before a Rust rebuild. `task design:check` is the original offline branding study.

## Prepare the release

Use Conventional Commit subjects and merge request titles. Merge with a successful pipeline and a linear squash history. Update the preview version in the Rust workspace, lockfile and clients together. Python uses the matching PEP 440 alpha number.

```sh
git fetch --tags origin
task release:tools
task release:plan
task security
```

The plan uses svu 3.4.1 and chglog 0.7.4 with full history. The first preview is `v0.1.0-preview.1`. Later previews on that line increment the suffix. Changelog generation replays the preview tags in an ordinary temporary clone. Generated notes and the version plan remain in pipeline artifacts. These commands cannot publish.

## What CI checks

1. Rust format, Clippy and workspace tests run separately from the static candidate build. CI verifies the console bundle against its sources, builds the guides and exercises both browser interfaces.
2. The candidate comes from a clean Git archive with a pinned compiler image, locked dependencies and a musl target. Driver checks and the three-peer crash benchmark run against that executable. Six peers test overlapping placement rules and concurrent writes to the same key. Five concurrent writers drive 16 subscriptions with filtered delivery, retries on another peer and replay after a crash. Each of the four SDK packages must work in a fresh consumer project. Go archives and Python wheels use the source commit time and fixed permissions.
3. Gitleaks scans source and Git history. Trivy, gosec and govulncheck supply security findings. The gate fails for high or critical findings. Inventory artifacts include SPDX and CycloneDX. No scanner provides proof of vulnerability absence.
4. nFPM 2.49.2 builds each unsigned package twice and compares bytes. The native revision `0.preview.1` sorts below a future revision `1`. The scratch image runs as `10001:10001`. The image builder checks the layer, executable digest and configuration.
5. Rehearsal uses disposable keys and a local registry. It verifies DEB origin signatures, RPM signatures, signed APT and DNF metadata, OCI digest signing and retries. Debian 12 and Rocky 9 jobs install both individual packages and signed repositories, write and reopen data, take a backup and verify preservation after removal.
6. The protected release job rechecks the branch tip, commit, candidate receipts, version and public keys before signing. It uploads assets to the GitLab package registry and checks their contents. Crane pushes the image by digest. Cosign signs and verifies it before the version tag is applied. The GitLab release links the signed manifest, archives, clients, checks and software inventories.

For local image checks, prepare a candidate and OCI directory with the [CI commands](../.gitlab-ci.yml). Pull `docker.io/library/python:3.13-slim` with rootless Podman for the network probe, or set `ATOLL_PROBE` to a local Python image. Then run `task release:containers`. The tests exercise persistent restarts, three separate network namespaces, ingress restrictions, quorum recovery and placement on disk.

## Publish deliberately

Only an explicit web or API pipeline on protected `main` with `ATOLL_RELEASE` equal to the eligible preview tag can run the publisher. Required key variables are protected and scoped to the `release` environment. The job uses GitLab job credentials for the release, registry and repository uploads. An ordinary commit or merge request cannot publish a preview. The [maintainer checklist](../.repo-policy/RELEASING.md) lists the variables and verification steps.

The preview channel has its own APT and DNF location. There is no stable channel or floating latest image tag. Pages deploys the tested site after successful release. Verify [anonymous downloads, signatures and installation](./install.md) again after publication. If interrupted, retry the original job against the same commit and artifacts. A conflicting tag, digest or file requires investigation.

For later documentation and measured results, run a protected main pipeline with only `ATOLL_SITE_RELEASE` set to the existing preview tag. The site check requires a matching version and verifies that the tag is an ancestor. This does not run the release job.

## Check public downloads

From a trusted checkout with the release tag and public keys, install curl, GnuPG and gpgv. Confirm the key fingerprint in the [installation guide](./install.md). Use an empty destination path.

```sh
git fetch --tags origin
task release:verify -- v0.1.0-preview.1 --output .dev/download
```

The verifier uses anonymous HTTPS requests. It checks the release commit, detached signature, complete set of linked assets, individual checksums, toolchain, client and test reports, recovery data and unpacked executable. It places the verified server under `.dev/download/candidate/atoll`. Verify the registry image separately using Cosign as shown in the installation guide.

To exercise the four installed packages, use the matching clean release checkout with development tools installed. Run

```sh
python3 scripts/release/sdks.py --base .dev/download \
  --downloaded .dev/download/packages python go rust typescript
```

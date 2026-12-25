# Install the preview

Atoll v0.1.0-preview.1 targets Linux x86-64. Use test data. The server, command-line client and Reef console are in one executable. Start with the archive for a local cluster, an OS package for systemd, or the non-root container for an isolated trial.

## Verify the release

Start with Bash, curl, GnuPG, gpgv and a working system CA trust store. On minimal Debian or Ubuntu systems, install `ca-certificates` from the OS repository first. Leave HTTPS certificate verification enabled.

Use an empty directory. The OpenPGP fingerprint is `31DE 459E CF5B 7833 6149 5159 6E92 9A05 F612 2697`. Check it against an independent copy of the [release key](../deploy/keys/atoll.asc) before trusting it. These commands stop on errors, pin the public key bytes, verify the signature and check each named file against the signed manifest.

```sh
set -euo pipefail
release=https://gitlab.com/digitalxero/atoll/-/releases/v0.1.0-preview.1/downloads
fetch() { curl --proto '=https' --proto-redir '=https' -fsSL "$release/$1" -o "$1"; }
fetch atoll.asc
echo '763d743c6a007710b875cb81831ab6f5fd4e42c03b5a977ef8db9f255b8c644c  atoll.asc' | sha256sum -c -
gpg --dearmor -o ./atoll.gpg atoll.asc
fetch SHA256SUMS
fetch SHA256SUMS.asc
gpgv --keyring "$PWD/atoll.gpg" SHA256SUMS.asc SHA256SUMS
verified() {
  local line
  line=$(awk -v file="$1" '$2==file {print}' SHA256SUMS)
  test -n "$line"
  fetch "$1"
  printf '%s\n' "$line" | sha256sum -c -
}
verified provenance.json
```

## Unpack the archive

In that same shell, run

```sh
verified atoll-0.1.0-preview.1-linux-amd64.tar.gz
tar -xzf atoll-0.1.0-preview.1-linux-amd64.tar.gz
export PATH="$PWD/atoll-0.1.0-preview.1-linux-amd64/bin:$PATH"
atoll --version
```

Continue with [three peers](./quickstart.md). To start one peer instead, use `atoll run --dir ./data`. Its client home is `./data/node-1`.

## Debian and Ubuntu

Use the verified `atoll.asc` from above. The key is scoped to the Atoll preview repository. We tested installs from this repository on Debian 12, Debian 13 and Ubuntu 24.04.

```sh
repo=https://gitlab.com/api/v4/projects/90730365/packages/generic/atoll-linux-preview/1
sudo install -m 0644 atoll.asc /usr/share/keyrings/atoll.asc
echo "deb [arch=amd64 signed-by=/usr/share/keyrings/atoll.asc] $repo/apt preview main" |
  sudo tee /etc/apt/sources.list.d/atoll.list
sudo apt-get update
sudo apt-get install atoll=0.1.0-0.preview.1
```

For an individual package, use `verified atoll_0.1.0-0.preview.1_amd64.deb` followed by `sudo apt-get install ./atoll_0.1.0-0.preview.1_amd64.deb`.

## Rocky Linux and compatible RPM systems

The install checks use Rocky Linux 9. Verify the key as above. Keep both signature checks enabled.

```sh
repo=https://gitlab.com/api/v4/projects/90730365/packages/generic/atoll-linux-preview/1
sudo install -m 0644 atoll.asc /etc/pki/rpm-gpg/ATOLL
sudo tee /etc/yum.repos.d/atoll.repo <<REPO
[atoll-preview]
name=Atoll preview
baseurl=$repo/rpm
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/ATOLL
REPO
sudo dnf install atoll-0.1.0-0.preview.1
```

For an individual package, use `verified atoll-0.1.0-0.preview.1.x86_64.rpm`, import the verified key with `sudo rpm --import atoll.asc` and check `rpm -Kv atoll-0.1.0-0.preview.1.x86_64.rpm` before installing.

## Start the packaged service

The packages leave the service stopped on first install. The default unit initializes one peer on loopback in an empty `/var/lib/atoll`. To join a multi-peer deployment, follow [operations](./operations.md) **before starting the unit**.

```sh
sudo systemctl enable --now atoll
sudo -u atoll atoll --home /var/lib/atoll/node-1 status
sudo journalctl -u atoll -n 20
```

The service account, database and secrets remain on disk after package removal. Treat the data directory as confidential.

## Docker or Podman

Install Cosign 3 and jq. Use the signed `provenance.json` from the first step. The image stays pinned to a digest. Preview signatures use a dedicated key with no public transparency log entry. The verification command skips only that log check.

```sh
verified cosign.pub
echo '702d8a5b12343e16d9affb8f52b491686f27e5c5c56ca5fbd51b22eb2cea1541  cosign.pub' | sha256sum -c -
image="registry.gitlab.com/digitalxero/atoll@$(jq -er .container provenance.json)"
cosign verify --key ./cosign.pub --insecure-ignore-tlog=true "$image"
docker run -d --name atoll --read-only --cap-drop=ALL \
  -p 127.0.0.1:7432:7432 -p 127.0.0.1:7443:7443 \
  -v atoll-data:/var/lib/atoll "$image"
docker exec atoll atoll --home /var/lib/atoll/node-1 status
docker cp atoll:/var/lib/atoll/node-1/ca.pem ./atoll-ca.pem
```

The container runs as UID and GID 10001 and contains no shell. It listens on its container interfaces. Keep the container network private. A named volume preserves the database on restart. Use `docker exec atoll atoll --home /var/lib/atoll/node-1 credential reader` in a private terminal to sign in at `https://127.0.0.1:7443/` after trusting `atoll-ca.pem` in a dedicated browser profile.

Use only the explicit preview tag `v0.1.0-preview.1` or its verified digest. There is no `latest` tag. See [release engineering](./release.md) for the build and verification process.

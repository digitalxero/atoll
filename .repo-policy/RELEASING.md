# Atoll preview release checklist

See [release engineering](../docs/release.md) and [the pipeline](../.gitlab-ci.yml). The repository-policy helper supplies version analysis. All publication goes through `scripts/release/publish.py` in CI.

1. Fetch full history and tags. Use `task release:plan` and review the plan, notes and eligible preview tag. Align workspace and client versions. Review the protected branch tip and all CI inputs.
2. Provision separate OpenPGP and Cosign key pairs for this project. Keep encrypted backups, passwords and revocation material outside the repository. Check the public keys in `deploy/keys` against the installation guide.
3. In GitLab set protected, masked, hidden, raw variables scoped to the `release` environment. `ATOLL_GPG_KEY_B64` and `ATOLL_COSIGN_KEY_B64` hold single-line base64 of the encrypted private keys. `ATOLL_GPG_PASSWORD` and `ATOLL_COSIGN_PASSWORD` hold their respective passphrases. Never expose these in build, rehearsal, test, Pages or merge request pipelines.
4. Verify the ordinary CI pipeline. Start an explicit web or API pipeline for protected `main` with `ATOLL_RELEASE=vX.Y.Z-preview.N`. Confirm it targets the reviewed commit. No personal access token belongs in CI. Tag pipelines are disabled.
5. On interruption, retry the original job with its original artifacts. Confirm the commit, signed files, installed binary and OCI digest agree. Never move a published tag or replace mismatched bytes.
6. For Go consumers, publish the annotated nested tag `clients/go/vX.Y.Z-preview.N` on that exact release commit. Check a fresh module using the public Go proxy.
7. Verify the public site and demo, anonymous manifest and package downloads, public container signature, fresh installs by package name and the four installed client packages. Run the crash-verified benchmark against the downloaded binary. Retain the evidence with its hardware and network scope.

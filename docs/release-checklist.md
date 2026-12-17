# Release checklist

Releases are made as drafts and published by hand. The update key stays on the machine that signs; it never goes to CI
or git.

## Once, before the first update can install

- [ ] `tools/release/sign-revoked.sh` (makes the draft `revoked` release with serial 1, both lists empty)
- [ ] Publish the `revoked` release, not marked as latest. The app and the update helper refuse every update until it
      is public ([why](companion-app.md#withdrawn-updates)).

## Every installer release

- [ ] The draft `installer-vX.Y.Z` holds the three apps, `SHA256SUMS` and `installer-manifest.json`
- [ ] `tools/release/sign-sums.sh installer-vX.Y.Z`
- [ ] Try the downloaded apps, then publish

## Every system or app update

- [ ] Build and sign with `tools/release/system-update.sh` or `app-update.sh`
- [ ] The `revoked` release is published

## Withdrawing a version

- [ ] `tools/release/sign-revoked.sh --system 1.2.3 --live` (or `--app`, `--drivers`). Earlier entries are kept.

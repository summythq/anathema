# Release checklist

Releases are made as drafts and published by hand. The update key stays on the machine that signs; it never goes to CI
or git.

## Once, before the first update can install

- [ ] `tools/release/sign-revoked.sh` (makes the draft `revoked` release with serial 1, both lists empty)
- [ ] Publish the `revoked` release, not marked as latest. The app and the update helper refuse every update until it
      is public ([why](companion-app.md#withdrawn-updates)).

## Every installer release

- [ ] The version is the same everywhere (a test in `crates/anathema-flash` names the places), and `MIN_APP` in
      `installer-release.yml` is raised if older apps would write this installer wrong
- [ ] The draft `installer-vX.Y.Z` holds the three apps, `SHA256SUMS` and `installer-manifest.json`
- [ ] `tools/release/add-image.sh installer-vX.Y.Z FILE...` with both images, their `.zip` files and licence packs
      (each pack needs this checkout's `THIRD_PARTY_CRATES.txt`; the script refuses one without it)
- [ ] `tools/release/sign-sums.sh installer-vX.Y.Z` (refuses a draft with files that are not in `SHA256SUMS`)
- [ ] Try the downloaded apps, then publish

## Every system or app update

- [ ] A system update's version is higher than that of the newest installer: an installed system is named after the
      installer that made it
- [ ] Build and sign with `tools/release/system-update.sh` or `app-update.sh`
- [ ] The `revoked` release is published

## Withdrawing a version

- [ ] `tools/release/sign-revoked.sh --system 1.2.3 --live` (or `--app`, `--drivers`). Earlier entries are kept.

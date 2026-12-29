# Publishing an update of the app

Installed Anathema 0.1.0, 0.1.1 and 0.1.2 all have the same app and the same root helper, byte for byte. This is the way to reach them. The background is in [App self-update](companion-app.md#app-self-update).

You need: the update key (it stays on the machine that signs), a Mac with Xcode 27, Python 3 and OpenSSL 3. Steps 2 and 3 can run on a Linux machine.

## Once: publish the list of withdrawn updates

Nothing installs before the release `revoked` is public. Its draft is ready: signed with the right key, number 1, empty lists (checked on 2026-12-23).

    gh release edit revoked --draft=false --latest=false

`--latest=false` matters here and in step 5: without it GitHub may show this release as the newest one, and people looking for the installer land on it.

## Every app release

`0.1.3` stands for the new version. It must be higher than the last app release. Give the app inside the next installer the same version or a higher one, or fresh installations are offered an older app's update.

**1. Build on the Mac.**

    cargo build --release --locked --target aarch64-apple-darwin -p anathema-update -p anathema-driver -p anathema-flash
    VERSION=0.1.3 apps/companion/make-app.sh

**2. Translate for PCs.** Use `m27aot` and `rt` from the assets folder of the released installer image (`opt/anathema/assets`), not a fresh build. With those, this step gives exactly the files that lie on an installed 0.1.2 when it is fed the app of 0.1.2.

    A=PATH/TO/opt/anathema/assets
    WORK=$PWD/appwork DEBDIR=$PWD/appwork/deb COMPANION_APP=$PWD/apps/companion/build/Anathema.app \
      M27AOT=$A/m27aot AOT_RT_OBJS=$A/rt M27AOT_BACKEND=cranelift \
      M27_CACHE=ROOT SRC_ROOT=ROOT bash tools/m27/r273/pipeline/45-companion.sh

`ROOT` is an unpacked 27.3 (26C62) that has `System/Library/dyld/dyld_shared_cache_x86_64`. Create `DEBDIR` first. The result is `appwork/companion-aot/Anathema.app`.

**3. Pack and sign,** on the machine with the key. The notes file is what people read next to the button, so a few plain sentences.

    tools/release/app-update.sh --notes notes.txt 0.1.3 out key.pem appwork/companion-aot/Anathema.app

**4. Check.** This needs no secret key. Go on only when the last line is `this would be accepted by 0.1.0 to 0.1.2`.

    gh release download revoked --dir revoked
    tools/release/check-app-update.py out revoked

It can't tell whether the new app works. Try it once on a test PC or VM before publishing: the updater keeps the new app if it opens, even if it is broken in other ways.

**5. Publish.** Neither a draft nor a pre-release is offered.

    gh release create app-v0.1.3 --title "Anathema app 0.1.3" --notes-file notes.txt --latest=false \
      out/manifest.json out/manifest.json.sig out/Anathema.app.tar

The app shows the notes of the GitHub release, not those in the manifest, so use the same text.

**6. Check what GitHub serves,** the way the app asks for it:

    tools/release/check-app-update.py --online

**7. Look at it on an installed PC:** open Anathema, Updates, Update the app. It takes a few seconds after the download and needs no restart.

## If a release is bad

Withdraw it, then publish a fixed one with a higher version. An installed app never goes back to a lower version by itself.

    tools/release/sign-revoked.sh --app 0.1.3 --live

People who already have the bad version keep it until they install the next one.

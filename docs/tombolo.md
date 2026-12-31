# Tombolo: apps made only for Apple silicon

macOS 27 is made for Apple silicon, and some apps are too. Tombolo translates such an app on the person's own PC, from their own copy, so that it runs on Anathema. The translator is [m27aot](../tools/m27/aot), the same one that translates Apple's programs during installation. The design is in [design/arm64-app-translation.md](design/arm64-app-translation.md).

The target is Rosetta in reverse: a person opens an app and it runs, with no button and no step to know about. Stage 1 covers every program on the disk, also one that arrives later. Stage 2, after it, covers code that an app makes while it runs. Both are in the design under [The target](design/arm64-app-translation.md#the-target-rosetta-in-reverse).

Tombolo is not in any release. This page says what has been measured, and nothing else counts as working.

## How it is measured

- **Translates:** every Apple silicon program inside the app came out of m27aot, with its time and the size of the app before and after.
- **Starts:** the app's own window or menu bar item was seen.
- **Main thing:** the task in the table was done and seen in a picture. A running process alone doesn't count.
- Every app is translated and started twice: with m27aot from `main` (922644d8) and with [#552](https://github.com/summythq/anathema/pull/552) (485e20c), which changes how Swift values cross between translated and Intel code. The main thing is tried with `main`. Only MinMaxCal's was tried again with #552.
- Time is for all programs of the app with `main`, one after the other on an M1 with four threads and other work running. A PC needs its own numbers. Size is the whole app before and after; a file that also had an Intel half lost it, so an app can shrink.
- The test system was installed from `main` of December 23 (31c2ecfe), so Apple's own programs in it are a little older than the translator tested here.
- Where: macOS 27.3 (26C62) in QEMU, 4 processors, 4 GB, no Metal. A real PC can differ, above all for apps that draw with Metal.
- An app that also has an Intel half is reduced to its Apple silicon half first. Otherwise the test would run the developer's Intel code and say nothing about Tombolo.
- Apps come from their makers' own download pages, and the checksum is compared. No app and no translated output is kept in this repository.

`-` means not measured yet. "Made with" is what the makers say, and is checked when the app is unpacked.

## So far

December 26, 2026. Twenty of the 30 apps were opened, and their pictures looked at.

- **Opens its window with `main`:** 18 of 20. Writer crashes, and LocalSend shows nothing without Metal.
- **Main thing done:** 12 of 20.
- **The first ten:** 6 did it: Trimmy, AirStats, MDHero, SpeedCrunch, KeePassXC, and Writer with the fix from #550, which is now part of [#551](https://github.com/summythq/anathema/pull/551). MinMaxCal, BetterCapture and Secretive open but don't do theirs, and Brewy can't be judged without Homebrew.
- **The second ten:** 6 did it: Strata, NetNewsWire, CMTrace Open, Zen, Vicinae and Clementine. VibeTunnel's server and LocalSend's window don't start. OmniWM and OhMyShot need permissions that the test couldn't give, so they aren't judged.
- **`main` and #552 differ in one app:** NetNewsWire crashed with #552 in one of four starts, and never with `main`.

Of all 30, 29 translate. Blender's main program doesn't. Apps grow a lot: Zed from 201 MB to 1.2 GB, almost six times.

Five things that matter for more than one app:

- **Programs that arrive later.** Vicinae downloads a Node for Apple silicon when it runs, and starting it fails with "Bad CPU type in executable". Translating an app once, when it is installed, doesn't cover what it downloads itself.
- **Code made while running.** FeedFlow (Java) and Stability Matrix (.NET) can't start without it, and VSCodium, FreeTube and VibeTunnel's server (V8) only with `--jitless`. Tried on an M1 with the original programs and JIT memory refused, as m27aot refuses it. `--jitless` was tried with VSCodium's engine; the other two use the same one.
- **Pages of 16 KB (December 26).** Node 26, translated whole and run on an M1 under Rosetta with `--jitless`, stops at its start: it counts on the 16 KB pages of Apple silicon and gets 4 KB ones. VibeTunnel's server stops with the same message in macOS 27.3. VSCodium and FreeTube use the same engine, so they will probably stop there too. With 16 KB answers from a test library it gets further, to a jump target that m27aot doesn't follow. Details are in the design under "What stops V8 before that".
- **Waiting loops can hang.** The translator merges repeated reads of the same place, so a program that waits for another thread with plain reads may wait forever. Shown with a small test program with `main` and #552; not yet seen in an app.
- **Jump tables that aren't followed** are in 15 of the 30 apps. So far only Writer is known to run into one. #550 removes 23 of 247 such places, so there is at least one more cause.

## Apps for Apple silicon

| App | Version | Made with | Main thing | Translates (main / #552) | Starts (main / #552) | Main thing done (main) | What stops it | Time | Size |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Brewy | 0.27.1 | SwiftUI | lists formulae in its window | yes / yes | yes / yes | not testable | it works on Homebrew, which the test system doesn't have | 2 s | 7 to 18 MB |
| Trimmy | 0.12.1 | SwiftUI, menu bar | cleans up a copied command | yes / yes | yes / yes | **yes** | - | 2 s | 6 to 13 MB |
| AirStats | 1.7.1 | SwiftUI, menu bar | shows the processor's load | yes / yes | yes / yes | **yes** | temperature stays empty in the VM | 3 s | 8 to 17 MB |
| MinMaxCal | 1.0.0 | SwiftUI, menu bar | shows a month | yes / yes | yes / yes | no | the calendar under its menu bar icon stays empty, also with #552 | 6 s | 15 to 36 MB |
| BetterCapture | 2026.4 | SwiftUI, menu bar | records the screen | yes / yes | yes / yes | no | sharing the whole screen ends the session: WindowServer stops in Apple's own software renderer, not in translated code | 2 s | 7 to 12 MB |
| MDHero | 0.2.12 | Tauri (Rust, WebKit) | shows a Markdown file | yes / yes | yes / yes | **yes** | window is empty for about 30 s first. Its Quick Look extension crashes | 12 s | 25 to 69 MB |
| Writer | 0.9.0 | Tauri (Rust, WebKit) | writes and saves a file | yes / yes | crash / crash | **yes, with #550, now in [#551](https://github.com/summythq/anathema/pull/551)** | a jump table that isn't followed; with #550 it starts, opens, edits and saves | 9 s | 9 to 41 MB |
| SpeedCrunch | 1.2.0 | Qt | calculates | yes / yes | yes / yes | **yes** | - | 48 s | 75 to 199 MB |
| KeePassXC | 2.8.0 | Qt, Argon2 | makes, locks and opens a database | yes / yes | yes / yes | **yes** | a wrong password is refused, the right one opens the database | 65 s | 125 to 367 MB |
| Secretive | 4.1.0 | SwiftUI, background helper | opens, helper answers | yes / yes | yes / yes | no | its helper never starts: `xpcproxy` of the test system crashes each time. That program has changed on `main` since | 5 s | 109 to 90 MB |
| Strata | 0.9.1 | SwiftUI | copies a file between its panes | yes / yes | yes / yes | yes | - | 25 s | 55 to 127 MB |
| OmniWM | 0.9.6 | Swift, private window calls | tiles two windows | yes / yes | yes / yes | no | it needs Accessibility and Input Monitoring. On macOS 27 that means switching off several protections for the app, which the test didn't do. 1 jump table not followed, not met so far | 93 s | 94 to 273 MB |
| OhMyShot | 0.12.1 | SwiftUI | takes a picture of an area | yes / yes | yes / yes | no | it needs Screen Recording, and the password sheet of System Settings didn't take the typed password. 2 jump tables not followed, not met so far. OpenCL can't build its programs: the system fails to sign them | 36 s | 29 to 143 MB |
| NetNewsWire | 7.4.1 | AppKit, Share and Safari extensions | loads a feed, extension is listed | yes / yes | yes / crash | yes, its extensions are listed, not used | with #552 it crashed once while loading feeds, at `URLRequest.value(forHTTPHeaderField:)` in RSWeb. Three more starts with #552 loaded them without a crash | 9 s | 25 to 56 MB |
| VibeTunnel | 1.0.0-beta.18 | Swift, server as helper | terminal in a browser | yes / yes | yes / yes | no | its server is Node and stops at its start, because it counts on 16 KB pages ("Check failed: 0 == munmap(address, size)"). Behind that it needs JIT memory | 63 s | 115 to 258 MB |
| CMTrace Open | 1.6.4 | Tauri (Rust, WebKit) | opens a log | yes / yes | yes / yes | yes | 1 jump table not followed, not met so far | 32 s | 37 to 146 MB |
| Zen | 0.31.2 | Go (Wails, WebKit) | window and settings, filter not switched on | yes / yes | yes / yes | yes | - | 14 s | 23 to 107 MB |
| LocalSend | 1.19.1 | Flutter | finds itself on the network | yes / yes | no / no | no | runs without a window: Flutter needs Metal, which the test system doesn't have. Needs a real PC | 55 s | 155 to 293 MB |
| Vicinae | 0.31.2 | Qt | finds and starts an app | yes / yes | yes / yes | yes | extensions can't work: it downloads its own Node for Apple silicon when it runs, and nothing translates that. 3 jump tables not followed, not met so far | 2 min | 112 to 521 MB |
| Clementine | 1.4.11 | Qt, GStreamer | plays a file | yes / yes | yes / yes | yes | plays 16-bit sound. A 24-bit AIFF fails with "Internal data stream error", not known whether that is the translation. The first start took about 7 minutes. 18 jump tables not followed, not met so far | 2 min | 219 to 768 MB |
| Audacity | 4.0.2 | Qt, C++ | records silence, exports a file | yes / yes | - | - | to be seen: 2 jump tables not followed | 2 min | 133 to 502 MB |
| DJV | 3.8.0 | C++, OpenGL | shows a picture sequence | yes / yes | - | - | to be seen: 1 jump table not followed | 50 s | 91 to 291 MB |
| gopher64 | 1.2.8 | Rust, Vulkan | window and settings, no game | yes / yes | - | - | - | 2 min | 85 to 382 MB |
| Zed | 1.33.0 | Rust, Metal | edits a file (needs Metal) | yes / yes | - | - | to be seen: 54 jump tables not followed | 21 min | 201 to 1180 MB |
| VSCodium | 1.143.17232 | Electron | edits a file, terminal | yes / yes | - | - | expected to start only with `--jitless`. 45 jump tables not followed | 9 min | 600 to 1640 MB |
| FreeTube | 0.25.3 | Electron | window, settings, a search | yes / yes | - | - | expected to start only with `--jitless`. 42 jump tables not followed | 7 min | 289 to 1126 MB |
| FeedFlow | 1.22.0 | Kotlin, Java runtime | loads a feed (Java compiles at run time) | yes / yes | - | - | expected not to start: Java needs JIT memory. 1 jump table not followed | 48 s | 263 to 402 MB |
| Stability Matrix | 2.17.0 | .NET | window, settings (.NET compiles at run time) | yes / yes | - | - | expected not to start: .NET needs JIT memory | 31 s | 296 to 401 MB |
| Tauon | 15.2.0 | Python | plays a file | yes / yes | - | - | to be seen: 50 jump tables not followed | 2 min | 506 to 1166 MB |
| Blender | 5.3.1 | C++, Python | draws a cube with the processor | no / no | - | - | m27aot stops at its main program (a jump table case without a target) | 14 min | - |

## Apps with an Intel half

These should run as they are, without translation. That is a claim until it is measured here, with the app exactly as downloaded.

| App | Version | Made with | Starts | Main thing done | What stops it |
| --- | --- | --- | --- | --- | --- |
| Maccy | 2.8.0 | Swift | - | - | - |
| MarkEdit | 1.38.0 | Swift, Quick Look extension | - | - | - |
| Rectangle | 2.0.7 | Swift | - | - | - |
| Stats | 3.1.5 | Swift, helper | - | - | - |
| Alacritty | 0.17.0 | Rust | - | - | - |
| Firefox | 162.0.2 | C++, own JIT | - | - | - |

## Downloads

Sizes are of the download. The checksum is the SHA-256 that Homebrew's cask list names on December 24, 2026, for Zen the one GitHub shows.

| App | Size | File | SHA-256 |
| --- | --- | --- | --- |
| Brewy | 4.0 MB | [Brewy-0.27.1.zip](https://github.com/starhaven-io/Brewy/releases/download/0.27.1/Brewy-0.27.1.zip) | `93f151ca29210d47914d355fa7962ae8b1da4b5615c3e4a18545504c92628bcc` |
| Trimmy | 2.8 MB | [Trimmy-0.12.1.zip](https://github.com/steipete/Trimmy/releases/download/v0.12.1/Trimmy-0.12.1.zip) | `04d316524dd2f1b454e5b5291cd3f2b517ba20d621e0507cf24d26a9786d7e56` |
| AirStats | 2.5 MB | [AirStats.dmg](https://github.com/byrencheema/airstats/releases/download/v1.7.1/AirStats.dmg) | `505c75071f60674a44c5a5708e2ba00df25b2a62dfbf8ada0eea4e70bb3190de` |
| MinMaxCal | 5.8 MB | [MinMaxCal-1.0.0.zip](https://github.com/MikeMcQuaid/MinMaxCal/releases/download/1.0.0/MinMaxCal-1.0.0.zip) | `d63465cfccb97a264672a0b5ac6e136e54796ced8370f7f28382854cbf8927dd` |
| BetterCapture | 3.6 MB | [BetterCapture-2026.4-arm64.dmg](https://github.com/jsattler/BetterCapture/releases/download/v2026.4/BetterCapture-2026.4-arm64.dmg) | `6173b64653b0f2605c069f31e18e955ca9db2513ea10633b3a4d96763a9da7b1` |
| MDHero | 11.6 MB | [MDHero_0.2.12_aarch64.dmg](https://github.com/vaibhav-kakde-in/mdhero/releases/download/v0.2.12/MDHero_0.2.12_aarch64.dmg) | `7478767ea4f0e4a62e90e4005fba1ef8debdbc23edb6f9af9081bd55f9e539d5` |
| Writer | 6.2 MB | [Writer_0.9.0_aarch64.dmg](https://github.com/joelbqz/writer-computer/releases/download/v0.9.0/Writer_0.9.0_aarch64.dmg) | `32742c05a16006273d8456b8d5d636a86a4c6b611bac063c893c1cb89b3da64c` |
| SpeedCrunch | 29.2 MB | [SpeedCrunch-1.2.0-macos-arm64.dmg](https://github.com/heldercorreia/speedcrunch/releases/download/v1.2.0/SpeedCrunch-1.2.0-macos-arm64.dmg) | `63eec4217498234dd5bc240ec0c08a3359ede110e1af0afc7fc0d577921fc44c` |
| KeePassXC | 47.8 MB | [KeePassXC-2.8.0-1-arm64.dmg](https://github.com/keepassxreboot/keepassxc/releases/download/2.8.0/KeePassXC-2.8.0-1-arm64.dmg) | `85f0e75e258ef513f0fc7f5bf470cad0943b7d7e8191b2171f9898ad32e62b9c` |
| Secretive | 23.7 MB | [Secretive.zip](https://github.com/maxgoedjen/secretive/releases/download/v4.1.0/Secretive.zip) | `7e96bcb63eb9ecf5edb395e650604f007266d2ddb4bb5f05650cc3590c4c9952` |
| Strata | 21.3 MB | [Strata.dmg](https://github.com/cristipufu/strata-files/releases/download/v0.9.1/Strata.dmg) | `8b1e952b4f943423528e90cd8833d08159640f5de4e6754ce559e7abbff1679a` |
| OmniWM | 31.1 MB | [OmniWM-v0.9.6.zip](https://github.com/OmniNull/OmniWM/releases/download/v0.9.6/OmniWM-v0.9.6.zip) | `316f7ce0334c4ddf25f47506f17a60e32f52416621e9cbe86093875352e2bb25` |
| OhMyShot | 13.0 MB | [OhMyShot-0.12.1.dmg](https://github.com/MMFoundation/OhMyShot/releases/download/v0.12.1/OhMyShot-0.12.1.dmg) | `a08a9a7a0423df0a04585d110f08fe19c0bf22c031239f67604ea930031cc4b8` |
| NetNewsWire | 10.8 MB | [NetNewsWire7.4.1.zip](https://github.com/Ranchero-Software/NetNewsWire/releases/download/mac-7.4.1/NetNewsWire7.4.1.zip) | `0c5d0be27f90cdaf52668719ad3d827c60b6fe33b8eb507d4cadacdd5330e6e5` |
| VibeTunnel | 26.0 MB | [VibeTunnel-1.0.0-beta.18.dmg](https://github.com/amantus-ai/vibetunnel/releases/download/v1.0.0-beta.18/VibeTunnel-1.0.0-beta.18.dmg) | `3e42340e28c908bdc7e8ba20ee4e7f6ab3c32885832bf947e6e0935f9017b8cc` |
| CMTrace Open | 14.1 MB | [CMTrace.Open_1.6.4_aarch64.dmg](https://github.com/adamgell/cmtraceopen/releases/download/v1.6.4/CMTrace.Open_1.6.4_aarch64.dmg) | `5f7b5c07b3959bc93ae64add792ef5a654862c955853f14aa83f5bdef9d8ff4b` |
| Zen | 10.9 MB | [Zen_darwin_arm64_noselfupdate.tar.gz](https://github.com/ZenPrivacy/zen-desktop/releases/download/v0.31.2/Zen_darwin_arm64_noselfupdate.tar.gz) | `8c967c659aa0009835d81c04cbe301fe772e18bc1368fa976dab0685f4f55275` |
| LocalSend | 52.9 MB | [LocalSend-1.19.1.dmg](https://github.com/localsend/localsend/releases/download/v1.19.1/LocalSend-1.19.1.dmg) | `92e70bef9a521623de8e2575fe2f2092e72e72fa7c5482b8b4db3ce6a6649b8c` |
| Vicinae | 37.0 MB | [Vicinae.dmg](https://github.com/vicinaehq/vicinae/releases/download/v0.31.2/Vicinae.dmg) | `845c0c40ca85c0c2327ee3d7eef669c8ce4e824b24c555bb21d0f1d8f1339820` |
| Clementine | 95.8 MB | [clementine-1.4.11.dmg](https://github.com/clementine-player/Clementine/releases/download/1.4.11/clementine-1.4.11.dmg) | `60da8001688688a380263909b829e917cc78bbeffbc8091941bc7bc6e65feb10` |
| Audacity | 50.0 MB | [audacity-macOS-4.0.2-arm64.dmg](https://github.com/audacity/audacity/releases/download/Audacity-4.0.2/audacity-macOS-4.0.2-arm64.dmg) | `fd462da6204cbf9758b44c7ce1c29d5fe5cab4f31ba308d33c125f1b170401c3` |
| DJV | 51.2 MB | [DJV-3.8.0-macOS-arm64.dmg](https://github.com/grizzlypeak3d/DJV/releases/download/3.8.0/DJV-3.8.0-macOS-arm64.dmg) | `784aff06c94821c113de851366909a32681a678a8b55201e45c76fb827f78b11` |
| gopher64 | 35.9 MB | [gopher64-macos-aarch64.zip](https://github.com/gopher64/gopher64/releases/download/v1.2.8/gopher64-macos-aarch64.zip) | `af2b57baf957b0fdd50c3f6ad4719f09e62f218060a35ddeb54af51852431668` |
| Zed | 96.1 MB | [Zed-aarch64.dmg](https://github.com/zed-industries/zed/releases/download/v1.33.0/Zed-aarch64.dmg) | `5d80497d046a802b9b9f418a35a3ff6ff31ccb691bcbba4328a8f0168e626938` |
| VSCodium | 208.2 MB | [VSCodium-darwin-arm64-1.143.17232.zip](https://github.com/VSCodium/vscodium/releases/download/1.143.17232/VSCodium-darwin-arm64-1.143.17232.zip) | `ade8f5e0ebf47e5ea9e2478844f150c68e43def192b6f8be05d0329d25ec0917` |
| FreeTube | 118.9 MB | [freetube-0.25.3-beta-mac-arm64.dmg](https://github.com/FreeTubeApp/FreeTube/releases/download/v0.25.3-beta/freetube-0.25.3-beta-mac-arm64.dmg) | `2b445d64f5e56a873debea50c785cd41400bdabc387f0d67fc7be745b2b9146e` |
| FeedFlow | 183.6 MB | [FeedFlow-1.22.0.dmg](https://github.com/prof18/feed-flow/releases/download/1.22.0-all/FeedFlow-1.22.0.dmg) | `251f80682ab3ec8632ccef5d0a896948bf2244f653231fc9c8b4392796f635c3` |
| Stability Matrix | 110.3 MB | [StabilityMatrix-macos-arm64.dmg](https://github.com/LykosAI/StabilityMatrix/releases/download/v2.17.0/StabilityMatrix-macos-arm64.dmg) | `3301b7efae60ac96ccf51600f016a03a1e6ebc0843e2aea7f66b66d70d188565` |
| Tauon | 145.1 MB | [Tauon.dmg](https://github.com/Taiko2k/Tauon/releases/download/v15.2.0/Tauon.dmg) | `a7b49066eee0f7c6ad66f45f43d354609416fd4f5e065c68c108413ce4cf9192` |
| Blender | 359.9 MB | [blender-5.3.1-macos-arm64.dmg](https://download.blender.org/release/Blender5.3/blender-5.3.1-macos-arm64.dmg) | `06033f8b57a87dc29cd93ad0046cb9b8aabfdcc7f03414bf31d652670da7288f` |
| Maccy | 5.3 MB | [Maccy.app.zip](https://github.com/p0deje/Maccy/releases/download/2.8.0/Maccy.app.zip) | `e684e1ce0c60d7cffd3a2b182dc37bd7e88c29967a64a431a2c71be65b1d27e0` |
| MarkEdit | 5.0 MB | [MarkEdit-1.38.0.dmg](https://github.com/MarkEdit-app/MarkEdit/releases/download/v1.38.0/MarkEdit-1.38.0.dmg) | `71719c97dcc4e8642721e74c84004918f76d4b1b318bb97638006cca47c81ada` |
| Rectangle | 5.5 MB | [Rectangle2.0.7.dmg](https://github.com/rxhanson/Rectangle/releases/download/v2.0.7/Rectangle2.0.7.dmg) | `b01cbc6308cbaa9130c80dd51e326abe404eda78e1485c5f090167270173827a` |
| Stats | 8.9 MB | [Stats.dmg](https://github.com/exelban/stats/releases/download/v3.1.5/Stats.dmg) | `b4fb5f7a64ecb3e990d7b3158eb274acd113f0644c81babbb596b3a371cd6990` |
| Alacritty | 6.1 MB | [Alacritty-v0.17.0.dmg](https://github.com/alacritty/alacritty/releases/download/v0.17.0/Alacritty-v0.17.0.dmg) | `ad8d7de35fb38e43184776cac6dfee05ca325caa0b6639a06a55e54e4b026620` |
| Firefox | 168.8 MB | [Firefox 162.0.2.dmg](https://download-installer.cdn.mozilla.net/pub/firefox/releases/162.0.2/mac/en-US/Firefox%20162.0.2.dmg) | `ee89a010cdb8febbc9883fa48b690f5c301971a0ea40050920242a50bacb62e6` |

# HANDOFF: Spotlight, `say`, Siri (branch claude/spotlight-say-26a982)

Merged into the no-tahoe session. This branch already contains a merge of `claude/no-tahoe-550e55` (as of d8f36c7).
No code changes beyond that merge. No fix is done. No background jobs or VMs are left running.

## Verified (offline only)

- Spotlight panel owner: 27.3 uses `Siri AI.app` (`com.apple.campo`) when feature flag `IntelligenceFlow/Campo` is on,
  and classic `CoreServices/Spotlight.app` (`com.apple.Spotlight`) when it is off. See the two plists in
  `/System/Library/LaunchAgents`.
- In the current root `Siri AI.app`'s executable is dropped (arm64e only) and `Spotlight.app` is a Tahoe stand-in.
- `dasd`, `ospredictiond` and the speech plugins (`SiriAUSP`, `MauiAUSP`, `MacinTalkAUSP` under
  `/System/iOSSupport/System/Library/ExtensionKit/Extensions`, `AUSpeechSynthesis.component`) are 27.3's own universal
  x86_64 binaries. They need no m27aot. `/usr/bin/say` is a Tahoe stand-in.
- `com.apple.OSIntelligence.charging` is served by `ospredictiond` (`com.apple.ospredictiond.plist`).

## Built, untested

m27aot builds with no traps: `Spotlight`, `Siri AI`, `say`, `dasd` (dasd is not needed, see above).
They are in `/private/tmp/claude-501/s/434463738985/scratchpad/aot/` (may be cleaned; each rebuilds in seconds).

Test harness on `debian-lan`, `/mnt/MediaLibrary/m27pipe/spot/`:
- `payload.tar`: `new/Spotlight.x86`, `new/say.x86`, `new/Siri AI.app` (x86), both launchd plists, `dagent.sh`, `xw2`.
- `up.sh TAG` boots `fresh2/probe-wake/pw.qcow2` with `snapshot=on` and my own diag disk (`p0.sh` starts the agent).
- `dcmd.sh ID SECS < script`, `shot.sh NAME`, `key.sh KEY...`, `t1.sh` (first state probe).
- `pw.qcow2` lacks the pipeline's daemon fixes.

The one boot (TAG `s1`) was stopped before the guest agent came up. No guest evidence was collected.

## Next steps

1. `./up.sh s2`, wait for `p0 started` in `diag.img`, run `./dcmd.sh t1 120 < t1.sh`.
2. In the guest, from `/var/tmp/pl/new`: install `Siri AI.app` into `/System/Applications`, bootstrap
   `com.apple.campo.plist`, send `./key.sh meta_l-spc`, `./shot.sh`. Check `/var/tmp/xws.log` for crashes.
3. If campo needs the disabled intelligence stack: set `IntelligenceFlow` `Campo` off in
   `/Library/Preferences/FeatureFlags/Domain` (as `guest/apply.sh` does for `MenuBar.plist`), install the 27.3
   `Spotlight` build, reboot or bootstrap `com.apple.Spotlight`.
4. Add the chosen targets and `usr/bin/say` to `tools/m27/r273/pipeline/aot_targets.txt` (and to step 40's inputs).
5. `say`: find why `ospredictiond` never checks in (`launchctl print system/com.apple.ospredictiond`, `sample`).
   Then the AUSP "invalid sandbox or container: error 22"; compare with fix273y (libxpc `sandbox_check` trap).
6. Siri: not scoped. Open question is how much of `campo` depends on `modelmanagerd` (disabled) and the ANE or GPU.

## Open bugs

- Spotlight has no UI; `corespotlightd` crashes (earlier `csfix` dylib in
  `/private/tmp/claude-501/s/927399064145/scratchpad/daemons/csfix/`, not in the pipeline).
- `say` writes silence (dasd waits on `ospredictiond`; AUSP error 22).

Evidence for both: `tools/m27/r273/README.md` (open issues) and the earlier session's scripts in
`/private/tmp/claude-501/s/927399064145/scratchpad/daemons/`.

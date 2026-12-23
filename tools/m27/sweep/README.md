# macOS sweep for Anathema installs

Boots a qcow2 overlay on an installed disk in QEMU on the KVM host and goes through macOS. The disk is never written.
Needs on the host: qemu with KVM, OVMF, python3, ffmpeg (contact sheets only). The install folder holds `target.raw` and `password`.

Copy these files to the work folder on the host, then there:

    export SWEEP_DIR=<new folder> SWEEP_INSTALL=<install folder>   # SWEEP_USER=ada
    python3 vm.py start && python3 vm.py login      # 4 cores, 8 GB; refuses if any qemu is already running
    # open Terminal in the guest (Spotlight), then:  python3 vm.py setup   (turns ssh on, in the overlay only)
    python3 idle.py            # 10 minutes idle: CPU per process, new crashes      -> idle.json
    python3 sweep.py           # every app; --redo NAME to repeat one                -> apps.jsonl, shots/app-*
    python3 settings.py        # every Settings pane                                 -> settings.jsonl, shots/set-*
    python3 actions.py all     # one real action per main app                        -> shots/act-*
    python3 system.py all      # menus, Spotlight, Dock, drag, lock, log out         -> shots/sys-*
    python3 causes.py          # group all crash reports                             -> causes.json, crashes/
    python3 vm.py stop

From the laptop: `SWEEP_HOST=<host> SWEEP_DIR=<folder> ./s.sh "shot NAME" "click X Y" ...` and `./sheet.sh OUT.png NAME...`.

Watch out:
- Turn the screen saver off before a long run (`vm.py ush "defaults -currentHost write com.apple.screensaver idleTime -int 0"`);
  on beta1 it never comes back.
- Only one QMP client at a time: `vm.py shot` hangs while another script runs.
- `screencapture` over ssh raises a Screen Recording prompt that then covers later shots: change `preview` in actions.py
  to copy a png in instead before the next round.
- A script passed to `s.sh` in quotes expands `$` on the host: put shell scripts in a file and send them with `vm.sh(open(f).read())`.
- Verdicts are not automatic. Look at the pictures.

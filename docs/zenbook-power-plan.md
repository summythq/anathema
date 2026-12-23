# Zenbook S 16 (UM5606WA): sleep, wake, battery, brightness

Sources: the firmware's own AML (`26C62-step40-evidence/seagate-esp-files/firmware-acpi`, decompiled and run with
`acpiexec`), the native boot logs of the Seagate stick (`seagate-esp-files-*/kernel-prev.log`), and the kexts on
`agent/zenbook-26c62`. Nothing here has run on the laptop yet except what the logs show.

## What the native logs already show

| Part | State on the real machine |
| --- | --- |
| Embedded controller | `AnathemaEC: ports 0x62/0x66, address space handler 0x0`. The address space works. |
| Battery | Works: `AnathemaBattery: 96%, 7898/8211 mAh, on battery` (and 77%, 88%, 78% on AC in other boots). |
| Lid | `AnathemaLid: lid open` once, through polling of `_LID` (a read of an AMD GPIO pin, `RPIN`). |
| Backlight | `AnathemaBacklight: 50 levels, now 1024/1024`: no `_BQC`, so the start value was the maximum. |
| Sleep | `AnathemaACPI: no sleep, no S3 on this machine`. |
| ACPI start-up | `\_SB.ALIB` aborts with `AE_AML_NO_RETURN_VALUE`, from `EC0._INI` at start and again from `AC0._PSR`. The platform nubs appear about 20 s in, and `AnathemaI2CHID` gave up waiting after 10 s. |

## Findings from the tables

1. **S3 is hidden, not absent.** The DSDT has `_S0`, `_S4`, `_S5` and `Name (XS3, Package {0x03, 0, 0, 0})`, the S3
   package under another name (Modern Standby firmware). `_PTS` and `_WAK` still handle `Arg0 == 3`
   (`EC0S`, TPM, `MPTS`, `SPTS`, `NPTS`, `NAPE`). The loader only looked for `_S3_`, so macOS was told there is no
   sleep. Whether this board *wakes* from S3 with that BIOS is unknown until tried.
2. **The embedded controller's events never reach the firmware's `_Qxx` methods.** Everything the EC announces goes through
   `_Q0E/_Q0F` (brightness keys, `Notify(LCD, 0x87/0x86)`), `_Q80` (lid, `Notify(LID, 0x80)`), `_QA0` (AC adapter,
   `Notify(AC0, 0x80)` then the battery), `_QA1/_QA3/_QA5` (battery), `_QB0` (thermal). `AnathemaPlatform` said so in
   its header: "nothing runs yet". Polling covered battery (10 s) and lid (1 s).
3. **`_BCM` does not move the panel.** `LCD._BCM` calls `AFN7`, which only sets a request flag and does
   `Notify(VGA, 0x81)` for the GPU's driver when the ATIF notification mask has bit 0x80. The panel (SDC41AF, OLED) is
   the GPU's to drive (eDP over AUX in all likelihood; `edp_backlight.h` has the values). `AnathemaBacklight` already
   keeps the slider and answers the brightness keys, but until a display driver reads the slider the screen does not
   change.
4. **`ALIB` returns nothing where its caller stores a result.** `Store (ALIB-call, Local)` with no `Return` in the called
   path: strict ACPICA aborts, Windows' interpreter does not. Reproduced with `acpiexec` on the real tables:
   `AC0._PSR` and `EC0._INI` fail strict, both return with interpreter slack.
5. **No S0ix helper on macOS.** `AMDI000A` (`UPEP`, the LPS0/Modern Standby device) exists; macOS has no use for it.

## What is in the branch `agent/zenbook-power` (local, nothing pushed)

* `AnathemaPlatform/ec_query.h` + `test_ec_query.cpp`: the EC protocol (read, write, query) moved out of the kext into a
  header with a model of the controller behind it. Tests: slow controller, stuck controller (0.1 s then give up), muted
  controller, several queued events, a query answered 0, event arriving during a read.
* `AnathemaEC` now looks at SCI_EVT every 100 ms on ASUS firmware (DSDT OEM ID `_ASUS_`; on any other laptop only with `anec_query=<ms>`, 0 turns it off; `anec_trace=1` logs every event) and
  runs the `_Qxx` the controller names, up to 16 in a row. It logs the first 32 events and keeps
  `AnathemaECQueries` and `AnathemaECLastQuery` in the registry. A GPE/GPIO-driven SCI would be quicker; the polling
  works whatever the ECDT says, which the logs do not show.
* `AnathemaACPIPlatform`: `anacpislack=1` turns on ACPICA's interpreter slack (off by default, because it lets `_INI` code
  run that has never run on this machine).
* `anathema-xboot`: `\anathema\xs3` restores `\_S3_` from the hidden `XS3` package as a new SSDT behind a new XSDT
  (`aml_hidden_s3`, `build_s3_ssdt`). Without the file nothing changes. Tests include the real Zenbook DSDT
  (`ANATHEMA_ZENBOOK_ACPI=<dir>`), and the generated table evaluates as `{3, 0, 0, 0}` next to the real tables in acpiexec.
* `AnathemaPlatform/edp_backlight.h` + test: slider position to eDP DPCD value (gamma 2.2 curve, 8 or 16 bit sinks, an
  OLED may go to 0), and the AUX write sequences. Not wired to hardware.
* `AnathemaASUSWMI` (PNP0C14, `_UID ATK`, `asus_wmi.h` + test): ASUS's Fn key queue. `WMNB (0, "INIT", 20 bytes)` turns
  the queue on, `_WED (0xFF)` hands out codes after every `Notify (ATKD, 0xFF)`. The keyboard backlight keys (0xC4, 0xC5,
  0xC7) move the backlight through `DEVS 0x00050021` (levels 0..3, same semantics as the DSDT's `SLKB`/`GLKB`); the first 32
  codes of a boot are logged (all with `anasus_trace=1`). Checked against the real AML in acpiexec: `INIT`, `DSTS` and
  `DEVS` return, `IANE` then `_WED` hands the code out, and `WMNB` needs the full 20-byte buffer.
* `AnathemaBacklight` publishes `AnathemaBrightnessSlider` and says in `AnathemaBacklightActuator` that only the display
  driver moves the panel.

## Hardware steps, in order, all needing a typed go for the stick

1. Stick with `anec_trace=1`: press the lid, plug and unplug AC, press the brightness keys. Expect `event 0x80/0xa0/0x0e/0x0f`
   lines and `AnathemaLid`, battery and HID brightness-key effects. If `ec_query` times out, `AnathemaEC: query timed out`
   shows the status byte.
2. Same with `anacpislack=1`: does `AC0._PSR` answer, and does start-up get shorter or longer (the start-up line in the log).
3. `\anathema\xs3` with the loader's `S3` node: close the lid. This is the risky one: the board may not come back. Keep
   `anlid_sleep=0` for the first try and use a command (`pmset sleepnow`) with the power button as the way out.
4. Read DPCD 0x700-0x723 over the display engine's AUX (needs the GPU thread's register access) and decide PWM versus AUX.

## Not done, and who owns it

* The panel brightness actuator (the display driver, GPU thread). `edp_backlight.h` is for it.
* S0ix/Modern Standby: out of scope, macOS has no such sleep.
* USB-C power-delivery state and the charge limit in `_QA2` (`PDST`): later, after step 1 tells which events arrive.

## Shut Down boots twice (ihall stick log)

After Shut Down the machine reset into the loader, which found no shutdown mark (HDR_HALT) and booted macOS again; the
second Shut Down powered off. The kernel log of that run reached `vfs_unmountall(system) end` and `done` (the kernel's own
shutdown work finished, `IOServicePH::systemHalt` ran), yet no reset hook ran, so the reset came between `done` and the
`_halt_all_cpus` hook (or the hook's byte was lost). The loader also reported `_vfs_unmountall` (symbol not found) and
`_PE_halt_restart` (first instructions cannot be moved) as unhookable; those two checkpoints are gone. `_reboot_kernel`
"not reached" is not proof: a reset without wbinvd loses unflushed checkpoint counters.

Fix: `AnathemaACPIPlatform` maps the loader's log area (physical 0x600_0000, magic `ANXLOG01`) at start, and when IOKit
announces a power off (`systemWillShutdown(kIOMessageSystemWillPowerOff)`, and again in `haltRestart` for
`kPEHaltCPU`) it sets HDR_HALT (+0x11) and runs wbinvd. The loader then powers off on the next start as before. A restart
never sets it. Where the loader left the area off the magic is missing and nothing is written. `anahalt=0` turns it off.
Untested on hardware: needs a stick write (typed go), a Shut Down, and the log lines `shutdown mark ready` at start and
`shutdown marked (...)` before the reset; the next start should print `previous run was a shutdown ... powering off`.

## Function keys (F1..F9, F7, camera)

How each key reaches the OS on the UM5606WA (from the DSDT, and the EC and ATK codes in the native boot logs), and what is
sent on. `hotkeys.h` has the tables, `test_hotkeys.cpp` tests them and the HID report bytes. Boot-arg `anahotkeys=0` turns
the new behaviour off (F7 then types Win+P as before).

| key | firmware | to macOS |
|---|---|---|
| F1 mute, F2 volume down, F3 volume up | EC queries 0x13/0x14/0x15; their AML makes the EC inject PS/2 E0 20 / E0 2E / E0 30 (Windows 8 and later; `MSOS` says that for any unknown OS) | AnathemaPS2 turns the scancodes into the consumer keys (already did). If the OS check ever says older, the same keys arrive as ATK 0x32/0x31/0x30 and are sent as the same consumer keys |
| F5 / F6 brightness | EC queries 0x0E / 0x0F, `Notify (LCD, 0x87/0x86)` | AnathemaBacklight presses brightness down/up (consumer 0x70/0x6F) and moves `_BCM`; the panel itself needs the display driver (eDP AUX) |
| F7 | EC query 0x11: types LeftWin+P | `_Q11` is not run (macOS would see Cmd+P); F17 is sent as the AirPlay key |
| F9 microphone | EC query 0x78, ATK 0x7C | F18 |
| camera | ATK 0x82 (Linux's code; no `_Qxx` on this machine queues it, so unconfirmed) | F19 |
| media keys | ATK 0x40/0x41/0x43/0x45 | previous, next, stop, play/pause |

macOS has no keys for microphone, camera or AirPlay: F17, F18 and F19 are what to bind in Shortcuts, or what a small helper
turns into muting the microphone or switching the camera. Nothing here mutes or switches anything by itself. A hot-keys HID
device ("Laptop Hot Keys", one for all producers) is created by whichever of the backlight, the EC or ASUS WMI needs it
first. Untested on hardware: with `anec_trace=1 anasus_trace=1` the log names the event of every key pressed.
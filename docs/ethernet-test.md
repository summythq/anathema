# Testing the wired network on your PC

For anyone with a Realtek 2.5 or 5 gigabit port (RTL8125, RTL8126, Killer E3000). Our driver, AnathemaRGE, has run
on one real board, an RTL8125B at 1 Gbit: about 31 MB without an error, by aiyan's side's reading of the report. **2.5 Gbit
on a real link and every other chip have only run emulated or not at all**, and your result decides whether we may say it
works.
The same steps help for any other wired card.

## Trying a new driver on an installed system

You don't have to reinstall. The driver sits in one file on the boot partition (the kernel collection, `xkc.bin`), and
Anathema's loader can use another one **for a single start**. If that start hangs or crashes, hold the power button: the
next start is back on the old file by itself. macOS and your files are not touched.

The new collection holds Apple's own drivers next to ours, so we can't send it to you: `tools/m27/kext/try-driver.sh`
makes it on your PC, in macOS, without a network. You need a USB drive with our test kit on it (this script, a small
program and our drivers) and, in the same folder, Apple's
[Kernel Debug Kit](https://github.com/dortania/KdkSupportPkg/releases/download/26C60/Kernel_Debug_Kit_27.3_build_26C60.dmg)
(1.2 GB), downloaded on any computer.

| In Terminal, `sudo sh /Volumes/YOURDRIVE/anathema-driver-test/try-driver.sh` and then | |
| --- | --- |
| nothing | gets the new driver ready for the next start, and only that one |
| `report` | writes `report.txt` onto the USB drive: your card, its chip revision, driver, address and speed |
| `keep` | after a start where it worked: use it from now on |
| `undo` | go back to the old one |

On another computer with internet, `anathema-core collection --out DIR --installed-xkc XKC` makes the same file from a copy of
your PC's own `anathema/xkc.bin`; put it next to the script and `anathema-core` as `xkc-try.bin`, and the Kernel Debug Kit isn't needed.

If the driver set was made for another version of Anathema, and your system uses drivers that it lacks, the script says so and
changes nothing.

A driver you kept stays until something replaces `xkc.bin`: a system update or a new installation brings its own drivers.
If your network is gone after one, try the driver again with a kit made for that version. `undo` notices that case and leaves
the update's file alone. Changing which system starts first doesn't touch it.

## The test

You need a cable to a router, and about ten minutes. Open Terminal in macOS and paste each line.

1. **Which driver took the card.** Do this within a minute of logging in: the kernel's message buffer is small, and the
   driver's first lines drop out of it soon after the desktop appears.

   ```sh
   sudo dmesg | grep -E "AnathemaRGE|rl::" | head -40
   ioreg -r -c AnathemaRGE -l -w0 | grep -E "IOModel|IOLinkSpeed|IOLinkStatus|AnathemaRGE state|BSD Name"
   ```

   The second line works at any time. Good: `"IOModel" = "RTL8125B"` and `"IOLinkSpeed" = 2500000000` (your speed depends
   on the router). `BSD Name` is the port's name: use it instead of `en0` below if it is another one, for example because a
   USB network adapter was there first. No output from it means our driver isn't in your build or left the card alone. No lines from `dmesg`
   mean nothing by themselves.

2. **Address and speed**

   ```sh
   ifconfig en0 | grep -E "ether|inet |media|status"; ping -c 20 1.1.1.1 | tail -2; networkQuality
   ```

3. **Pull the cable for ten seconds and put it back.** The network should be back within about ten seconds.

   ```sh
   sudo dmesg | grep AnathemaRGE | tail -5
   ```

4. **Load.** Download something large (a few GB) and keep using the PC. Then:

   ```sh
   netstat -I en0 -b | head -2; sudo dmesg | grep -E "watchdog|no MSI|polling" | tail
   ```

5. **Sleep and wake**, if your PC sleeps: wait a minute after waking it, then repeat step 2.

**Send us** the text of steps 1 to 5, your board's name, and whether the port works in Windows or Linux. If en0 is missing,
send this too:

```sh
ioreg -l -w0 -r -c IOPCIDevice | grep -E '"(vendor-id|device-id|revision-id|subsystem-id|IOName)"'; kextstat | grep -iE "rge|EthernetRL"
```

The output holds your card's MAC address (`ether ...`, and in the driver's own line). Replace its last six digits if you
post it in public.

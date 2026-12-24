# Troubleshooting

Find what your screen shows. In each list, try the first thing first.

These pages are about the Anathema installer 0.1.2 (beta 1). The website has the same answers with pictures: [anathema.summyt.net/help](https://anathema.summyt.net/help/).

- [Making the USB drive](#making-the-usb-drive)
- [While you install](#while-you-install)
- [While macOS starts](#while-macos-starts)
- [Which system starts](#which-system-starts)
- [At the login window](#at-the-login-window)
- [On the desktop](#on-the-desktop)
- [Apps, files and settings](#apps-files-and-settings)
- [Still stuck](#still-stuck)

## Making the USB drive

### Your computer warns you about the app

The apps are not signed with an Apple or Microsoft certificate yet. Only do this for files you downloaded from the [release page](https://github.com/summythq/anathema/releases).

- **Mac:** try to open the app once and close the warning. Then open System Settings, go to Privacy & Security, scroll down and click "Open Anyway". If your Mac asks about files on a removable volume, choose Allow.
- **Windows:** unzip the whole folder first, then open `Anathema.exe`. In the blue "Windows protected your PC" window, click "More info", then "Run anyway".
- **Linux:** unpack the archive and open `anathema-installer`. It needs GTK 4.14 or newer.

### The app reports an error

1. Unplug other USB drives, so only the one you want to erase is left.
2. Try again. Assume the USB drive has been erased.
3. Try another USB drive or another port.
4. Still there? Send us the words on the screen.

## While you install

### A button you need is below the edge of the screen

This happens on very small screens (640 by 480). Nothing has been erased yet. Press Escape to go back and connect a larger screen.

### A drive is not offered

SD cards, Thunderbolt drives, storage built into the PC and drives that work together (RAID) are not offered. A USB drive is offered only if it is completely empty. A drive that was cleared only with a partition tool is refused. Wipe it properly, or choose another drive.

### The download stopped

The installer waits and goes on by itself when the internet is back. It gives up after ten minutes without an answer. What was downloaded is kept.

### The macOS on the USB drive is damaged and there is no internet

The drive or space you chose has been erased at this point. Connect an Ethernet cable or a phone with USB tethering and try again, or make the USB drive again.

## While macOS starts

### It stops at a line with "PCI configuration" or "kdp_core"

1. Wait 2 minutes. The first start can sit still that long after "kdp_core". Don't turn the PC off.
2. Still on the same line after 3 minutes? Turn Resize BAR off in the BIOS. It is also called Re-Size BAR or Smart Access Memory.
3. Still there? Turn off Above 4G Decoding too.
4. Unplug all screens except one.
5. Still there? Send us a photo of the screen and the names of your board and graphics card.

### The PC restarts by itself

1. Unplug all screens except one, then try again.
2. Try once more. A crash during start has happened on a real PC where the next start was fine.
3. Still restarting? Tell us what the screen said last. A phone video helps.

PCs with 12th to 14th generation Intel processors, or with low-power Pentium, Celeron and Atom ones, most likely stop while macOS starts.

## Which system starts

How this works is explained in [the start menu](start-menu.md).

### The PC starts Anathema, not your other system

Your other system is still there.

1. To start it now, open the boot menu while the PC starts and choose Windows Boot Manager, or your other system's drive. The key is usually F12, F11, F9, F8 or Esc.
2. To make it start first again, make a new USB drive with the 0.1.2 app and start your PC from it. Go on until "Choose a drive". At the drive with macOS, click "Change which system starts first…". Choose your other system and click "Change". This erases nothing.
3. Or put your other system first in the boot order in the BIOS.

If your other system isn't listed, don't erase or reinstall anything. Ask us on Discord.

### The PC starts your other system, not macOS

That is what happens unless you chose macOS first.

1. Restart and open the boot menu while the PC starts.
2. Choose "Anathema".
3. Choose "macOS" before the five seconds are over. Pressing any key stops the countdown.

If you chose macOS first and the other system starts all the same, change the drive order in the BIOS.

| Maker of the PC or board | Press while it starts |
| --- | --- |
| HP | Esc, then F9 |
| Dell, Lenovo, Gigabyte, Acer | F12 |
| MSI, ASRock | F11 |
| ASUS | F8 (Esc on laptops) |
| Intel | F10 |

If "Anathema" is not listed, use "boot from file" in the BIOS and choose `\EFI\Anathema\BOOTX64.EFI` on the "Anathema EFI" partition.

### The start menu waits and does not count down

It asks instead of guessing. Choose your system.

- **"This PC does not restart into the other system by itself."** Choose the entry that ends in "started from here", or use the PC's boot menu. You also see this after eight starts in a row within a few minutes, for example during Windows updates. Then nothing is wrong. With Windows and BitLocker, "started from here" may ask for your recovery key.
- **A drive could not be read, or holds an older kind of system.** Start that system from the PC's boot menu.
- **Your other system was not found.** Take other USB drives out, then look for it in the PC's boot menu.
- Some systems start only from a drive's standard start-up file and have no entry of their own. With such a system the menu waits at each start, unless you chose macOS first.

## At the login window

### The keyboard or mouse does nothing

Keyboards and touchpads built into laptops don't work in macOS yet.

1. Plug in a USB keyboard and mouse.
2. Only have a USB mouse? macOS has an on-screen keyboard, called the Accessibility Keyboard. Nobody has confirmed yet that it works here.

### The screen turned black

macOS locks after 20 minutes without use. Press Return or click. The login window hides again after about 30 seconds.

## On the desktop

### The desktop is plain white

Restart. That sometimes helps. The same goes if part of the wallpaper is black or the Dock is missing.

### The menu bar is missing

Click any app in the Dock.

### Safari offers "Adaptive Dark Mode"

Choose "Not Now". On a PC without a graphics driver the picture freezes if you try it. The normal dark mode works.

Already frozen? Hold the power button to turn the PC off. Start it again, then press "Turn Off" in the bar at the top of Safari.

### The screen stays black after the screen saver

Restart the PC. Keep the black screen saver on a PC without a graphics driver.

### A black bar stays on the desktop

This can happen after a notification. Open a window over it, or restart.

### Widgets or a click on the clock show nothing

Widgets don't show up yet on a PC without a graphics driver.

### Animations are slow

Graphics are not accelerated on most PCs. Only one screen works on PCs without a graphics driver.

### You unplugged a USB keyboard or mouse

Save your work before you do. With a test build this once ended the session on one PC.

## Apps, files and settings

### A .dmg doesn't open: error 150

Disk images don't open yet, and there is no way round it. Most apps from the internet can't be installed the usual way. The App Store doesn't install apps either.

### A .zip doesn't open

Open Terminal and type this, with your file's name in place of `name`:

```sh
ditto -xk ~/Downloads/name.zip ~/Downloads/name
```

The files land in a new folder in Downloads.

### System Settings refuses your password

Your password is right. System Settings refuses it wherever it asks for an administrator. The login window and Terminal accept it.

### The time is wrong

Open Terminal and type this, with your own time zone in place of `America/New_York`:

```sh
sudo systemsetup -settimezone America/New_York
```

Then type your password. Nothing shows while you type it. It also prints "Error:-99", which you can ignore.

### There is no network

1. Use an Ethernet cable. Built-in Wi-Fi doesn't work in macOS yet.
2. No network with a cable either? Ethernet chips from Realtek for 2.5 Gbit (RTL8125) don't work in this version. A driver already works on one real PC and comes in a later version.

### There is no sound

Sound has been confirmed on only a few PCs so far. The installer may say that sound won't work, and it can work all the same.

### Some apps close as soon as you open them

Screenshots don't work yet, and some of Apple's apps close at once, for example Weather, Books, Clock and Shortcuts. Some of Apple's app extensions may still not work. Extensions of apps you add yourself don't work yet.

### "About This Mac" shows an unknown chip

That is expected. Nothing is wrong.

### Spotlight is slow

It is slow the first time you use it.

## Stay safe while you use this beta

- **Privacy permissions do not protect you yet. Only run software you trust.** A program can give itself access to the microphone, camera, screen, keystrokes, other apps, all your files, Contacts, Calendar and Photos without asking you. Apps are not kept apart from each other or from your files. Don't use this beta for anything private.
- With Windows on the PC, save your BitLocker recovery key before you turn Secure Boot off.
- A later version may need a fresh install, which erases this one. Keep copies of your files somewhere else.

## Still stuck

Ask in [Discord](https://discord.gg/ZSQxYC8RT7), in `#hardware-support`. Send a photo of the screen, how far it got, and the names of your motherboard, processor and graphics card. Don't post pictures that show serial numbers.

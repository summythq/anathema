# System Settings, page by page

What a person sees on each page, and whether they can do what the page is for. Keep it up to date: change a row when you change a page, and replace its picture (the settings window only, half size).

Source of every row below: QEMU/KVM, 4 cores, std VGA (no GPU), no Apple account, the beta1 build 61c68a2f (2026-12-22). Each page was opened by its link and photographed. Nothing was pressed. "works" means the page draws its content, not that its switches were tried. Not yet checked again on main, and not tried on a real PC.

On every page: the small symbols in the sidebar and in lists are plain coloured squares. They are drawn through Metal, and this machine has no Metal device (likely cause, not proven here).

| Page | State | What you see | Can you do what it is for | Picture |
|---|---|---|---|---|
| WLAN (Wi-Fi) | works | Switch off, two choices, Advanced. | Not on this machine: it has no Wi-Fi card. | [picture](system-settings/wi-fi.png) |
| Bluetooth | wrong | Only a switch that cannot be turned on. No word about why. | No. A fix is on destinal's branch agent/bluetooth-off-answer. | [picture](system-settings/bluetooth.png) |
| Network | works | Ethernet connected, firewall off. | Opens. Nothing pressed yet. | [picture](system-settings/network.png) |
| VPN | works | The same list as Network. | Opens. Nothing pressed yet. | [picture](system-settings/vpn.png) |
| Energy | works | Two switches. | Opens. Nothing pressed yet. | [picture](system-settings/powerpreferences.png) |
| General | works | The list of General pages. | Yes. | [picture](system-settings/generalsettings.png) |
| General, About | wrong | The processor is a speed with no name. "About This Mac" says "Chip 3.19 GHz Unknown". Serial number is "Unavailable". | No: it does not say which processor this is. Fix waiting in pull request 507. | [picture](system-settings/aboutextension.png) |
| General, Software Update | works | "macOS updates come with Anathema. Open the Anathema app to check for updates." | Yes. macOS updates are off on purpose, and the switches for automatic updates stay off. | [picture](system-settings/softwareupdatesettingsextension.png) |
| General, Storage | doesn't do what it says | A bar, then "Loading items..." that was still there after 20 seconds. | No: it does not show what takes the space. | [picture](system-settings/storage.png) |
| General, AppleCare & Warranty | works | Asks you to sign in. | Needs an account. | [picture](system-settings/coveragesettings.png) |
| General, AirDrop & Continuity | works | Switches for AirDrop and Handoff. | Opens. Needs hardware and an account. | [picture](system-settings/airdrophandoffextension.png) |
| General, Date & Time | works | Time, source and time zone. | Opens. Nothing pressed yet. | [picture](system-settings/dateandtime-extension.png) |
| General, Language & Region | works | Languages, region and formats. | Opens. Nothing pressed yet. | [picture](system-settings/localization.png) |
| General, Login Items | works | Lists of what opens at login and in the background. | Opens. Nothing pressed yet. | [picture](system-settings/loginitems.png) |
| General, Sharing | wrong | Full list on the second try. Blank on the first, with four crashed extensions. | Partly. Nothing pressed yet. | [picture](system-settings/sharing.png) |
| General, Startup Disk | works | The one system disk. | Opens. Restart not pressed. | [picture](system-settings/startupdisk.png) |
| General, Time Machine | works | Add Backup Disk. | Needs a second disk. Not tested. | [picture](system-settings/timemachinesettings.png) |
| General, Transfer or Reset | works | Migration Assistant and Erase. | Not pressed: erasing is destructive. | [picture](system-settings/transferresetextension.png) |
| General, Device Management | works | No profiles installed. | Opens. Nothing pressed yet. | [picture](system-settings/profilessettingsext.png) |
| Accessibility | works | The list of accessibility pages. | Opens. Nothing pressed yet. | [picture](system-settings/accessibilitysettingsextension.png) |
| Appearance | works | Light, dark, glass, colours. | Opens. Nothing pressed yet. | [picture](system-settings/appearance.png) |
| Desktop & Dock | works | Dock and window choices. | Opens. Nothing pressed yet. | [picture](system-settings/desktopsettings.png) |
| Displays | works | Resolutions and colour profile. | Opens. Nothing pressed yet. | [picture](system-settings/displaysext.png) |
| Menu Bar | works | What shows in the menu bar. | Opens. Nothing pressed yet. | [picture](system-settings/controlcentersettings.png) |
| Siri | works | Turn On Siri, language, voice. Sometimes only the title. | Not pressed. A fix is on destinal's branch agent/bluetooth-off-answer. | [picture](system-settings/siripreferenceextension.png) |
| Spotlight | works | What Spotlight may show. | Opens. Nothing pressed yet. | [picture](system-settings/spotlightpreferenceextension.png) |
| Wallpaper | doesn't do what it says | A spinner where the pictures should be. The part that supplies the pictures does not answer, and their small previews are missing from the system. | No: the wallpaper cannot be changed here. | [picture](system-settings/wallpaper.png) |
| Notifications | works | Choices per app. | Opens. Nothing pressed yet. | [picture](system-settings/notificationssettings.png) |
| Sound | works | Alert sound, output and input. | Opens. Nothing pressed yet. | [picture](system-settings/sound.png) |
| Focus | works | Do Not Disturb. | Opens. Nothing pressed yet. | [picture](system-settings/focussettingsextension.png) |
| Screen Time | wrong | The title, over the page that was open before. | No. A fix is on destinal's branch agent/no-account-answer. | [picture](system-settings/screentimepreferencesextension.png) |
| Lock Screen | wrong | A blank page. It crashes because this PC has no Apple key store to ask how soon to require the password. | No. | [picture](system-settings/lockscreen.png) |
| Privacy & Security | works | What apps may access. | Opens. Nothing pressed yet. | [picture](system-settings/securityprivacyextension.png) |
| Login Password | works | Change the password. | Opens. Nothing pressed yet. | [picture](system-settings/touch-id-password.png) |
| Users & Groups | works | The accounts, Add User. | Second user not yet tried. The picture picker extension crashes. | [picture](system-settings/usersgroups.png) |
| Internet Accounts | works | Add Account. | Needs an account. | [picture](system-settings/internetaccountssettingsextension.png) |
| Apple Account | works | The sign-in form. | Needs an account. Looked after separately. | [picture](system-settings/appleidsettings.png) |
| Game Center | wrong | The title, over the page that was open before. | No. | [picture](system-settings/gamecentermacossettingsextension.png) |
| Wallet & Apple Pay | works | Cards and payment details, after up to 30 seconds. | Needs an account. | [picture](system-settings/walletsettingsextension.png) |
| Keyboard | works | Key repeat, input sources, dictation. | Opens. Nothing pressed yet. | [picture](system-settings/keyboardsettings.png) |
| Mouse | works | Speed and scrolling. | Opens. Nothing pressed yet. | [picture](system-settings/mouseextension.png) |
| Printers & Scanners | works | No printers, Add Printer. | Needs a printer. Not tested. | [picture](system-settings/printerscannersettings.png) |

## Pages a virtual machine does not have

These need a device or an account, a real Mac without one does not show them either: CDs & DVDs, ClassKit, Classroom, Family, Follow Up, Game Controllers, Headphones, Home privacy, Security Improvements, Trackpad.

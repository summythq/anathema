# Design gaps per platform

What each app must change to match `apps/shared/DESIGN.md`. Pointers are file and line at the branch tips this was
written against:

- Windows `origin/agent/installer-windows-rift` at `3f245e8` (paths under `installers/windows/`)
- macOS `origin/agent/installer-macos` at `3c2c77d` (paths under `installers/macos/Sources/`)
- Linux `origin/agent/installer-linux` at `de557ec` (paths under `installers/linux/src/`)

Each item has an id (W, M or L), the file and line, and the change. The section reference in brackets is the part of
DESIGN.md that defines the result. Items marked **(copy)** are string changes only. Do the shared items first (S).

## S. Shared work, once for everyone

- **S1** Commit the shared art (`apps/shared/art/mark.json`, `welcome.json`) and each app loads or generates from it.
  A small test per app compares its drawn grid with the JSON. [4]
- **S2** Real screenshots for Preview desktop: `desktop.png`, `lockscreen.png` (the Windows code refers to
  `desktop.png` and `lockscreen.webp`, which are not in the repository). Put them in `apps/shared/assets/` and copy
  into each app. Banner: `.github/assets/anathema-banner.png`. [6.1]
- **S3** A polkit policy file for the Linux writer, and the prompt sentence for the macOS authorisation. [9.2, 9.3]
- **S4** `apps/shared/CONTRACT.md` "Text" section still says "stick" and quotes the old erase text. Update it to the
  strings in DESIGN.md sections 6 and 7 (the contract keeps behaviour, DESIGN.md owns wording).
- **S5** One unit test per app for the contrast pairs in DESIGN.md 2.1 (macOS already has `Theme.textPairs`).

## W. Windows (WinUI 3, `installers/windows/App` and `Shared`)

Windows is the base, so it has the fewest changes. Mostly new states and the removal of developer wording.

Words and terms
- **W1 (copy)** `App/InstallerWindow.cs:17` rename `Choose a USB` to `Choose a USB drive`. [6]
- **W2 (copy)** `App/InstallerWindow.cs:22` headline `Writing the USB.` becomes `Writing the USB drive.` [6]
- **W3 (copy)** `App/Preparation.cs:220` button `Choose USB` becomes `Choose a USB drive`. [6.5]
- **W4 (copy)** `App/Preparation.cs:218` `Image verified  /  {size}` becomes `Installer ready  /  {size}`, and
  `App/Preparation.cs:276` detail `Complete` becomes `Next, choose the USB drive to write it to.` [6.5]
- **W5 (copy)** `App/Usb.cs:136` `{name} passed readback verification.` becomes the Done wording `{name} is written and
  checked.`, and `App/Usb.cs:137` follows 6.9 (`You can unplug it now. Use your PC’s boot menu...`). [6.9]
- **W6 (copy)** `App/Preparation.cs:170` replace "through standard input" with `Your password stays on this PC. It
  is never saved or logged.` [6.4]
- **W7 (copy)** `App/Preparation.cs:186` remove "kernel kit ... pinned mirror". Use the free space lines in 6.4. [6.4]
- **W8 (copy)** `Shared/Installer.cs:97-100` account problems: 4 character rule (no "control characters"), `don’t
  match`. [6.4]
- **W9 (copy)** `Shared/Installer.cs:15-17`, `20` keep labels. `Shared/Installer.cs:32` "This device is protected."
  becomes the reasons table in 7.3. Same for `Bridge/src/disks.rs:75-100`. [7.3]
- **W10 (copy)** `Shared/Bridge.cs:120` "write the stick" becomes the `admin` row in 7.1. [7.1]
- **W11 (copy)** `App/InstallerWindow.cs:36` footer `Windows  /  Beta 1` plus a second line `Version {x.y.z}`. [3]
- **W12 (copy)** `App/Welcome.cs:55` dialog title `Beta 1 limitations` becomes `What does not work yet`, and the
  fallback list at `App/Welcome.cs:48-51` becomes the merged list in 6.1. [6.1]
- **W13 (copy)** `App/InstallerWindow.cs:147` close-during-write dialog uses the 6.8 text and a `Keep writing` button.
  `App/InstallerWindow.cs:151` use the 6.5 body text. [6.5, 6.8]
- **W14 (copy)** `App/Preparation.cs:21` `Reading hardware from Windows…` becomes `Reading this PC’s hardware…` plus
  the time hint line. Same hint for `App/Preparation.cs:112` (license) and `App/Usb.cs:20` (`Looking for USB
  drives…`). [6.2, 6.3, 6.6]
- **W15 (copy)** `App/Preparation.cs:78-79` add my hardware dialog second paragraph per 6.2. `App/Usb.cs:30-31`,
  `33`, `74`, `88`, `92`, `96` intro, empty, footnote, tick, prompt and admin note per 6.6 and 6.7. [6.6, 6.7]

States that are missing
- **W16** Failure presentation: `InstallerWindow.cs:234-240` (`Retry`) shows `e.Message` as body text and
  `Shared/Installer.cs:183-186` throws raw stderr. Add the error panel (5.10) with the code table (7.1) and Details
  holding the raw text, plus `Copy details`. `Usb.cs:123-129` (write failure) likewise, with the incomplete drive
  line. [5.9, 5.10, 6.8, 7.1]
- **W17** Update banner and update flow (none exists). Implement CONTRACT.md "Installer updates" and the banner in
  5.8, placed in `InstallerWindow.cs` between the headline (line 101-106) and the panel (line 121). [5.8]
- **W18** Blocked-PC notice on the Check screen (after `Preparation.cs:44`). [6.2]
- **W19** `Details` control per part row replacing the tooltip at `Preparation.cs:95-96`. [5.9, 6.2]
- **W20** Core missing state: `Shared/Bridge.cs:18` throws and the user sees it in the Retry body. Show the welcome
  notice and disable Begin instead. [6.1]
- **W21** Internal drives tick on the drive screen. `Shared/Installer.cs:30-35` and `Bridge/src/disks.rs:77` currently
  refuse them outright. `Usb.cs` adds the tick, the `Internal` location text and the Confirm warning. Needs the
  writer to accept `--allow-fixed` (CONTRACT.md). [6.6, 6.7]
- **W22** "On it now: volumes" line on Confirm (`Usb.cs:85-87`). [6.7]
- **W23** Make a report on Done (`Usb.cs:133-148`): button, saved path, `Show in Explorer`, failure panel. [6.9]
- **W24** Build progress: replace the black log box (`Preparation.cs:231-243`, `267`) with Details, add the step
  checklist and the estimate, map step ids to the 7.2 titles (`Preparation.cs:249`, `251`). Raw `warn` and `log` text
  must not be body text. [5.7, 7.2]
- **W25** Auto refresh of the drive list when a drive is plugged in or removed (device change notification), and
  the empty state wording at `Usb.cs:33`. [6.6]
- **W26** Debounce account validation (`Preparation.cs:172-174` currently validates per keystroke). [6.4]
- **W27** Preview assets: `Welcome.cs:83` loads `desktop.png` and `lockscreen.webp`, which do not exist in
  `App/Assets/`. Ship the S2 files and rename to `.png`. [6.1]
- **W28** Confirm screen has no `Esc` handling, and `Agree` and `Erase and write` must not be the Return default
  (already true, add a test). Esc as Back on the other screens. [6]
- **W29** Keep the screen from sleeping during build and write (`SetThreadExecutionState`). [9.1]

Look
- **W30** Type scale: snap sizes to the DESIGN scale (`Preparation.cs`: 19, 21, 25, 26, 29 `Voice` calls, `Usb.cs`
  `Voice(...,25)`, `29`; `Desk.cs:197-203` tick 20 fine). Replace `19`/`21` with `18`/`20`, `25` with `24`, `26`
  with `24`, `29` with `30`. [2.3]
- **W31** Spacing snaps (13, 9, 11, 17) at `Desk.cs:75-92`, `InstallerWindow.cs:29`, `108`, `114`. [2.4]
- **W32** Progress bar: `Preparation.cs:234` 8 px default bar becomes the hard 24 px bar with 2 px border and inset
  fill (new control in `Desk.cs`), indeterminate stepping block. [5.7, 2.6]
- **W33** Focus ring: `Desk.cs:81` `UseSystemFocusVisuals` becomes the red 2 px ring with 3 px gap on buttons, ticks,
  links, cards and fields. [2.5]
- **W34** Tick box: draw the 22 px square tick (the WinUI check box keeps its Fluent shape). [5.4]
- **W35** Fields: `Preparation.cs:140-147` use 2 px border, `sys-body` 16, reserved problem line. [5.5]
- **W36** Welcome art at integer device pixels: `Desk.cs:158-188` draws in a `Viewbox` (blurs at 125 and 150
  percent). Draw from `art/welcome.json` into a bitmap with nearest neighbour at `round(2 x scale)` px per cell.
  `Desk.cs:187` alt text: `A desktop computer and a red USB drive`. Same for `Desk.cs:139-156` (mark). [4]
- **W37** Hide the title bar caption from Narrator (`Desk.cs:117-128`). Focus the headline on each screen
  (`InstallerWindow.cs:184`). [8]
- **W38** Welcome third item and `{BUILD_ITEM}` unchanged, but add the free space figure per 6.1. Welcome `Early
  research` notice is already correct. [6.1]
- **W39** Dialog style: `InstallerWindow.cs:163-174` add the shadow and the 40 percent scrim, title `sys-brand`. [5.13]
- **W40** High contrast theme support: swap to system colours when `AccessibilitySettings.HighContrast` is on. [9.1]

## M. macOS (SwiftUI, `installers/macos/Sources`)

Biggest visual change: the Welcome screen, the notice style, the logomark and the title bar.

Brand and art
- **M1** Logomark: replace the ring path at `Anathema/Components.swift:300-318` (`PixelMark`, `SVGPath`) with a pixel
  view drawn from `art/mark.json` (13 x 13 cells, nearest neighbour). Remove `SVGPath`. Also the app icon. [4]
- **M2** Welcome illustration: new `ComputerArt` view from `art/welcome.json`. [4, 6.1]
- **M3** Title bar `Components.swift:77-99`: 35 px, six 1 px rules with 3 px gaps, 2 px bottom line, caption
  `sys-caption` 18 (currently 28 px, three rules, 16 pt). [2.7]
- **M4** Notice replaces `HazardBox` and `Hatch`: `Components.swift:20-56`, `196-216` become the 4 px bar notice (5.3).
  All uses of `HazardBox` (`Screens/Welcome.swift:11`, `Check.swift:22`, `Account.swift:23`, `Build.swift:39`, `60`,
  `Stick.swift:19`, `Confirm.swift:10`, `Write.swift:14`, `Components.swift:433`) move to it. [5.3]
- **M5** Verdict chip `Components.swift:157-195`: drop the border and the hatch fill, use the 5.6 fills, word
  `Untested` for unknown. `AnathemaKit/Texts.swift:31-39` and `Compat.swift:26-36`. [5.6]
- **M6** Button `Components.swift:101-156`: padding 16 / 6 / 8, min height 38 (now 44), hover `pale` (missing),
  disabled fill `pale`, danger variant (red) for Erase, focus ring per 2.5 (now red at offset 7). [5.1, 2.5]
- **M7** Link style: add a link control (underlined 15 pt) and use it for Rescan, Preview desktop, USB drives,
  Known limitations, Project FAQ, Installation guide. [5.2]
- **M8** Tick `Components.swift:242-268`: 22 px is right, move to `voice-body` label and ring. Field
  `Components.swift:270-298`: 16 pt text, label `muted`. [5.4, 5.5]
- **M9** Progress bar is right (`Components.swift:218-241`). Add the stepping indeterminate block when the fraction
  is nil (now an empty bar at `Screens/Build.swift:22`). [5.7, 2.6]
- **M10** Details: add `Copy details` (`Components.swift:384-422`). [5.9]
- **M11** Colours: keep `Theme.swift`. Remove `hatch`. Add `pale` use (it is `selectedRow`), `redDark`, `scene`. [2.1]
- **M12** Type scale: `sysText` and `voice` calls at 11, 13, 17, 18, 19 across `Screens/*.swift` snap to the scale
  (for example `Check.swift:36` 17 to 18, `Stick.swift:9` 19 to 20, `Confirm.swift:13` 18). `RootView.swift:19` headline
  48 to 52. [2.3]

Layout
- **M13** Sidebar `RootView.swift:12-14`: 208 wide (now 150), brand text 21 (`RootView.swift:77`), step rows
  37 high with 12 px markers, step names 16 (now 14). Sidebar footer `RootView.swift:41-45` becomes two lines
  `macOS  /  Beta 1`, `Version {x.y.z}`. [3]
- **M14** Window size `AnathemaApp.swift:19`: 982 x 704, minimum stays 760 x 560 (`RootView.swift:46`). Top padding
  at `RootView.swift:39` stays 40. [3]
- **M15** Footer `RootView.swift:110-143`: links on the left (now only Cancel), buttons right, min height 48 (now 68),
  padding 20 / 12 / 16. [2.7]
- **M16** Body padding `RootView.swift:30` 22/18/8 becomes 24/20. [2.4]
- **M17** Window title string `AnathemaApp.swift:15` `Anathema` becomes `Anathema USB Installer`. [9.2]

Words (all **(copy)**)
- **M18** `AnathemaKit/Flow.swift:8-16` step names: `Download & build`, `Choose a USB drive`, `Write & verify`.
  `Flow.swift:82-89` labels: `Begin` on Welcome, `Download & build` on Account, `Choose a USB drive` after the build,
  `Agree`, `Erase and write`, `Finish`, otherwise `Next`. [6]
- **M19** `Anathema/RootView.swift:57-65` headlines: `Choose a login.`, `Building the installer.`, `Choose a USB
  drive.`, `Writing the USB drive.`, `Ready to boot.`, curly apostrophe in `Apple’s terms.` [6]
- **M20** `AnathemaKit/Texts.swift:5-27` welcome text is replaced by the new Welcome (6.1). `Texts.swift:7-14` erase
  and admin strings per 6.7, 6.8, 7.1. All "stick" and "disk" in user text become "USB drive" or "drive"
  (`Failures.swift:28-39`, `Safety.swift:52-54`, `Screens/Stick.swift:9`, `20-21`, `31`, `Confirm.swift:25`, `Write.swift:12`,
  `29`, `Done.swift`). [1, 7.1]
- **M21** `Screens/Account.swift:9`, `21` (account text), `25` (space text) per 6.4. Messages at
  `AnathemaKit/Safety.swift:81-88`. [6.4]
- **M22** `Screens/Build.swift:55-58` text per 6.5 ("needs about 40 GB" stays, add the 19 GB line). Finished state
  per 6.5. `Build.swift:60` cancelled text. [6.5]
- **M23** `Screens/License.swift:11`, `17` loading and lead per 6.3. Add the build id. [6.3]
- **M24** `Screens/Done.swift`: lead and login lines (6.9, missing), the `Show in Finder` label stays. [6.9]
- **M25** Update banner text for the fallback `Anathema/Components.swift:481`. [5.8]
- **M26** `AnathemaApp.swift:37-41` close during write dialog: one button `Keep writing`, 6.8 text (now offers
  `Close anyway`). Closing during a build (`AnathemaApp.swift:26-27` just cancels) asks `Stop building?` first. [6.5, 6.8]

Screens
- **M27** Welcome `Screens/Welcome.swift` (27 lines): rebuild to 6.1 (illustration, lead, Before you begin, notice,
  Known limitations dialog, Project FAQ, Preview desktop, USB drives, Begin). The inline limitation list at
  `Welcome.swift:13-22` moves into the dialog. [6.1]
- **M28** Preview desktop page and read-only USB drives page (new). [6.1]
- **M29** Check: tick text, blocked notice string (`Screens/Check.swift:22-25`), `Add my hardware` becomes a link
  with the consent dialog (`Check.swift:33-38`), reading text and time hint (`Check.swift:11`). Add `Rescan`
  (missing). [6.2]
- **M30** Account: validate after a pause, reserved problem line (`Account.swift:37-41` shows blank), field label
  `Repeat password` (now `Password again`), "Check space again" as a footer link (now a default button at
  `Account.swift:28`). [6.4]
- **M31** Build: show Details with a count and keep raw `warn` text out of the body (`Components.swift`
  `ActivityView` shows the last warning in a box, `Screens/Build.swift:38-40`). `Resume` button at `Build.swift:61` becomes
  `Back to account` (the password is cleared). [5.7, 6.5]
- **M32** Stick screen to drive screen: show unavailable drives with reasons (`Stick.swift:12-27` hides them), cards
  per 5.11 with `Select`/`Selected` text (replace the 20 px square control), `Refresh` button becomes the `Rescan`
  link, internal drives tick label `Show internal drives (advanced)`, auto refresh on disk changes (DiskArbitration),
  empty text per 6.6. [5.11, 6.6]
- **M33** Confirm: layout per 6.7 (name as `voice-state`, `Type it exactly` hint, admin sentence, "You can’t cancel"),
  `Confirm.swift:10-14` to notice. [6.7]
- **M34** Write: waiting text, running notice, failed panel with the incomplete drive line, automatic move to Done after
  a second. [6.8]
- **M35** Error panel `Components.swift:424-446`: warning notice style, `Check again` and `Choose another USB drive`
  buttons per table, no second button unless listed. Add the `network`, `timeout`, `drive-gone` codes
  (`AnathemaKit/Failures.swift:30-44`). [5.10, 7.1]
- **M36** Step ids to titles table (7.2) for the bar title: `AnathemaKit/Activity.swift:23` (`currentTitle`), unknown id
  becomes `Working…`. [7.2]

Native
- **M37** App menu and standard menus (none today, see `AnathemaApp.swift`). [9.2]
- **M38** Force light: `NSApp.appearance = .aqua` in `main.swift`. [9.5]
- **M39** Increase Contrast and Reduce Motion handling. VoiceOver: focus the headline on each screen
  (`RootView.swift:21` hides it, `.accessibilityHidden(true)`, make it the heading instead and hide the title bar
  caption at `Components.swift:92`). [8, 9.2]

## L. Linux (GTK4, `installers/linux/src`)

Linux copied the macOS app, so it needs the same visual changes as macOS, plus the GTK specifics.

Brand and art
- **L1** Logomark `widgets.rs:275-276` and `352-366` (`MARK_RING`, `MARK_BLADE`, `pixel_mark`): draw from
  `art/mark.json`. [4]
- **L2** Welcome illustration: new drawing area from `art/welcome.json` with Cairo at integer device cells,
  `Filter::Nearest`. [4]
- **L3** Title bar `style.css:22-31` (`.win-title-bar`): 35 px, six 1 px rules with 3 px gaps (now 19 px, 1 px per 5).
  Caption 18. [2.7]
- **L4** Notice replaces `hazard` and `draw_hatch`: `widgets.rs:78-110` and `172-199`, CSS `.hazard`
  (`style.css:62`). All callers in `ui.rs` (`1242`, `1260`, `1356`, `1433`, `1486`, `1489`, `1552`, `1579`)
  move to it. [5.3]
- **L5** Verdict chip `widgets.rs:126-170`: drop the border and hatch, 5.6 fills, `Untested`. Labels at
  `widgets.rs:111-118` and `verdict.rs`. [5.6]
- **L6** Buttons `style.css:35-60`: padding 16 / 6 / 8, min height 38 (now 30), hover `pale` (now `#EDEDED`), disabled
  colours (now `#6B6B6E`, not a token), pressed state, danger style (missing), red focus ring on every focusable
  (only checkbuttons have one, `style.css:76`). [5.1, 2.5]
- **L7** Entry `style.css:63-71`: text 16, focus ring red (now ink). Checkbuttons 22 px (now 18, `style.css:75`). [5.4, 5.5]
- **L8** Progress bar `style.css:73-76` is close (20 px high): make it 24 with the 2 px border and add the stepping
  indeterminate block. [5.7, 2.6]
- **L9** Colours: add `pale`, `red-dark`, `scene`, drop `#6B6B6E`, `#EDEDED`, `#EFEFF0` literals in CSS in favour of
  tokens. [2.1]
- **L10** Type scale: `ui.rs` calls at 11, 12, 13, 17, 18, 19 snap to the scale, and headline `ui.rs:1021` 48 to 52. [2.3]
- **L11** Link style (underlined 15 px `.plain-link` exists at `style.css:57`, add colour `ink2`, hover and focus). [5.2]

Layout
- **L12** Sidebar to 208 wide, brand 21, rows 37 high, names 16, footer two lines (`ui.rs:1005-1020`, `ui.rs:407`
  `Anathema {version}`). [3]
- **L13** Default size `ui.rs:397` 880 x 640 becomes 982 x 704 (min 760 x 560), title `Anathema USB Installer`. [3, 9.3]
- **L14** Footer height 48, body padding 24 / 20. [2.7, 2.4]

Words (all **(copy)**)
- **L15** `ui.rs:17-18` titles and headlines per the table in 6. `ui.rs:1045-1051` labels (`Begin`, `Download & build`,
  `Choose a USB drive`). [6]
- **L16** `ui.rs:35-36` welcome and erase tick, `ui.rs:1415-1446` account text, `ui.rs:1456-1459` build text,
  `ui.rs:1474-1548` drive screen; `ui.rs:1553-1585` confirm and write; `ui.rs:1598-1636` done; `ui.rs:797-799`, `874-884` drive
  changed and account messages. All "stick" and "disk" become "USB drive" or "drive". [1, 6, 7]
- **L17** `failures.rs:37-54` table to 7.1 wording (`ChooseStick` label `Choose another stick` at `failures.rs:17`),
  step titles `failures.rs:80-91` to 7.2 (`Writing the stick…` and `Reading the stick back…`). [7.1, 7.2]
- **L18** `ui.rs:538` close during write dialog text and button (`Keep writing`). `ui.rs:983` Stop building body text
  to 6.5 ("Cancelled. Running it again resumes where it stopped." is not an answer to "Stop building?"). [6.5, 6.8]
- **L19** `ui.rs:1118-1122` banner fallback text to 5.8. [5.8]

Screens
- **L20** Welcome `ui.rs:1221-1233`: rebuild per 6.1 (same as M27). Known limitations dialog, Preview desktop page,
  read-only USB drives page. [6.1]
- **L21** Check `ui.rs:1235-1285`: tick text, blocked notice string, `Add my hardware` link with consent dialog (now a
  button, `ui.rs:1277`), remove the line `Verdicts come from the Anathema hardware database.` (`ui.rs:1284`, developer
  facing), `Rescan` link, time hint. [6.2]
- **L22** License `ui.rs:1386-1411`: loading and lead per 6.3, build id. [6.3]
- **L23** Account `ui.rs:1413-1449`: validate after a pause, labels (`Repeat password`), `Check space again` as a footer
  link (button at `ui.rs:1437`). [6.4]
- **L24** Build `ui.rs:1451-1469` and the activity block at `ui.rs:180-210`: Details with count (the log box at
  `ui.rs:186` is always open and shows raw lines), keep `warn` text out of the body. Cancelled state: `Back to
  account`. [5.7, 6.5]
- **L25** Drive screen `ui.rs:1472-1543`: show unavailable drives with reasons (`ui.rs:762` filters them out (`offered_in`)), cards
  with `Select`/`Selected`, `Rescan` link (button at `ui.rs:1535`), `Show internal drives (advanced)`, auto refresh on
  udev events, empty text. [5.11, 6.6]
- **L26** Confirm `ui.rs:1545-1569`, Write `ui.rs:1571-1593`, Done `ui.rs:1595-1648` per 6.7 to 6.9. Done: login and unplug
  lines, `Show in Files` after the report (not offered today), report failure as error panel (now plain red text at
  `ui.rs:1641`). [6.7, 6.8, 6.9]
- **L27** Error panel `ui.rs:1353-1380` (hazard at `1356`) to 5.10, add `Copy details` (`ui.rs:365-374`). Add `network`, `timeout`,
  `drive-gone` codes. [5.9, 5.10, 7.1]

Native
- **L28** Force light: set `gtk-application-prefer-dark-theme` false and paint popovers and scrollbars explicitly. [9.3, 9.5]
- **L29** Orca: names, roles and the live region for progress, focus the headline per screen. [8, 9.3]
- **L30** Ctrl+Q, Ctrl+W, F1 and Esc as Back (`ui.rs:536` close guard also covers Ctrl+W and Ctrl+Q). [9.3]
- **L31** Reduce motion (`gtk-enable-animations`), high contrast, fractional scaling for Cairo art. [9.3]
- **L32** Sleep inhibit while building and writing. [9.3]
- **L33** Remove `main.rs.bak` from the tree (a stray backup file at `installers/linux/src/main.rs.bak`).

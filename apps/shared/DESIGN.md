# Anathema installer design

One design for the three installer apps: Windows (WinUI 3), macOS (SwiftUI) and Linux (GTK4). They look and read the
same. They differ only where the operating system requires it (section 9).

This file is the single source of truth. When an app and this file disagree, the app is wrong. When this file is
wrong, change this file in a pull request first, then the apps.

Related files:

- `apps/shared/CONTRACT.md` is how the apps drive `anathema-core`. It does not describe looks or words.
- `apps/shared/art/*.json` is the artwork as pixel grids. `apps/shared/art/png/` is the reference render.
  `apps/shared/art/make_art.py` regenerates all of them.
- `apps/shared/DESIGN-GAPS.md` is what each app must still change, with file and line.
- `apps/shared/UX-AUDIT.md` is the review that shaped the strings and states below.

The base is the Windows app by rift (`installers/windows/App/*.cs`). Where macOS or Linux had something better, it was
kept and is marked **(from macOS)** or **(from Linux)**. Where the base was weak, the fix is marked **(new)**.

## 1. Decisions

| Topic | Decision |
|---|---|
| Word for the thing you write to | **USB drive**, short form **drive**. Never "stick", never "USB" alone as a noun, never "disk" in user text. |
| Word for what we build | **the installer** |
| Word for the computer | **this PC** (the one running the app), **another PC** (the one that will boot it) |
| Logomark | The pixel circle with the red slash (Ø). The slashed square is retired. |
| Welcome layout | The Windows one: illustration, lead, "Before you begin", early research note, links, "Begin". |
| Step names | Windows names, with "USB drive": Download & build / Choose a USB drive / Write & verify |
| Window title | `Anathema USB Installer` on all three |
| Warning style | Red bar notice (Windows). The macOS and Linux hazard stripe box is retired. |
| Progress bar | The hard 24 px bar (from macOS) |
| Appearance | Light only, on every OS (section 9.5) |
| Motion | None, except one stepping bar (section 2.6). No fades, slides, bounces or springs. |

Only these strings may differ per platform, and only where marked `{...}` below: the OS name `{OS}`, the build
requirement item, the administrator prompt sentence, the reveal-in-file-manager label, and low-level location text
such as "Disk 1" or "/dev/sdb". Nothing else.

## 2. Tokens

### 2.1 Colour

All sRGB. Text must reach 4.5 to 1 on the surface it sits on (checked below).

| Token | Hex | Use |
|---|---|---|
| `desk` | `#D1D1D2` | window background, behind the panel |
| `paper` | `#FFFFFF` | panel, buttons, fields, banner |
| `ink` | `#111111` | text, borders, shadow, filled marks |
| `ink2` | `#3A3A3C` | secondary text, links |
| `muted` | `#55555A` | tertiary text, later steps, disabled text, labels |
| `line` | `#BDBDBF` | hairlines, disabled borders, unselected card borders |
| `pale` | `#EFEFF0` | hover and selected fill, disabled fill, untested chip |
| `red` | `#D7191F` | the blade, notice bar, danger button, focus ring, failed bar |
| `red-dark` | `#AB1016` | danger button hover |
| `on-red` | `#FFF6F3` | text on the danger button |
| `works` / `works-ink` | `#C6F04E` / `#141A04` | "Works" chip |
| `no` / `no-ink` | `#4C070B` / `#FFDAD6` | "Not yet" chip |

Contrast (measured): `ink` on `paper` 18.9, `ink2` on `paper` 11.3, `muted` on `paper` 7.4, `muted` on `desk` 4.9
(the smallest margin, so never go lighter), `ink` on `pale` 16.4, `muted` on `pale` 6.5, `red` on `paper` 5.2,
`on-red` on `red` 4.9, `works-ink` on `works` 13.5, `no-ink` on `no` 12.1. `red` on `desk` is only 3.4, so `red` text
is used on `paper` only.

No other colours. No gradients (except the overflow fade of section 3), glows, blur or translucency. Disabled is shown by `muted` text, `line` border and
`pale` fill, never by opacity.

### 2.2 Typefaces

| Role | Face | Where |
|---|---|---|
| System voice ("what the computer says") | Pixelify Sans, weights 400 and 600, ligatures off | titles, buttons, labels, chips, links, step names, numbers |
| Our voice ("what we say") | EB Garamond Cond | headlines and all sentences |
| Machine text | Martian Mono (SemiExpanded) | ids, paths, build ids, Details, license build tag |

Ligatures must be off for Pixelify Sans ("fi" renders as "A").

**EB Garamond Cond** is EB Garamond squeezed horizontally to 80 percent with the outlines unchanged (a width scale of
0.8, same as the website's `.cond`). Windows and Linux ship it as the file `EBGaramondCond.ttf`. macOS applies the
0.8 matrix at run time to `EBGaramond.ttf`. Both give the same shapes. Keep the Greek file beside it on macOS
(U+0370 to U+03FF).

Licences. All three faces are SIL Open Font License 1.1. Each app ships the licence text next to the fonts, and its
third-party notice names them:

| Face | Copyright line | Source | File in the repo |
|---|---|---|---|
| EB Garamond | Copyright 2017 The EB Garamond Project Authors | github.com/octaviopardo/EBGaramond12 | `OFL-eb-garamond.txt` |
| Pixelify Sans | Copyright 2021 The Pixelify Sans Project Authors | github.com/eifetx/Pixelify-Sans | `OFL-pixelify-sans.txt` |
| Martian Mono | Copyright 2020 The Martian Mono Project Authors | github.com/evilmartians/mono | `OFL-martian-mono.txt` |

The OFL allows the 0.8 width scale as a modified version only if the modified file is not sold alone and does not
use a Reserved Font Name. `EBGaramondCond.ttf` is renamed "EB Garamond Cond" for that reason. Do not rename it back.

### 2.3 Type scale

A deliberately short scale. Do not add sizes. Sizes are in points on macOS, DIPs on Windows and logical px on Linux.

**Pixelify Sans (system voice)**

| Token | Size / weight | Use |
|---|---|---|
| `sys-brand` | 21 / 600 | "Anathema" beside the mark, dialog titles |
| `sys-caption` | 18 / 600 | title bar caption, "Before you begin", subheadings |
| `sys-button` | 17 / 600 | buttons |
| `sys-body` | 16 / 400 or 600 | step names, machine name, titles inside lists |
| `sys-label` | 15 / 400 or 600 | links, chips, row labels, helper lines, checklist |
| `sys-small` | 14 / 400 | sidebar footer |

**EB Garamond Cond (our voice)**, line height is `round(size x 1.17)`. For text that falls back to a non-Latin font
use 1.4 (section 9.7).

| Token | Size | Use |
|---|---|---|
| `voice-headline` | 52 (38 when window height is under 610) | headline above the panel |
| `voice-lead` | 34 | welcome heading |
| `voice-state` | 30 | big state line ("Building…", "Something went wrong") |
| `voice-item` | 24 | drive name, loading line |
| `voice-title` | 22 | first paragraph of a screen, part names |
| `voice-body` | 20 | body, list items, notices, tick text |
| `voice-small` | 18 | helper and secondary lines, license text |

**Martian Mono**: 12, one size only.

### 2.4 Spacing, borders, shadow

Spacing scale: 2, 4, 8, 12, 16, 20, 24, 32. Anything else is a bug. (The reference app used 13, 9, 11 and 17 in
places. They snap to this scale.)

| Token | Value |
|---|---|
| `border` | 2 px `ink` (panel, buttons, fields, banner, dialogs, cards) |
| `hairline` | 1 device pixel, `line` (rules, row separators, footer top) |
| `shadow` | solid `ink`, offset 4 right and 4 down, no blur |
| `radius-button` | 10 |
| `radius-ring` | 15 (the default-button ring) |
| `radius-other` | 0 (everything else is square) |
| `stack-gap` | 12 between blocks in a body, 8 inside a block, 16 between link groups |
| `body-padding` | 24 left and right, 20 top and bottom |

Hairlines stay one device pixel at every display scale (never 1.25 or 0.67 px).

### 2.5 Interaction states

One definition for every control.

| State | Look |
|---|---|
| Rest | as defined per component |
| Hover | fill `pale` (danger: `red-dark`), border unchanged, instant |
| Pressed | fill `ink`, text `paper` (danger: fill `ink`), instant |
| Focus (keyboard only) | 2 px `red` outline, 3 px outside the control's border and outside its ring, same corner shape. Never removed, never covered. |
| Disabled | text `muted`, border `line`, fill `pale`. Not focusable. |
| Selected (cards, ticks) | border `ink`, fill `pale`, plus the word "Selected" or a tick. Never colour alone. |

Mouse focus does not draw the ring. Keyboard focus always does.

### 2.6 Motion

Hard cuts. State changes, screen changes and dialogs appear and disappear in one frame. The one moving thing is the
**indeterminate bar**: an `ink` block 20 percent of the bar wide that jumps 8 px every 120 ms and wraps around. With
the OS "reduce motion" setting on, the block is parked at the left and the line below the bar says "Working…".
The determinate bar grows with the data and does not ease.

### 2.7 Window frame pieces

- **Panel**: `paper`, 2 px `ink` border, `shadow` (a solid ink rectangle offset 4, 4 behind it).
- **Title bar** (inside the panel, top): 35 px high, `paper`, 2 px `ink` line under it. Six 1 px `ink` rules stacked
  with 3 px between them (21 px tall in total), centred vertically, running from 6 px in from the left to 6 px in from
  the right. On top, centred, the caption in `sys-caption` bold on a `paper` plate with 13 px of padding on both
  sides, so the rules stop at the plate. The caption is the step name (`Names`, section 6).
- **Footer** of the panel: 1 hairline `line` on top, minimum height 48, padding 20 left, 12 top and bottom, 16 right.
  Links on the left, buttons on the right, 12 apart.
- **Rule**: 1 hairline `line`.

## 3. Layout

Default window 982 x 704 points of content, clamped to the screen's work area minus 24. Minimum 760 x 560 on
macOS and Linux. Windows is fixed size (no maximise) because the reference layout was built for it. Fixed or
resizable is a native choice (section 9). The layout rules below hold at every size from 760 x 560 up.

```
+--desk-------------------------------------------------------------------+
|  [mark] Anathema                                  Headline, right aligned|
|                                                    +--update banner-----+|
|  o Welcome                                         +--------------------+|
|  o Check this PC                                   +--panel-------------+|
|  o License                                         | ||||| Caption ||||| ||
|  o Account                                         | body (scrolls)     ||
|  o Download & build                                |                    ||
|  o Choose a USB drive                              |--------------------||
|  o Confirm                                         | links      buttons ||
|  o Write & verify                                  +--------------------+|
|  o Done                                                                  |
|  Windows  /  Beta 1                                                      |
|  Version 1.2.3                                                           |
+--------------------------------------------------------------------------+
```

- Desk padding: left 30, top 3 (on Windows the system caption buttons sit above), right 29, bottom 23. On macOS the
  top padding is 40 so the window buttons clear the content, because the title bar is hidden.
- **Sidebar**: 208 wide at window widths from 875 up, 176 below that. Brand row, step list, then the footer at the
  bottom. The sidebar is not clickable (steps are not a menu).
- **Brand row**: mark at 26 (2 points per cell), 10 gap, "Anathema" in `sys-brand` bold. Margin 8 top, 24 bottom.
- **Step row**: 37 high, marker column 24 wide, then the step name in `sys-body`.
  - Now: 12 x 12 square, `ink` fill, 2 px `ink` border. Name `ink`, bold.
  - Done: 8 x 8 square, `muted` fill, centred in the 12 x 12 slot. Name `muted`, regular.
  - Later: 12 x 12 square, `desk` fill, 2 px `muted` border. Name `muted`, regular.
- **Sidebar footer** (two lines, `sys-small`, `muted`): `{OS}  /  Beta 1` and `Version {x.y.z}`. The version line
  is the installer's own version, always shown **(from macOS and CONTRACT.md)**.
- **Headline**: `voice-headline`, `ink`, right aligned above the panel, 4 from the right edge, 16 above the panel.
  One line, never wraps, never truncates. If it does not fit, it drops to 38 first.
- **Update banner** sits between the headline and the panel (section 5.8).
- **Body**: scrolls vertically when it does not fit. Never scrolls sideways. Scroll position resets on each screen.
  When there is overflow, and only then, two things say so: a 24 px fade from clear to `paper` over the bottom edge
  while there is more below, and a scroll indicator that stays visible. At heights below 610, Confirm tightens its
  spacing and puts the size beside the drive name, so the drive name field shows without scrolling. With an
  internal drive's second warning, or the update banner, it opens scrolled to the end.
  Scrollbars follow the OS (overlay on macOS, thin on Windows and Linux), coloured by the OS in light.
- **Panel**: fills the rest. 4 px of the right and bottom margin is the shadow.

Text blocks wrap at the body width. Body text line length is capped at 70 characters on wide windows by an
internal max width of 640 for `voice-body`.

## 4. Art

The artwork is data, not code. Each app draws it from `apps/shared/art/*.json` (a grid of palette letters, `.` is
transparent) or from the reference PNGs. The apps must not redraw it by hand from this description.

| File | Grid | Shown as |
|---|---|---|
| `art/mark.json` | 13 x 13 | 26 x 26 in the sidebar (2 pt per cell). Also drawn 1:1 on the illustration's screen. |
| `art/welcome.json` | 64 x 56 | 128 x 112 on the Welcome screen (2 pt per cell) |
| `art/png/*@1x|2x|3x.png` | | 1x = 2 device px per cell, 2x = 4, 3x = 6. `mark-small` is 1 px per cell at 1x. |

Palette letters: `K` ink `#111111`, `W` paper `#FFFFFF`, `L` line `#BDBDBF`, `R` red `#D7191F`, `D` dark red `#9A1012`.

Drawing rules:

- Nearest neighbour only. Never smooth, never anti-alias cell edges.
- The cell size in device pixels is a whole number: `max(1, round(2 x display scale))`. At 125 percent that is 3,
  not 2.5. The picture is a little bigger or smaller than 128 x 112 points on odd scales, which is correct.
- The logomark is drawn from the grid, never from a font glyph, an SVG with curves or a bitmap that is resized.
- The mark is decorative where it sits next to the word "Anathema" (hidden from screen readers). The welcome
  illustration has the label "A desktop computer and a red USB drive".
- The app icon (Dock, taskbar, launcher) is the mark on `paper`, rendered from the same grid at 16, 32, 64, 128, 256
  and 512 px with a whole number of device pixels per cell and the remainder as padding.

The mark: a one pixel wide ring (an octagon, so it reads as a circle at small size) cut by a three pixel red blade
that runs from the lower left to the upper right and leaves the ring at both ends. It is the Anathema logo: a circle
with a red slash.

## 5. Components

### 5.1 Button

`sys-button`, 600. 2 px `ink` border, radius 10, fill `paper`, text `ink`. Padding 16 left and right, 6 top, 8
bottom. Minimum height 38, minimum width 78 (primary 104). States per 2.5.

- **Primary** has the **ring**: a 2 px `paper` gap and then a 3 px `ink` border at radius 15 around the button
  (total 5 px outside the button border). In disabled state the ring is `line`. Only one primary per screen, and it is
  the right-most button.
- **Danger** (only "Erase and write"): fill `red`, text `on-red`, same ring when enabled.
- Labels are verbs or the name of what comes next. Never "OK", "Yes", "Submit".
- Back is `Back`, never an icon alone.

### 5.2 Link

`sys-label`, `ink2`, underlined. Hover `ink`. Pressed `red`. Padding 2 and 4, minimum height 28.
The accessible name equals the visible text.

### 5.3 Notice

A 4 px bar on the left, then 12 of space, then `voice-body` text in `ink2`. Two kinds:

- **Warning** (bar `red`): things that can hurt or block.
- **Note** (bar `ink`): useful, calm, nothing is wrong.

A notice that blocks something says what to do next in its last sentence. No icons, no stripes, no boxes.

### 5.4 Tick (checkbox)

22 x 22 square, 2 px `ink` border, `paper` fill, a 3 px `ink` check when ticked. 12 to the label, which is
`voice-body` and wraps. The whole row is clickable. Focus ring on the square and label together.

### 5.5 Field

Label above in `sys-label`, `muted`. Box: 2 px `ink` border, radius 0, `paper`, text `sys-body`, padding 10 / 8, minimum height 38. Focus: the 2.5 ring. A field's problem text sits under it in
`sys-label`, `red`, in a line that is always reserved so nothing jumps.

### 5.6 Verdict chip

`sys-label` bold, padding 9 / 4, no border, square. Text is always the word.

| Verdict | Word | Fill | Text | Spoken as |
|---|---|---|---|---|
| supported | Works | `works` | `works-ink` | works |
| partial | Partly | `ink` | `paper` | partly works |
| unsupported | Not yet | `no` | `no-ink` | not supported yet |
| unknown | Untested | `pale` | `ink2` | untested |

### 5.7 Progress

- Bar: 24 high including the 2 px `ink` border, `paper` trough, 2 px inset, flat `ink` fill that grows with the
  value, `red` when the step failed. Indeterminate: section 2.6. The bar has a name ("Download and build
  progress", "Write progress") and a value in percent for screen readers.
- Under the bar one line in `sys-label` `muted`: `{done} of {total}  /  {percent}%  /  about {n} minutes left`.
  Drop the parts that are unknown. Before there is enough data the third part is `Estimating the time…`.
- A checklist of steps so far (8 x 8 squares: filled `ink` when done, 2 px outline when running), `sys-label`,
  done in `muted`, running in `ink`. **(from macOS)**
- Raw core `log` and `warn` text is never body text. It goes to a closed **Details** control (5.9) under the
  checklist, labelled `Details` or `Details ({n} notes)` once there is something in it. **(new)**

### 5.8 Update banner **(from macOS and Linux)**

A white box, 2 px `ink` border, `shadow`, full width of the column above the panel, 8 below. Not a warning, so no
red. Padding 14 and 4. Message in `sys-label` bold, then the buttons (not primary, no ring).

| State | Message | Buttons |
|---|---|---|
| Available | A new version of Anathema is available. | Update, Later |
| Working | Updating… Anathema will restart. | none |
| Fell back | We couldn’t install the update here, so the download page is open in your browser. | Later |
| Not signed | This update isn’t signed by Anathema, so it wasn’t installed. | Open download page, Later |

Later hides it until the next launch. It is held back while a build or a write runs. It is never shown as an error
(CONTRACT.md "Installer updates").

### 5.9 Details **(from macOS)**

A closed disclosure: a triangle (`▸` closed, `▾` open) and the word `Details` underlined, `sys-label` bold, `ink2`.
It is a real button: Tab reaches it, Space and Enter toggle it, screen readers announce collapsed or expanded.
Open: a box with a 1 px `line` border and 8 padding, `Martian Mono` 12, selectable, and a `Copy details` link
under it. Everything technical lives here: codes, core text, hints, exit codes, stderr tails, PCI ids, the disk id.

### 5.10 Error panel **(from macOS, new wording)**

Used for every failure. Top to bottom:

1. A warning notice: first line the plain message in `sys-label` bold, then the next step in `voice-body`.
2. One primary button for the action (`Try again`, `Choose another USB drive`, `Go back`, or `Check again`) and at
   most one plain button beside it.
3. `Details` (5.9), closed.

The message never contains an error code, an exit code, a path, "exception", "stderr", "timeout", "stdin" or a
Rust, C# or Swift type name. The table of messages is in section 7.1.

### 5.11 Drive card

A full width button, 2 px border (`line` when not selected, `ink` when selected), square, padding 14 left and
right, 10 top, 12 bottom, fill `paper` (selected and hover: `pale`). Left: the drive name in `voice-item`, below it
`sys-label` `ink2`: `{size}  /  {location}  /  serial {number}  /  {volumes}`, and a reason line in `voice-small` `muted` when it is
unavailable. Right: the word `Select`, `Selected` or `Unavailable` in `sys-body` bold (muted when unavailable).
Unavailable cards are not buttons and have a `line` border. Radio semantics: one selected at a time.

### 5.12 Numbered steps

Rows of `01`, `02` in `sys-body` bold `muted` in a 32 wide column, then the instruction in `voice-body`.

### 5.13 Dialog

A modal panel in the same style (paper, 2 px ink, shadow) centred over the window with the desk dimmed by `ink`
at 40 percent (the only translucency in the system). Title in `sys-brand` bold, body, then buttons right aligned:
the safe choice is the default and sits on the right as the primary. Escape closes it unless it is a "must
answer" dialog (close during write). Focus starts on the safe button. Use the OS's modal dialog mechanism so
that screen readers and the keyboard behave natively (section 9), styled to match.

### 5.14 Scroll box (license)

1 px `ink` border, `paper`. Text `voice-small` `ink2`, padding 14, selectable, keyboard scrollable (it is a tab stop
with the name "Apple software license"). The scroll bar is always visible.

## 6. Screens

Notation: `Names[n]` is the sidebar and title bar caption, `Headline[n]` the headline. `{OS}` is Windows, macOS or
Linux. `{size}` is decimal gigabytes with at most one decimal (`31.9 GB`). Apostrophes are typographic (’).
Separator in compound lines is two spaces, a slash, two spaces (`  /  `).

| n | Names | Headline | Footer buttons (left link first) |
|---|---|---|---|
| 1 | Welcome | macOS 27, on a PC. | links: USB drives. Primary: **Begin** |
| 2 | Check this PC | Will it run here? | link: Rescan, Add my hardware. Back, **Next** |
| 3 | License | Apple’s terms. | Back, **Agree** (no ring) |
| 4 | Account | Choose a login. | link: Check space again. Back, **Download & build** |
| 5 | Download & build | Building the installer. | Cancel. Later: **Choose a USB drive** |
| 6 | Choose a USB drive | Choose a USB drive. | link: Rescan. Back, **Next** |
| 7 | Confirm | This erases it. | Back, **Erase and write** (danger, no Return) |
| 8 | Write & verify | Writing the USB drive. | none until done (no Back) |
| 9 | Done | Ready to boot. | link: Installation guide. **Finish** |

Common rules:

- Return triggers the primary button except on License and Confirm, where Return does nothing, so it can never
  accept or erase by habit.
- Escape triggers Back where Back exists and is safe. It does nothing on Build (Cancel needs a deliberate click),
  Write and Done.
- Back is hidden on Welcome, Write and Done. It is disabled while the build runs.
- When a screen opens, keyboard focus goes to the headline (so a screen reader reads the new screen), and the first
  Tab goes to the first control.
- Every wait longer than 300 ms shows what is happening in a sentence and, where known, how long (a few seconds, or the
  estimate). A bare spinner is a bug.
- Every empty or failed state has a next action as a button or link.

### 6.1 Welcome

Layout, top to bottom in the body:

1. Two columns: text (flexible) and the illustration (155 wide, vertically centred).
   - `voice-lead`: **Make an installer USB.**
   - `voice-title`, `ink2`: Anathema checks your PC, downloads macOS 27.3 from Apple and builds a USB drive you can
     start up from.
2. Rule.
3. `sys-caption` bold: **Before you begin**
4. Three items, 9 apart. Each is a 7 x 7 `ink` square at the left (22 column) and a `voice-body` `ink2` line with the
   first sentence as the item:
   - A 32 GB or larger USB drive. Back it up first. Writing erases it.
   - `{BUILD_ITEM}`
   - A fast connection and room to build. The download is about 19 GB.
5. Rule.
6. Warning notice: **Early research software. Graphics acceleration, Wi-Fi and sound are limited. Some PCs won’t
   boot.**
7. Links row (16 apart): **Known limitations**, **Project FAQ**.

Footer link: **USB drives**. Primary: **Begin**.

`{BUILD_ITEM}`:

| OS | Text |
|---|---|
| Windows | WSL 2 with Clang 17 or newer. We’ll check this PC before the build. |
| macOS | An administrator account. macOS asks for your password once, when the drive is written. **(new)** |
| Linux | An administrator account. Your system asks for your password once, when the drive is written. **(new)** |

States:

- **Core missing** (the helper program is not in the app): warning notice replaces the early research note:
  "A part of this app is missing. Download the installer again." **(from macOS)** Link `Open the download page`. Begin
  is disabled.
- **Update available**: the banner (5.8).
- **Limitations loading**: the Known limitations dialog opens at once with its fallback list (it never waits).

**Known limitations** dialog. Title `What does not work yet` **(from macOS, clearer than "Beta 1 limitations")**.
Body: one bullet per limitation from the core (`limitation` events or the hardware database `limits.json`, with
backticks removed). If none is available use this list **(merged from the three apps)**:

- The desktop uses software rendering, so graphics are slow.
- Wi-Fi, Bluetooth and sound do not work on most PCs.
- Most Ethernet adapters are untested.
- Spotlight has no search window and speech is silent.
- Apple Account services do not work.

Then a warning notice: **Use a test account and keep personal data off this system. The loader is unsigned, and some
macOS protections are incomplete.** Button: Close.

**USB drives** (read-only list, same page as Choose a USB drive in 6.6 with these changes): caption `USB drives`,
headline `Your USB drives.`, intro **This is a read-only list. You’ll choose the destination after the installer is
ready.**, card status shows `Eligible` instead of `Select`, no Next. Primary: **Back to steps**.

### 6.2 Check this PC

Body, top to bottom:

1. Machine name in `sys-body` bold (`This PC` if unknown). While reading: `voice-item` **Reading this PC’s
   hardware…** with the indeterminate bar and `voice-small` `muted`: **This takes a few seconds.** **(new)**
2. Build line (Windows only, because of WSL) in `voice-body`:
   - checking: `Checking WSL 2 and free space…` (`muted`)
   - ready: `WSL 2 is ready with Clang {n}. You have room to start the build.`
   - problem: warning notice with the problem from 7.4, then `You can still review the license.`
   - unavailable: warning notice `The build needs a working WSL 2 Linux installation.` and a link
     `How to set up WSL 2`.
3. Tick: **I’m building the USB drive for another PC.**
4. Rows of parts (a hairline above each). Row: label column 104 (`sys-label` bold `muted`), text column (name in
   `voice-title`, with `  ×{n}` when the same part repeats, detail in `voice-small` `ink2`), chip column 102.
   Labels: Processor, Memory, Graphics, Storage, Firmware, Secure Boot, Audio, Network, USB.
   Each row with technical data has a `Details` control (ids and the technical string) **(from macOS, replaces the
   Windows tooltip, which keyboards and screen readers cannot reach)**.
5. When the processor or firmware is Not yet and the tick is off, a warning notice **(from macOS, missing on
   Windows)**: **This PC can’t run macOS 27 yet.** The processor or the firmware isn’t supported. You can still
   build the USB drive here for another PC.

Footer links: **Rescan**, **Add my hardware** (only if the core gave an issue link).
Next is enabled when the check finished and nothing blocks, or the tick is on.

**Add my hardware** dialog: title `Add my hardware`. Body: *Open a GitHub issue draft with the board, CPU, device
names and PCI IDs shown here. You can edit the draft before posting it publicly.* and `muted`: *GitHub receives the
draft text when you open the link. Nothing else is sent, and nothing is posted until you post it on GitHub.*
Buttons: `Cancel`, primary `Open draft`.

States: reading (above), error panel (code `failed` or the core's), no parts returned (error panel: message
`We couldn’t read this PC’s hardware.`, next `Try again, or build for another PC.`, buttons `Try again` and a link
`Build for another PC` that ticks the box and enables Next).

### 6.3 License

- Loading: `voice-item` **Getting Apple’s license…** with indeterminate bar, `muted`: **This takes a few seconds.**
- Ready: `sys-body` bold **macOS 27.3** and `Martian Mono` 12 `muted` the build id beside it. `voice-title`: **Read
  Apple’s terms before continuing. Choose Agree only if you accept them.** Scroll box: 1 px `ink` border, height
  clamp(160, window height minus 376, 306), license in `voice-small`. Then `voice-small` `muted`: **The download
  starts after you set up your local account.**
- Failed: error panel `license` (7.1).
- Agree is enabled only when the text arrived and its hash matches. It has no ring and is not the default button.

### 6.4 Account

Body:

1. `voice-title`: **Choose a login for the installed Mac.** (macOS words for the product, same on every OS, since it
   is the Mac that will be installed.) Then `voice-body` `ink2`: **Keep it separate from your Apple Account and use a
   password you don’t use anywhere else.**
2. Field `User name`, placeholder `e.g. alex`, max 31.
3. Two fields side by side, 16 apart: `Password`, `Repeat password`.
4. Problem line (reserved height). Shown after the person stops typing for 600 ms or leaves the field, never while
   they are mid-word **(new)**. When both fields are valid and match, the same line reads, in `muted`:
   **Your password stays on this PC. It is never saved or logged.**
5. Rule.
6. Space block:
   - checking: `muted` **Checking free space…**
   - enough: `voice-small` `ink2` **You have {free} free. The build needs about {need}.**
   - not enough: warning notice with the text from 7.4 and, in the footer, the link **Check again**.
   - always, `voice-small` `ink2`: **Most of it is the macOS download from Apple.**

Messages (exact):

| Problem | Text |
|---|---|
| empty or bad user name | Start with a letter. Use up to 31 letters, numbers or underscores. |
| short password | Use at least 4 characters. |
| mismatch | The two passwords don’t match. |

Primary **Download & build** is enabled when the account is valid, the license hash is held and space is enough. Back
clears the password fields. The password is wiped from memory the moment it is handed to the builder.

### 6.5 Download & build

Body, top to bottom:

1. `voice-state` the current step title (7.2), at first **Getting ready…**
2. The bar, the progress line, the checklist, Details (5.7).
3. `voice-body` `ink2`: **Keep this PC awake and plugged in. You can cancel and carry on later. Nothing is written to
   your USB drive during this step.** Under it, once, `voice-small` `muted`: **The first download is about 19 GB.
   This can take a while.**

Footer: `Cancel` (becomes `Stopping…`, disabled, once pressed).

States:

- **Finished**: state line **Installer ready  /  {size}**, bar full, line **Next, choose the USB drive to write it
  to.**, footer primary **Choose a USB drive**. (Replaces "Image verified", which was jargon.)
- **Cancelled** (not an error): note notice **Build cancelled. What was downloaded is kept. Enter your password again to
  carry on.** Footer primary **Back to account**.
- **Failed**: error panel (7.1). The bar turns `red`.
- **Closing the window while it runs**: dialog `Stop building?` / **What was downloaded and finished is kept, so you
  can carry on later.** / buttons `Keep building` (default), `Stop build`.
- **Sleep/lid**: the OS is asked not to sleep for the duration (section 9).

### 6.6 Choose a USB drive

Body:

1. `voice-title`: **Choose the USB drive for the {size} installer. Only removable drives of 32 GB or more can be
   chosen. Nothing is erased until you confirm.**
2. Loading: `voice-item` **Looking for USB drives…**, indeterminate bar.
3. Cards (5.11), sorted by drive number. Unavailable ones are listed with their reason (7.3).
4. `voice-small` `muted`: **This PC’s own drives are hidden. The list updates when you plug a drive in or take it
   out.**
5. Tick **Show internal drives (advanced)**, off by default **(from macOS and CONTRACT.md, missing on Windows)**.
   When on, internal drives are listed with `Internal` in the location text, and the Confirm screen adds a second
   warning line (6.7). The drive this PC runs from is never listed, with or without the tick.

Empty (nothing connected, all eligible drives removed) **(new wording)**: note notice **No USB drives found. Plug in a
USB drive of 32 GB or more. This list updates by itself, or choose Rescan.**
If drives exist but none qualify, the cards show why and no extra notice is needed.

Footer link: **Rescan**. Back, Next (Next disabled until a card is selected).

States: loading, list, empty, error panel (`disk`, or the core's), the selected drive disappears (selection clears,
no dialog, the card goes away).

### 6.7 Confirm

Body:

1. Warning notice: **Warning. This erases the selected drive completely. Everything on it will be lost.**
2. `voice-state`: the drive name. Under it `sys-body` bold: `{size}  /  {location}  /  serial {number}`.
3. `voice-small` `ink2`: **On it now: {volume names}.** or **On it now: nothing we can read.** **(from macOS)**
   A drive with partitions and no readable volume name instead reads **On it now: {n} partitions whose names we can’t
   read. They may hold files.** The drive card (5.11) shows the same sentence in the volumes position.
4. If it is an internal drive (advanced): second warning notice **This is a drive inside a computer, not a USB drive.
   Check that it is the right one.**
5. Rule.
6. Tick: **Writing erases the drive I choose. All files, other systems and partitions on it will be permanently lost.
   I have a backup.**
7. `voice-body`: **Type {confirm} to confirm you want to erase this {size} drive.** `{confirm}` is the drive name and
   the end of its serial number, as the helper gives it. Field with placeholder `Name and end of serial number`. Under it `voice-small` `muted`: **Type it exactly, including capitals and spaces.**
8. `voice-small` `muted`: `{ADMIN_PROMPT}` **You can’t cancel once writing starts.**

`{ADMIN_PROMPT}`:

| OS | Text |
|---|---|
| Windows | Windows will ask you to approve administrator access. |
| macOS | macOS will ask for your password. |
| Linux | Your system will ask you to approve this. |

Footer: Back, danger **Erase and write** (disabled until the tick is on and the text matches exactly, spaces around it ignored). No Return key
default. Before writing starts, the drive list is read again. If the drive is gone or changed, stop with the
`drive-gone` error (7.1).

### 6.8 Write & verify

Body:

1. `sys-body` bold: `{name}  /  {location}`
2. State line, one of:
   - Waiting for the OS prompt: `voice-state` **Waiting for administrator access…** then `voice-body`
     **{OS} asks for your approval so the USB drive can be written. Only the write is given that access.**
   - Running: the bar, progress line (7.2 titles: *Writing the USB drive…*, *Reading the USB drive back…*), checklist,
     Details.
3. Warning notice: **Keep the USB drive connected and the PC awake until checking finishes. You can’t cancel a
   write once it has started.**

States:

- **Admin refused**: error panel `admin`. Buttons `Try again`, `Choose another USB drive`.
- **Failed**: error panel plus a line `voice-body`: **If writing had started, the drive may be incomplete. Unplug it,
  plug it back in and confirm again before trying again.** Buttons `Confirm again` (back to Confirm, which starts
  blank), `Choose another USB drive`. Where the table says `Choose another USB drive` or `Go back`, that is the primary.
- **Finished**: the screen moves to Done by itself after the bar shows 100 percent for one second.
- **Closing the window**: not allowed. Dialog: title **The USB drive is still being written**, body **Closing now
  would leave it half written, and it won’t start up. Keep this window open until it finishes.** One button
  `Keep writing`. (Quit from the app menu or taskbar gets the same dialog.)

### 6.9 Done

Body:

1. `voice-state`: **{name} is written and checked.** Under it `voice-title` `ink2`: **You can unplug it now. Use your
   PC’s boot menu to start from it. Your login on the new system is “{user}”.**
2. Rule.
3. Numbered steps (5.12), from the core's `next` event unchanged and in order, or the fallback in 7.5.
4. Note notice: **The drive was checked, but we haven’t tested booting on your hardware yet.**
5. Row: button `Make a report` **(from macOS, missing on Windows)**. When it has run: the saved path in `Martian Mono`
   12 (middle-truncated) and a link `{REVEAL}`. While running: `muted` **Making the report…**. On failure: error
   panel with `Try again`.

`{REVEAL}`: Windows `Show in Explorer`, macOS `Show in Finder`, Linux `Show in Files`.

Footer: link **Installation guide** (`docs/install.md` on GitHub), primary **Finish** (closes the app).

## 7. Shared messages

### 7.1 Failures

The app turns a core error code (or an exit code with no error event, or a missing file) into this table. The raw
text, hint, exit code and stderr tail go to Details with the code. Unknown codes use `fallback`.

| Code | Message (bold line) | Next step | Button |
|---|---|---|---|
| license | Apple’s license couldn’t be checked. | Check your internet connection, then try again. | Try again |
| network | You appear to be offline. | Connect to the internet, then try again. | Try again |
| timeout | This step is taking too long. | Check your connection, then try again. | Try again |
| space | There isn’t enough free space. | Free up some space, then come back to this step. | Go back |
| assets | This app is missing some files it needs. | Download the installer again. | Go back |
| fetch | macOS couldn’t be downloaded from Apple. | Check your internet connection, then try again. What was already downloaded is kept. | Try again |
| args | The app asked for something it couldn’t do. | Try again. If it keeps happening, download the installer again. | Try again |
| platform | This PC can’t do this step. | Go back and check your choices. | Go back |
| confirm | The safety check didn’t pass, so nothing was written. | Go back and confirm the USB drive again. | Go back |
| disk | That drive couldn’t be used. | Choose another USB drive. | Choose another USB drive |
| system-disk | That is the drive this PC runs from. | Choose another USB drive. Nothing was written. | Choose another USB drive |
| fixed-disk | That drive is built into a computer, not a removable USB drive. | Choose another USB drive. Nothing was written. | Choose another USB drive |
| too-small | That USB drive is too small. | Choose a drive of 32 GB or more. Nothing was written. | Choose another USB drive |
| drive-gone | The USB drive was removed or changed. | Nothing was written. Choose the drive again. | Choose another USB drive |
| admin | Administrator access is needed to write the USB drive. | Nothing was written. Try again and approve the prompt when {OS} asks. | Try again |
| wsl (Windows) | WSL 2 isn’t ready. | Install WSL 2 and Clang 17 or newer, then check again. | Check again, link How to set up WSL 2 |
| verify | The USB drive didn’t save the data correctly. | Try a different drive or USB port. | Choose another USB drive |
| failed | It stopped before it finished. | Try again. It picks up where it stopped. | Try again |
| fallback | Something went wrong. | Try again. If it keeps happening, copy the details below and ask on the Anathema Discord. | Try again |

Details layout: `Code: {code}` then the core text, hint, `Exit code: {n}` and the end of stderr, one per line.

### 7.2 Step titles during a build or write

Shown as the state line and in the checklist. Unknown ids show `Working…`, never the core's own text.

| id | Title |
|---|---|
| catalog | Looking for macOS on Apple’s servers… |
| license | Checking Apple’s license… |
| download | Downloading macOS from Apple… |
| checksum | Checking the download… |
| extract | Unpacking macOS… |
| aot | Preparing macOS for this PC… |
| root | Putting the system together… |
| apfs | Writing the macOS volume… |
| kernel | Preparing the startup files… |
| esp | Setting up the boot partition… |
| validate | Checking the installer… |
| write | Writing the USB drive… |
| verify | Reading the USB drive back… |

Progress units: bytes shown as `{done} of {total}`, `binaries` as `{done} of {total} programs`, `files` as
`{done} of {total} files`.

### 7.3 Why a drive is unavailable

| Reason | Text |
|---|---|
| not removable | This isn’t a removable USB drive. |
| cannot write | {OS} can’t write to this drive right now. It may be read-only or still starting up. |
| cannot identify | {OS} can’t identify this drive reliably. |
| sector size | This drive uses a sector size the installer can’t write. |
| too small | Use a drive of 32 GB or larger. |
| too big image | The installer is larger than this drive. |

### 7.4 Space and environment problems

| Case | Text |
|---|---|
| not enough space, simple | The build needs {need} free. You have {free}. |
| Windows profile | The download and finished installer need about {need} in your Windows profile. You have {free}. |
| WSL free space | Free at least 40 GB in your WSL distribution before starting the build. |
| WSL host drive | WSL is stored on {drive}. It has {free} free. Allow at least {need} there before starting. |
| Clang | Install Clang 17 or newer in your default WSL 2 distribution, then check again. |
| Clang (Linux) | A required tool is missing. Install “clang” (version 17 or later) from your software app, then choose Check again. |

`{need}` and `{free}` are decimal GB with one decimal. Windows adds: **Allow about 90 GB across Windows and WSL.**

### 7.5 Next steps (fallback when the core sends none)

1. If Windows on the PC uses BitLocker, save its recovery key first: Windows can ask for it afterwards. Restart the PC and
   open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.
2. SATA mode: AHCI. Intel RAID mode works as it is. (If storage was Not yet: Switch the SATA mode to AHCI. This PC’s
   storage controller isn’t supported in its current mode.)
3. Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.
4. If it fails: plug the USB drive back into this computer, make the report here, and post the zip in
   #hardware-reports on the Discord.
5. The install onto the internal drive happens from the booted USB drive, not in this app.

## 8. Accessibility contract (all platforms)

- The sidebar row name is `Step {n} of 9, {name}, {current|complete|later}`. The list is named `Steps`.
- The headline is the level 1 heading and receives focus on each screen. The title bar caption is hidden from
  assistive technology (it duplicates the sidebar).
- Every control has a name equal to its visible text. Chips are announced with their spoken form (5.6) after the
  part name. A part row is read as `{label}, {name}, {detail}. {spoken verdict}.`
- Drive cards: `{name}, {size}, {location}, {volumes}, {selected|not selected|unavailable, {reason}}`.
- The bar announces its value on change at most every 10 percent, plus on every step change. Errors are announced
  immediately and focus moves to the error's primary button.
- Colour is never the only signal (chips have words, cards say Selected, the notice kind is stated by the first
  words: "Warning." only on Confirm).
- Minimum text contrast 4.5 to 1. Minimum control height 38, and the clickable area includes the focus ring gap.
- Everything works with the keyboard alone. Tab order is reading order. No keyboard trap, including in the license box.

## 9. Native, not same

What must follow the host OS. Everything not listed here follows this document.

### 9.1 Windows (WinUI 3, Windows App SDK)

| Area | Requirement |
|---|---|
| Window chrome | Extend into the title bar (`ExtendsContentIntoTitleBar`). The system caption buttons stay at the top right, transparent over `desk`, ink glyphs, hover `line`. Fixed size, no maximise. A 32 px drag area on top. |
| Keyboard | Tab and Shift+Tab, Enter on the focused button, Space on ticks, Esc as Back, Alt+F4 guarded during a write, F1 opens the FAQ. Access keys are not drawn (the pixel buttons have no underlined letters). |
| Accessibility | Narrator through UI Automation: `AutomationProperties.Name` on every control and picture, heading level 1 on the headline, live region on the progress line. High contrast: when the OS is in a high contrast theme, drop the custom colours, use system window and text colours, keep the 2 px borders. |
| DPI | Per monitor v2 (`app.manifest`). Snap hairlines and art to whole device pixels (section 4). Window size is in DIPs times the DPI of the monitor it opens on. |
| Privilege | `runas` (UAC consent). The consent dialog is the OS's. We show the Waiting state before and explain after refusal. Only the writer is elevated. |
| Menus | None. |
| Appearance | `RequestedTheme="Light"` for the app, so dialogs, scrollbars and text boxes are light. |
| Sleep | `SetThreadExecutionState` while building and writing. |
| Fonts | Fallback chain for non-Latin text after our faces: Segoe UI Variable, Segoe UI, Yu Gothic UI, Microsoft YaHei UI, Malgun Gothic, Nirmala UI, Leelawadee UI. |
| Files | The report saves to Downloads and `Show in Explorer` selects it. No file picker. |

### 9.2 macOS (SwiftUI)

| Area | Requirement |
|---|---|
| Window chrome | Hidden title bar with full size content (`.hiddenTitleBar`), the three window buttons stay at top left and the desk area keeps clear of them (40 pt top padding). Resizable, minimum 760 x 560. The close button is enabled except during a write. The zoom button stays. Window title string is `Anathema USB Installer` for Mission Control and the Window menu. |
| App menu | **Anathema**: About Anathema, Check for Updates… (runs the update check, shows the banner or `You have the latest version.` in a dialog), Hide Anathema (⌘H), Hide Others (⌥⌘H), Show All, Quit Anathema (⌘Q, guarded during a write with the same dialog as the close button). **File**: Close Window (⌘W). **Edit**: Undo, Redo, Cut, Copy, Paste, Select All (needed for the text fields). **Window**: Minimize (⌘M), Zoom, Bring All to Front. **Help**: Anathema FAQ, Installation Guide (open GitHub pages). No Settings item. |
| Keyboard | Standard shortcuts from the menus. Return is the default button (except License and Confirm), Esc is Back, Tab moves between controls. **Full Keyboard Access** is honoured: the red ring appears on every control when it is on. |
| Accessibility | VoiceOver labels per section 8 (`accessibilityLabel`, `accessibilityValue`, `.isHeader`, `.isSelected`). The headline is a header and takes VoiceOver focus on each screen (`NSAccessibility.post(.layoutChanged)`). Honour Increase Contrast (swap `line` for `ink`) and Reduce Motion (2.6). |
| Retina | Draw art with `interpolation(.none)` and the whole-pixel rule. 1x, 2x, 3x all supported. |
| Privilege | The system authorisation prompt (`do shell script … with administrator privileges`). Supply a prompt sentence where the OS allows: "Anathema needs to write the installer to your USB drive." The prompt is the OS's and is not skinned. |
| Appearance | `NSApp.appearance = NSAppearance(named: .aqua)` so the app stays light in Dark Mode, including text fields, scrollbars and alerts. |
| Sleep | `ProcessInfo.beginActivity` (idle system sleep disabled) while building and writing. |
| Fonts | Fallback: the system cascade (SF, PingFang, Hiragino, Apple SD Gothic Neo, Geeza Pro, Thonburi). Do not name a fixed fallback font. |
| Files | The report saves to `~/Downloads`. `Show in Finder` selects it. Gatekeeper: the app is signed and notarised so no "unidentified developer" prompt. |

### 9.3 Linux (GTK4)

| Area | Requirement |
|---|---|
| Window chrome | The toolkit's own title bar (client side on GNOME, the compositor's elsewhere). Title `Anathema USB Installer`. Close and minimise only, not maximisable above the content size. Do not draw our own title buttons. |
| Keyboard | Ctrl+Q and Ctrl+W (Ctrl+W and the window close button are blocked during a write, same dialog), Esc as Back, Return as the default button except License and Confirm, F1 opens the FAQ. Mnemonics are not drawn on the pixel buttons. |
| Accessibility | Orca through `GtkAccessible`: labels from section 8, roles (heading, checkbox, radio for drive cards, progress bar with value), live region on the progress line. Respect `gtk-enable-animations` as Reduce Motion. High contrast (`prefers-contrast: more`): swap `line` for `ink`. |
| Scaling | Integer and fractional scaling on Wayland, and `GDK_SCALE` on X11. Draw art with Cairo at the device scale and `CAIRO_FILTER_NEAREST`. |
| Privilege | polkit. `pkexec` launches the writer. Ship a policy action for the core so the dialog says "Anathema needs permission to write the installer to a USB drive" and not the raw command line. If already root, run directly. |
| Appearance | `gtk-application-prefer-dark-theme = false` and ignore the desktop colour scheme. Our CSS paints every widget, so scrollbars, entries and popovers must also be explicitly light. |
| Sleep | Inhibit idle and suspend through the GTK application inhibit call (portal in a sandbox) while building and writing. |
| Fonts | Fonts are registered with fontconfig for the process. Non-Latin falls back through fontconfig (Noto Sans, Noto Sans CJK, then whatever the system has). |
| Files | The report saves to `$XDG_DOWNLOAD_DIR` (or `~/Downloads`). `Show in Files` asks the file manager over `org.freedesktop.FileManager1.ShowItems`, falling back to opening the folder. |
| Packaging | AppImage or tarball update paths follow the existing update flow. |

### 9.4 Dialogs and prompts in one table

| Prompt | Who draws it |
|---|---|
| Administrator approval (UAC, macOS password, polkit) | The OS. We never imitate it. |
| Close during a write, Stop building, Known limitations, Add my hardware | Us, in the dialog style (5.13), using the OS's modal window so focus and screen readers work. |
| Anything that opens a link | The default browser, after the link is checked to be on `github.com`. |

### 9.5 Light only, and why

The brand is light only on all three systems. Reasons:

1. The identity is ink on paper: a grey desk, a white window, black one pixel rules and a hard black shadow. In dark
   mode the shadow disappears and the rules and pixel art lose their edge. A second set of art and tokens for dark
   would double the work for a one shot tool people use for under an hour.
2. The installer is a one time task. A person opens it once. Dark mode preference matters most for things people stare
   at daily.
3. The illustration is drawn as a paper object (white case, black outline). It would need a redesign.
4. Dark mode adds the risk of a half dark window (OS controls dark, ours light), which is worse than a consistent
   light one.

What light only requires: force the light appearance on the whole process (9.1 to 9.3), so native controls such as
scrollbars, context menus, text selection and OS dialogs opened by the app are light too. **High contrast and Increase
Contrast override the brand**: those users get stronger borders and system colours (section 8 and 9).

### 9.6 Scaling and size

Layout is in points (macOS), DIPs (Windows) and logical px (Linux). At 100, 125, 150, 200 and 300 percent nothing
clips: text wraps, the body scrolls. Large text settings (Windows text scaling, macOS and GNOME text size) scale
text up to 200 percent: widths of fixed columns (part label 104, chip 102, sidebar) grow with the text and the
sidebar may collapse to the 176 width.

### 9.7 Non-Latin text

Our three faces cover Latin (Garamond also Greek). Drive names, volume names and hardware names can be in any
script. Rules: the fallback font is the OS's choice (9.1 to 9.3), at the same nominal size, line height 1.4 for those
runs so tall scripts are not clipped, never synthesised bold. User names are ASCII only (CONTRACT.md). The UI text
itself is English in this edition. Strings are looked up through one table per app so they can be translated later
without touching layout, and layouts must allow 40 percent longer text.

## 10. Checking the apps against this file

Each app has a mock run (`--mock`) and a snapshot mode that writes one PNG per screen and state. The review is: set
the three side by side per screen, same window size, and compare layout, strings and states. Differences must be
only those in section 9. The contrast pairs in 2.1 are a unit test in each app.

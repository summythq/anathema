# UX audit of the three installers

An audit of every screen and state of the Windows, macOS and Linux installer apps, done before `DESIGN.md` was
finalised. Every fix found is folded into `DESIGN.md` (section numbers in brackets). Fixes are numbered F01 and up.
The retro brand (pixel type, serif voice, hard shadows, one bit art) is the point and is not up for "cleaning up".

## Method

Review passes, in order:

1. **User-facing text** (the `user-facing-ux` rules): no developer wording, every error has a plain message and an
   action, every wait says what is happening and roughly how long, every empty state has a next step, the grandma test.
2. **Critique**: Nielsen's 10 heuristics scored 0 to 4 per screen (40 maximum, most real interfaces score 20 to 32),
   an anti-pattern check, and three personas: **Sam**, a first-time PC user who has never opened a boot menu, **Vic**, a
   hackintosh veteran who wants detail and speed, and **Rae**, a screen reader user (Narrator, VoiceOver, Orca).
3. **Typography, spacing, states** (`impeccable`, `polish`): type scale, rhythm, alignment, hover, pressed, focus,
   disabled, loading, error, success, motion.
4. **High end visual design**: applied only where it does not fight the brand. Its bans on instant state changes and
   hard shadows contradict the brand, so they do not apply. What did apply: restraint, one clear primary action per
   screen, generous rhythm, no decoration without a job.

Scores are the best of the three apps today, then the score once the design is followed. "AI slop" check for the
brand itself: not generic (the pixel face, the condensed serif, a hand built one bit computer and a hard shadow are
recognisable and intentional). Verdict: pass, nothing to soften.

## Cross cutting findings

| Fix | Finding | Resolution |
|---|---|---|
| F01 | Developer wording reached the body: the Windows black log box with raw lines (`Preparation.cs` activity), raw exception text in the retry body, core `warn` lines inside a box on macOS and Linux. Lines like `m27aot: ... exit Some(1)` must never be body text. | Raw `log` and `warn` go to a closed Details control with a count. The body shows a plain summary. [5.7, 5.9] |
| F02 | Windows failures show `e.Message` and a Try again button, with no plain explanation. | One error panel for every failure (message, next step, one action, Details). [5.10] |
| F03 | The fallback message told people to "make a report on the last screen", which is not reachable when the failure is on screen 4. | Fallback points to `Copy details` and the Discord. Details has a `Copy details` link. [5.9, 7.1] |
| F04 | Three words for the same thing ("stick", "USB", "disk") and "drive", "device", "image". | One term: USB drive. The built thing is "the installer". [1] |
| F05 | Failure table missed offline, timeout, drive removed, and WSL not ready. | Added `network`, `timeout`, `drive-gone`, `wsl`. [7.1] |
| F06 | Step titles came straight from the core and could be technical. | Fixed map from step id to a plain title, unknown id is `Working…`. [7.2] |
| F07 | Eleven Garamond sizes (18 to 34 in ones and twos) and seven Pixelify sizes, so rhythm drifted. | Seven and six sizes. [2.3] |
| F08 | Odd spacing (9, 11, 13, 17) and different gaps between the apps. | Spacing scale 2, 4, 8, 12, 16, 20, 24, 32. [2.4] |
| F09 | Focus: Windows system ring, macOS red ring at 7 px, Linux only on the tick box. | One red 2 px ring, 3 px gap, keyboard only. [2.5] |
| F10 | macOS had no hover, Linux hover `#EDEDED` and disabled `#6B6B6E` were not tokens. | One state table. [2.5] |
| F11 | Disabled and selected relied on colour alone in places. | Words (`Selected`, `Unavailable`) and a tick. [2.5, 5.11] |
| F12 | Motion was default framework animation (Windows progress bar) with no reduced motion handling. | Hard cuts, one stepping bar, static when Reduce Motion is on. [2.6] |
| F13 | Three different close dialogs and three styles of modal. | One dialog style and one wording per case. [5.13, 6] |
| F14 | Closing during a write: macOS offered "Close anyway" (leaves a half written drive), Linux and Windows blocked. | Block on all three, one button `Keep writing`. [6.8] |
| F15 | macOS quit cancelled a running build without asking. | `Stop building?` dialog on close and quit. [6.5] |
| F16 | Native controls could turn dark in a dark OS (scrollbars, dialogs, text boxes). | Light forced on the whole process. [9.5] |
| F17 | High contrast and Increase Contrast ignored. | Required, with the swap rule. [8, 9] |
| F18 | Screen readers were not moved to a new screen (macOS hid the headline from VoiceOver, the caption duplicated the sidebar). | Headline is the heading and takes focus, caption is hidden. [8] |
| F19 | Progress had no live region, so Narrator, VoiceOver and Orca stayed silent during an hour long wait. | Announce every 10 percent and each step. [8] |
| F20 | Windows line height 1.17 clips tall scripts used by drive names. | 1.4 for fallback script runs. [9.7] |
| F21 | Windows draws the art in a scaled Viewbox, which blurs at 125 and 150 percent, hairlines blur too. | Whole device pixel cells and hairlines. [4, 2.4] |
| F22 | Window titles were `Anathema USB Installer` and `Anathema`. | One title. [9] |
| F23 | Version only on macOS and Linux, OS and beta only on Windows. | Both, two lines. [3] |
| F24 | Windows had no update banner. The fallback text said "could not be installed here" without saying what to do. | Banner added, fallback text says why the page opened. [5.8] |
| F25 | Windows Preview desktop pointed at two images that are not in the repository. | Ship real screenshots. [6.1] |

## Scores per screen

Heuristics are Nielsen 1 to 10: status, real world match, control and freedom, consistency, error prevention, recognition,
efficiency, minimal design, error recovery, help. Totals out of 40.

### 1 Welcome

Score now **26** (Windows) / **21** (macOS, Linux). After **35**.

| Persona | Red flag |
|---|---|
| Sam | macOS and Linux open on a wall of limitations before anything friendly. No picture, no sense of what is about to happen. |
| Vic | Wants to see the limits. Has to find them. |
| Rae | Illustration label said "stick". |

| Fix | Issue | Resolution |
|---|---|---|
| F26 | macOS and Linux open on a bullet list of what does not work. | The Windows welcome: illustration, three needs, one honest note, then links. Limits live one click away. [6.1] |
| F27 | The second "Before you begin" item was Windows only (WSL). | Platform item, and on macOS and Linux it previews the one password prompt so it is not a surprise. [6.1] |
| F28 | No state for a missing helper (Windows threw into a retry body). | Welcome notice, Begin disabled, link to download. [6.1] |
| F29 | Dialog titled "Beta 1 limitations". | `What does not work yet`. [6.1] |
| F30 | Three different fallback lists. | One merged list. [6.1] |
| F31 | `Next` on the first screen. | `Begin`. [6] |

### 2 Check this PC

Score now **27** (macOS) / **24** (Windows, Linux). After **35**.

| Persona | Red flag |
|---|---|
| Sam | Windows disables Next on an unsupported PC and says nothing. Sam does not know why or what to do. |
| Vic | Technical ids were in a tooltip, unreachable by keyboard. |
| Rae | The tooltip is invisible to a screen reader. |

| Fix | Issue | Resolution |
|---|---|---|
| F32 | Blocked with no explanation (Windows). | Warning notice with the next step (build for another PC). [6.2] |
| F33 | A wait with no time hint ("Reading hardware from Windows…"). | `This takes a few seconds.` [6.2] |
| F34 | Technical data in tooltips. | Details per row. [5.9, 6.2] |
| F35 | macOS and Linux open the browser on Add my hardware without saying what is sent. | Consent dialog with wording about what GitHub receives. [6.2] |
| F36 | Linux shows `Verdicts come from the Anathema hardware database.` (a developer line). | Removed. [6.2] |
| F37 | No empty state when the hardware read returns nothing. | Error panel with `Try again` and a way past it. [6.2] |
| F38 | No Rescan on macOS and Linux. | Rescan link. [6.2] |
| F39 | `unknown` and `Untested` both used. | `Untested`. [5.6] |

### 3 License

Score now **28**. After **34**.

| Persona | Red flag |
|---|---|
| Sam | The build id `26C5056a` is shown as if it matters. |
| Rae | The license box must be a keyboard stop and be named. |

| Fix | Issue | Resolution |
|---|---|---|
| F40 | Loading line had no duration. | `This takes a few seconds.` [6.3] |
| F41 | Build id in bold at the same weight as the product name. | `macOS 27.3` bold, the id in small mono. [6.3] |
| F42 | A failed license read was a retry body on Windows. | `license` row of the table. [7.1] |

Kept: Agree is not the default button, so Return never accepts (from macOS and the contract).

### 4 Account

Score now **24** (Windows) / **26** (macOS, Linux). After **34**.

| Persona | Red flag |
|---|---|
| Sam | "Your password goes to the local builder through standard input." Sam has no idea what that means. "Kernel kit from a pinned mirror" likewise. "Control characters". |
| Vic | Fine, wants to move on. |
| Rae | Errors that appear per keystroke interrupt the reader. |

| Fix | Issue | Resolution |
|---|---|---|
| F43 | "through standard input". | `Your password stays on this PC. It is never saved or logged.` [6.4] |
| F44 | "kernel kit comes from a pinned mirror". | `Most of it is the macOS download from Apple.` [6.4] |
| F45 | "without control characters". | `Use at least 4 characters.` [6.4] |
| F46 | Validation on every keystroke (red while mid-word). | Validate after 600 ms of quiet or on leaving the field. [6.4] |
| F47 | Layout jumped when a problem appeared (Windows). | Reserved line. [5.5, 6.4] |
| F48 | Free space shown as a bare problem or nothing. | `You have X free. The build needs about Y.` [6.4] |
| F49 | `Check again` was a default button, so Return re-ran the check instead of moving on. | A footer link. [6.4] |
| F50 | Two long intro sentences. | Title plus one supporting line. [6.4] |

### 5 Download & build

Score now **25** (Windows) / **29** (macOS). After **36**.

| Persona | Red flag |
|---|---|
| Sam | Windows shows a thin bar and, once warnings come in, a black box of text. No time estimate. Sam assumes it hung. |
| Vic | Wants the log. It exists but should be behind Details. |
| Rae | An hour of silence. |

| Fix | Issue | Resolution |
|---|---|---|
| F51 | Black log box in the body. | Details. [5.7] |
| F52 | Windows has no step list or estimate. | Checklist and `about N minutes left`. [5.7] |
| F53 | "Image verified" (jargon). | `Installer ready  /  {size}`. [6.5] |
| F54 | Cancel and resume were described differently in each app. | One note: what is kept, and that the password is asked again. [6.5] |
| F55 | No expectation of size or time at the start. | `The first download is about 19 GB. This can take a while.` [6.5] |
| F56 | Windows bar 8 px, macOS 24 px, Linux 20 px. | The hard 24 px bar. [5.7] |
| F57 | Indeterminate bar used platform animation. | One stepping block, static in Reduce Motion. [2.6] |
| F58 | macOS Resume implied the password was still held. | `Back to account`, since it is wiped. [6.5] |

### 6 Choose a USB drive

Score now **23** (macOS, Linux) / **27** (Windows). After **35**.

| Persona | Red flag |
|---|---|
| Sam | macOS and Linux hide drives that do not qualify. A 16 GB stick just does not appear and Sam cannot tell why. |
| Vic | Cannot reach an external SSD that reports as fixed on Windows. |
| Rae | Cards need selected state announced. |

| Fix | Issue | Resolution |
|---|---|---|
| F59 | Ineligible drives hidden with no reason (macOS, Linux). | Listed as `Unavailable` with the reason. [5.11, 7.3] |
| F60 | List only refreshed on a button. | Refreshes by itself, Rescan stays. [6.6] |
| F61 | Windows cannot choose an internal drive, while the contract allows it. | `Show internal drives (advanced)` everywhere, with extra warning on Confirm. [6.6, 6.7] |
| F62 | Empty state said what to do on one app only. | `No USB drives found. Plug in...` on all. [6.6] |
| F63 | Selection was border colour only (Windows) or a square (macOS). | The word `Selected` plus the border. [5.11] |
| F64 | "This device is protected." | Reason table. [7.3] |

### 7 Confirm

Score now **29** (macOS) / **27** (Windows, Linux). After **36**.

| Persona | Red flag |
|---|---|
| Sam | Typing a long model name exactly is hard. Nothing says it is case sensitive. |
| Vic | Good, wants to see what is on the drive. |
| Rae | The warning must be read before the field. |

| Fix | Issue | Resolution |
|---|---|---|
| F65 | Windows does not say what is on the drive. | `On it now: ...` line. [6.7] |
| F66 | No hint on exact matching. | `Type it exactly, including capitals and spaces.` [6.7] |
| F67 | The admin sentence said "Windows" in the shared copy. | `{ADMIN_PROMPT}` per OS. [6.7] |
| F68 | Erase has the ring and a Return default on one app. | No default, danger style, disabled until valid. [6, 5.1] |
| F69 | The tick was a long legal sentence. | Shorter, same meaning. [6.7] |

Kept: the three stage safety (tick, exact name, re-read before write) and the red button.

### 8 Write & verify

Score now **27** (macOS) / **24** (Windows). After **35**.

| Persona | Red flag |
|---|---|
| Sam | After a failure the three apps say different things about whether the drive is usable. |
| Rae | Waiting for the OS prompt is silent. |

| Fix | Issue | Resolution |
|---|---|---|
| F70 | Waiting state existed on macOS and Linux only. | On all three. [6.8] |
| F71 | Partial write guidance only on Windows. | On all failed states. [6.8] |
| F72 | Done appeared at once, with no moment to see 100 percent. | One second at 100 percent, then Done. [6.8] |

### 9 Done

Score now **27** (macOS) / **24** (Windows). After **35**.

| Persona | Red flag |
|---|---|
| Sam | "passed readback verification". |
| Vic | Wants the report. Windows has none. |
| Rae | Numbers read as "zero one". |

| Fix | Issue | Resolution |
|---|---|---|
| F73 | "readback verification" (jargon). | `{name} is written and checked.` [6.9] |
| F74 | No report on Windows. | `Make a report` and a reveal link. [6.9] |
| F75 | Nothing says it is safe to unplug. | `You can unplug it now.` [6.9] |
| F76 | "Booting and installing on your hardware are still untested." | `The drive was checked, but we haven’t tested booting on your hardware yet.` [6.9] |
| F77 | Reveal label said Finder everywhere. | `{REVEAL}` per OS. [6.9] |

## Preview desktop and USB drives pages

Preview desktop is Windows only today. It is the best place for Sam to see what they are working towards, so it is
kept and given to all three (F25, F26). The read-only USB drives page lets Sam check a drive before committing
to an hour long build. Kept for all three.

## Totals

Fixes F01 to F77: **77**. Average score now 26 out of 40, after 35. The remaining gap to 40 is real:
a build that runs for an hour will never feel instant, and the confirm step must stay deliberately slow.

# Third-party code

## ACPICA 20260930

`tools/m27/kext/AnathemaACPIPlatform/acpica/` is Intel's ACPI Component Architecture, release 20260930
(https://github.com/acpica/acpica). It is dual licensed (BSD-3-Clause OR GPL-2.0-only, or Intel's own
licence in the longer headers). Anathema uses it under the BSD licence; every file keeps its header, and
the BSD text is in `acpica/LICENSE.BSD-3-Clause`.

Copyright (c) 1999 - 2026, Intel Corp. All rights reserved.

Changes from the release: only `include/platform/acmacosx.h` is replaced, with a configuration for the XNU
kernel. The compiler, tools, debugger, disassembler and `resources/rsdump.c` are not included.

The binary built from it must be distributed with the notice and disclaimer in `acpica/LICENSE.BSD-3-Clause`.

## Installer fonts

The installer apps (`installers/linux/fonts/`) ship three typefaces, each under the SIL Open Font License 1.1 with its
licence text beside the font file:

- EB Garamond, Copyright 2017 The EB Garamond Project Authors (https://github.com/octaviopardo/EBGaramond12),
  `OFL-eb-garamond.txt`. `EBGaramondCond.ttf` is the same outlines scaled to 80 percent in width and renamed
  "EB Garamond Cond", as the licence requires for a modified version.
- Pixelify Sans, Copyright 2021 The Pixelify Sans Project Authors (https://github.com/eifetx/Pixelify-Sans),
  `OFL-pixelify-sans.txt`.
- Martian Mono, Copyright 2020 The Martian Mono Project Authors (https://github.com/evilmartians/mono),
  `OFL-martian-mono.txt`.

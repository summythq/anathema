# Optional boot graphic

Use a 128 by 128 grayscale image with one byte per pixel, black at zero
and white at 255. Store the 16,384 bytes in row order without a header.
To render the Apple glyph locally, install Pillow and run this from the
repository root with your macOS 27 system tree mounted at `$ROOT`.

```sh
python3 tools/m27/make-boot-logo.py "$ROOT/System/Library/Fonts/Helvetica.ttc" xlogo.raw
```

Place the generated file at `/anathema/xlogo.raw` on the EFI volume and
remove the standalone `-v` argument from `/anathema/xargs.txt`. Keep
`serial=3` if you need serial diagnostic output. Keep the generated file
local. No font or artwork is required to build the loader.

xboot centers the image on black before the final handoff pause. Earlier
firmware and loader messages may still be visible. The kernel takes over
the display and controls any progress indicator. Add `-v` back to keep
the diagnostic bands. Missing, all-black or incorrectly sized images
leave the diagnostic path active.

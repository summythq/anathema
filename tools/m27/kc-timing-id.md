# Kernel collection patch: IONDRV boot-mode timing ID

`IONDRVFramebuffer::getTimingInfoForDisplayMode` pre-fills its `VDTimingInfoRec` with the compiler's 0xAA
pattern and sets only `csTimingFormat = 'decl'`. `IOBootNDRV` answers `cscGetModeTiming` without setting
`csTimingData`, so the boot display mode's Apple timing ID came out as 0xAAAAAAAA (`AID` in `IOFBConfig`).

Patch (both sites in the collection, `xkc_wr2.bin` -> `xkc_wr3.bin`): the initializer
`48 b8 6c 63 65 64 aa aa aa aa` (`movabsq $0xAAAAAAAA6465636C`) becomes `48 b8 6c 63 65 64 00 00 00 00`, so the
timing ID is 0 (`kIOTimingIDInvalid`). Verified: `AID` is gone from `IOFBConfig`. It did not by itself make
27's WindowServer draw.

# dma-probe: where does macOS put DMA memory that was asked for "below 4 GiB"?

A test driver, never shipped. Every start asks for 64 blocks in each of twelve ways (size, contiguous or not, 32 or 31 bit
mask, alignment, a 32 bit IODMACommand), holds them, and publishes how many ended above the limit and the lowest and highest
address. Rule for our drivers and the reason: `tools/m27/kext/shared/dma_low.h`.

    tools/m27/kext/portable/build.sh tools/m27/test/dma-probe       # AnathemaDmaProbe.kext
    # link it into a TEST collection, boot with more than 4 GiB of memory, then in macOS:
    ioreg -r -c AnathemaDmaProbe -d 1 -l | grep above | sort

It runs again with `kmutil unload` and `kmutil load` (needs OSMutableSegmentCopy in its Info.plist): what the first pages
are handed out from right after a boot is not what is left an hour later.

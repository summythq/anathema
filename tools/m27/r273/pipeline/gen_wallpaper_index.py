#!/usr/bin/env python3
"""Generate the user's wallpaper store Index.plist: a static Golden Gate picture through the image extension, and
Apple's "Hello" as the screen saver.

usage: gen_wallpaper_index.py OUT

Same content as fix273wn's Index.plist (decoded and checked against it): the image extension decodes `Configuration`
as WallpaperImageCore.ImageWallpaperConfiguration {placement: Int32 (4 = FillScreen), backgroundColor: {components,
colorSpace: bplist of CGColorSpaceCopyPropertyList}} when `Files` is non-empty. The VM can't render aerials (no GPU,
no network), so the default aerial must be replaced. No host data (paths, bookmarks) is involved.
An image is no screen saver: without an `Idle` choice the idle screen falls back to Apple's video, decoded on the
processor (2.8 cores) for as long as nobody is there. System Settings writes the same shape and replaces it.
"""
import datetime, plistlib, sys

# 27's default look (Golden Gate) as a still: the 3840x2160 jpg the aerial ships as its poster frame. Electric Blue
# was here before, which is why the desktop was usually blue. Either way WallpaperAgent gives the extension 30 s, and
# under the cpus=1 login load it often loses that race; the Dock's later setDisplaySpacesInfo rebuild then succeeds,
# so allow 4 to 5 min for the picture on a cold boot.
PICTURE = 'file:///System/Library/Wallpapers/.default/DefaultAerial.jpg'
SAVER = 'file:///System/Library/ExtensionKit/Extensions/Hello.appex'


def bpl(v):
    return plistlib.dumps(v, fmt=plistlib.FMT_BINARY)


def choice(provider, cfg, files):
    opts = bpl({'values': {'placement': {'picker': {'_0': {'id': 'FillScreen'}}}}})
    when = datetime.datetime(2026, 12, 6, 22, 0, 0)
    return {'Content': {'Choices': [{'Configuration': cfg, 'Files': files, 'Provider': provider}],
                        'EncodedOptionValues': opts, 'Shuffle': '$null'},
            'LastSet': when, 'LastUse': when}


def content():
    image = bpl({'placement': 4,
                 'backgroundColor': {'components': [0.2549019607843137, 0.4117647058823529, 0.6666666666666666, 1.0],
                                     'colorSpace': bpl('kCGColorSpaceGenericRGB')}})
    return {'Desktop': choice('com.apple.wallpaper.extension.image', image, [{'relative': PICTURE}]),
            'Idle': choice('com.apple.wallpaper.choice.screen-saver', bpl({'module': {'relative': SAVER}}), []),
            'Type': 'individual'}


def main():
    out = sys.argv[1]
    d = {'AllSpacesAndDisplays': content(), 'Displays': {}, 'Spaces': {}, 'SystemDefault': content()}
    open(out, 'wb').write(bpl(d))
    print('wrote', out)


if __name__ == '__main__':
    main()

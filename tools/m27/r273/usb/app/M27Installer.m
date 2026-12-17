// M27Installer: "Install macOS 27 (anathema beta)". Programmatic Cocoa, no nib, x86_64.
// Runs as root inside the console user's GUI session (started by the m27.installer LaunchDaemon).
// Lists candidate internal disks, asks the user to type the disk id, then runs
//   /bin/sh /usr/local/m27/install-to-disk.sh diskN
// and shows its output live.
// --dry-run (or M27_DRYRUN=1): never touches a disk; the script is run with --dry-run (prints only),
//   the root disk is listed (flagged) instead of excluded, Restart does nothing.
// SAFETY GATE (GateOK below, runs first, no flag or env var overrides it): only on the real anathema 27.3 stick.
#include <sys/mount.h>
#import <Cocoa/Cocoa.h>
#include <sys/utsname.h>
#include <sys/sysctl.h>

static BOOL gDry = NO;
static NSString *gScript = @"/usr/local/m27/install-to-disk.sh";
static NSString *const kLogPath = @"/var/log/m27-install.log";
static NSString *const kStartedPath = @"/var/run/m27-install-started";
static const unsigned long long kMinBytes = 64000000000ULL;

#pragma mark - diskutil helpers

static NSData *RunTool(NSString *path, NSArray *args);
static NSDictionary *DiskutilPlist(NSArray *args);
static NSString *StrOf(id v);

static NSData *RunTool(NSString *path, NSArray *args) {
  NSTask *t = [NSTask new];
  t.executableURL = [NSURL fileURLWithPath:path];
  t.arguments = args;
  NSPipe *p = [NSPipe pipe];
  t.standardOutput = p;
  t.standardError = [NSFileHandle fileHandleWithNullDevice];
  NSError *err = nil;
  if (![t launchAndReturnError:&err]) return nil;
  NSData *d = [p.fileHandleForReading readDataToEndOfFile];  // read before wait: avoids pipe-full deadlock
  [t waitUntilExit];
  return d;
}

static NSDictionary *DiskutilPlist(NSArray *args) {
  NSData *d = RunTool(@"/usr/sbin/diskutil", args);
  if (!d.length) return nil;
  id o = [NSPropertyListSerialization propertyListWithData:d options:NSPropertyListImmutable format:NULL error:NULL];
  return [o isKindOfClass:[NSDictionary class]] ? o : nil;
}

static NSString *StrOf(id v) { return [v isKindOfClass:[NSString class]] ? v : @""; }

// whole physical disks backing the running root (APFS physical stores of /, else ParentWholeDisk)
static NSSet *RootDisks(void) {
  NSMutableSet *s = [NSMutableSet set];
  NSDictionary *info = DiskutilPlist(@[ @"info", @"-plist", @"/" ]);
  NSArray *stores = info[@"APFSPhysicalStores"];
  for (NSDictionary *st in [stores isKindOfClass:[NSArray class]] ? stores : @[]) {
    NSString *store = StrOf(st[@"APFSPhysicalStore"]);
    if (!store.length) continue;
    NSString *whole = StrOf(DiskutilPlist(@[ @"info", @"-plist", store ])[@"ParentWholeDisk"]);
    if (whole.length) [s addObject:whole];
  }
  if (!s.count && StrOf(info[@"ParentWholeDisk"]).length) [s addObject:info[@"ParentWholeDisk"]];
  return s;
}

static NSString *HumanSize(unsigned long long b) {
  return [NSByteCountFormatter stringFromByteCount:(long long)b countStyle:NSByteCountFormatterCountStyleDecimal];
}

static NSString *FriendlyContent(NSString *content) {
  if ([content isEqualToString:@"EFI"]) return @"Startup";
  if ([content isEqualToString:@"Apple_APFS"]) return @"Mac";
  return content;
}

// what the confirmation says is erased: the volume names that can be read, and how many partitions have none
static NSString *Erases(NSArray *names, NSUInteger unnamed) {
  NSString *u = unnamed == 1 ? @"1 partition whose name we can't read"
                             : [NSString stringWithFormat:@"%lu partitions whose names we can't read", (unsigned long)unnamed];
  if (!names.count) return unnamed ? u : @"the whole disk (no partitions found)";
  NSString *n = [names componentsJoinedByString:@", "];
  return unnamed ? [NSString stringWithFormat:@"%@, and %@", n, u] : n;
}

// APFS physical store partitions (diskNsM) of the container that holds /
static NSSet *RootStores(void) {
  NSMutableSet *s = [NSMutableSet set];
  NSArray *stores = DiskutilPlist(@[ @"info", @"-plist", @"/" ])[@"APFSPhysicalStores"];
  for (NSDictionary *st in [stores isKindOfClass:[NSArray class]] ? stores : @[]) {
    NSString *store = StrOf(st[@"APFSPhysicalStore"]);
    if (store.length) [s addObject:store];
  }
  return s;
}

// returns array of dicts: id, model, size (NSNumber), sizeText, kind, contents, erases, isRoot, isPartition
// (and esp, the startup partition that is erased with it, for a partition)
static NSArray *CandidateDisks(NSString **note) {
  unsigned long long minBytes = kMinBytes;
  NSSet *roots = RootDisks();
  if (!roots.count && !gDry) {
    if (note) *note = @"Could not work out which disk holds the running system, so no disk is offered (refusing to guess).";
    return @[];
  }
  NSDictionary *phys = DiskutilPlist(@[ @"list", @"-plist", @"physical" ]);
  NSDictionary *all = DiskutilPlist(@[ @"list", @"-plist" ]);
  // map APFS physical store id -> volume names, so APFS partitions show what is inside
  NSMutableDictionary *volsByStore = [NSMutableDictionary dictionary];
  for (NSDictionary *e in all[@"AllDisksAndPartitions"]) {
    NSMutableArray *names = [NSMutableArray array];
    for (NSDictionary *v in e[@"APFSVolumes"] ?: @[]) if (StrOf(v[@"VolumeName"]).length) [names addObject:v[@"VolumeName"]];
    for (NSDictionary *ps in e[@"APFSPhysicalStores"] ?: @[]) volsByStore[StrOf(ps[@"DeviceIdentifier"])] = names;
  }
  NSSet *rootStores = RootStores();
  // the stick ESP: the EFI partition on the disk backing /. A target partition's ESP must not be it and not be smaller.
  NSString *stickESP = nil; unsigned long long stickESPSize = 0;
  for (NSDictionary *d in phys[@"AllDisksAndPartitions"]) {
    if (![roots containsObject:StrOf(d[@"DeviceIdentifier"])]) continue;
    for (NSDictionary *p in d[@"Partitions"] ?: @[])
      if (!stickESP && [StrOf(p[@"Content"]) isEqualToString:@"EFI"]) { stickESP = StrOf(p[@"DeviceIdentifier"]); stickESPSize = [p[@"Size"] unsignedLongLongValue]; }
  }
  NSMutableArray *out = [NSMutableArray array];
  for (NSDictionary *d in phys[@"AllDisksAndPartitions"]) {
    NSString *ident = StrOf(d[@"DeviceIdentifier"]);
    if (!ident.length) continue;
    BOOL isRoot = [roots containsObject:ident];
    NSDictionary *info = DiskutilPlist(@[ @"info", @"-plist", ident ]);
    if (![info[@"WholeDisk"] boolValue]) continue;
    // Partition targets: erase only one partition, its ESP is the EFI partition right before it. Allowed on the very disk
    // that holds the running system (stick and target share one disk), never the stick's own APFS store or ESP.
    if (stickESP.length) {
      NSString *dmodel = StrOf(info[@"MediaName"]);
      if (!dmodel.length) dmodel = StrOf(info[@"IORegistryEntryName"]);
      if (!dmodel.length) dmodel = @"(unknown)";
      NSArray *plist = d[@"Partitions"] ?: @[];
      for (NSUInteger i = 1; i < plist.count; i++) {
        NSDictionary *p = plist[i], *prev = plist[i - 1];
        NSString *pid = StrOf(p[@"DeviceIdentifier"]), *content = StrOf(p[@"Content"]);
        if (!pid.length || [content isEqualToString:@"EFI"] || [rootStores containsObject:pid]) continue;
        if (![StrOf(prev[@"Content"]) isEqualToString:@"EFI"]) continue;
        // an Apple_APFS-typed partition with no container is claimed by the APFS driver and cannot be erased
        // (install-to-disk.sh refuses it): don't offer it
        if ([content isEqualToString:@"Apple_APFS"] && !volsByStore[pid]) continue;
        NSString *eid = StrOf(prev[@"DeviceIdentifier"]);
        if (!eid.length || [eid isEqualToString:stickESP] || [prev[@"Size"] unsignedLongLongValue] < stickESPSize) continue;
        unsigned long long psize = [p[@"Size"] unsignedLongLongValue];
        if (psize < minBytes) continue;
        NSDictionary *pinfo = DiskutilPlist(@[ @"info", @"-plist", pid ]);
        if (pinfo && ([pinfo[@"WholeDisk"] boolValue] || [StrOf(pinfo[@"VirtualOrPhysical"]) isEqualToString:@"Virtual"])) continue;
        NSString *pname = StrOf(p[@"VolumeName"]);
        NSArray *vols = volsByStore[pid];
        if (!pname.length && vols.count) pname = [vols componentsJoinedByString:@", "];
        BOOL internal = [info[@"Internal"] boolValue];
        NSString *esp = [NSString stringWithFormat:@"%@, %@", eid, HumanSize([prev[@"Size"] unsignedLongLongValue])];
        [out addObject:@{
          @"id" : pid,
          @"model" : [NSString stringWithFormat:@"%@ \u2014 partition %@", dmodel, pname.length ? pname : FriendlyContent(content)],
          @"size" : @(psize),
          @"sizeText" : HumanSize(psize),
          @"kind" : [NSString stringWithFormat:@"%@ partition", internal ? @"internal" : @"external"],
          @"contents" : [NSString stringWithFormat:@"Erases %@ %@%@ and the startup partition before it (%@)", pid,
                         FriendlyContent(content), pname.length ? [NSString stringWithFormat:@" \"%@\"", pname] : @"", esp],
          @"erases" : Erases(pname.length ? @[ pname ] : @[], pname.length ? 0 : 1),
          @"esp" : esp,
          @"isRoot" : @NO, @"isPartition" : @YES,
        }];
      }
    }
    if (isRoot && !gDry) continue;
    unsigned long long size = [(info[@"TotalSize"] ?: d[@"Size"]) unsignedLongLongValue];
    if (size < minBytes) continue;
    NSString *model = StrOf(info[@"MediaName"]);
    if (!model.length) model = StrOf(info[@"IORegistryEntryName"]);
    if (!model.length) model = @"(unknown)";
    BOOL internal = [info[@"Internal"] boolValue];
    BOOL removable = [info[@"RemovableMedia"] boolValue] || [info[@"Removable"] boolValue] || [info[@"Ejectable"] boolValue];
    NSMutableArray *parts = [NSMutableArray array], *names = [NSMutableArray array];
    NSUInteger unnamed = 0;
    for (NSDictionary *p in d[@"Partitions"] ?: @[]) {
      NSString *pid = StrOf(p[@"DeviceIdentifier"]), *name = StrOf(p[@"VolumeName"]), *content = StrOf(p[@"Content"]);
      NSArray *vols = volsByStore[pid];
      if (!name.length && vols.count) name = [vols componentsJoinedByString:@", "];
      if (name.length) [names addObject:name]; else unnamed++;
      [parts addObject:[NSString stringWithFormat:@"%@ %@%@", pid, FriendlyContent(content), name.length ? [NSString stringWithFormat:@" \"%@\"", name] : @""]];
    }
    NSString *kind = [NSString stringWithFormat:@"%@%@", internal ? @"internal" : @"external", removable ? @", removable" : @""];
    if (isRoot) kind = @"RUNNING SYSTEM";
    [out addObject:@{
      @"id" : ident, @"model" : model, @"size" : @(size),
      @"sizeText" : HumanSize(size), @"kind" : kind,
      @"contents" : parts.count ? [parts componentsJoinedByString:@"; "] : @"(no partitions)",
      @"erases" : Erases(names, unnamed),
      @"isRoot" : @(isRoot), @"isPartition" : @NO,
    }];
  }
  [out sortUsingComparator:^NSComparisonResult(NSDictionary *a, NSDictionary *b) {
    return [a[@"id"] compare:b[@"id"] options:NSNumericSearch];
  }];
  return out;
}

#pragma mark - safety gate

// GATE: real x86_64 hardware (not Apple Silicon, not Rosetta), macOS 27.3, installer-mode marker present,
// root volume named M27. Returns nil when everything holds, else the reason. Nothing can override it.
static NSString *GateFailure(void) {
  // ask the CPU itself: anathema's userland may call itself arm64. A real Apple chip has no x86 vendor string.
  char vendor[16] = {0}; size_t len = sizeof vendor - 1;
  BOOL x86 = NO;
  if (sysctlbyname("machdep.cpu.vendor", vendor, &len, NULL, 0) == 0 && vendor[0]) {
    x86 = strcmp(vendor, "GenuineIntel") == 0 || strcmp(vendor, "AuthenticAMD") == 0;
  } else {
    char brand[128] = {0}; size_t blen = sizeof brand - 1;
    x86 = sysctlbyname("machdep.cpu.brand_string", brand, &blen, NULL, 0) == 0 && (strstr(brand, "Intel") || strstr(brand, "AMD"));
  }
  if (!x86) return @"This computer does not have a 64-bit Intel or AMD processor.";
  int v = 0; size_t n = sizeof v;
  if (sysctlbyname("sysctl.proc_translated", &v, &n, NULL, 0) == 0 && v != 0) return @"The installer is running through Apple's Rosetta translation.";
  NSDictionary *sv = [NSDictionary dictionaryWithContentsOfFile:@"/System/Library/CoreServices/SystemVersion.plist"];
  if (![StrOf(sv[@"ProductVersion"]) hasPrefix:@"27.3"]) return @"This is not the version of macOS that is on the USB stick.";
  if (![StrOf(sv[@"ProductBuildVersion"]) isEqualToString:@"26C62"]) return @"This is not the version of macOS that is on the USB stick.";
  if (![[NSFileManager defaultManager] fileExistsAtPath:@"/usr/local/m27/installer-mode"]) return @"This system was not started from the installer USB stick.";
  if (![StrOf(DiskutilPlist(@[ @"info", @"-plist", @"/" ])[@"VolumeName"]) isEqualToString:@"M27"]) return @"This system was not started from the installer USB stick.";
  return nil;
}

#pragma mark - warnings

// Every box must be ticked before the installer shows any disk. Quit leaves everything untouched.
// macOS 14+ activation is cooperative: a launchctl-started app is not brought forward by
// activateIgnoringOtherApps, so its windows can open behind everything. Float them instead.
static void Front(NSWindow *w) {
  [NSApp activate];
  w.level = NSFloatingWindowLevel;
  [w orderFrontRegardless];
}
// The stick has little room for swap; with less free than this the install can lock the machine up.
// The same number is in install-to-disk.sh.
static const long long kMinStickFreeMiB = 1536;
static long long StickFreeMiB(void) {
  struct statfs s;
  return statfs("/", &s) == 0 ? (long long)s.f_bavail * s.f_bsize / (1024 * 1024) : -1;
}
static NSString *LowSpaceText(long long freeMiB) {
  return [NSString stringWithFormat:@"The USB stick has only %lld MB free and the install needs %lld MB. "
                                    @"Restart from the stick, open nothing else, and try again. Nothing has been erased.", freeMiB, kMinStickFreeMiB];
}

static NSModalResponse RunFront(NSAlert *a) { [a layout]; Front(a.window); return [a runModal]; }

static BOOL AcceptWarnings(void) {
  NSArray *items = @[
    @"This is BETA software. It can fail, lose data, or leave the computer unable to boot.",
    @"Installing ERASES the disk or partition I choose. With a partition it also erases the startup partition before it. Everything on them (files, other systems, and on a whole disk all its partitions) is permanently lost. I have a backup.",
    @"anathema is not made, supported or endorsed by Apple. Running macOS on non-Apple hardware is against Apple's software license terms; I take responsibility for that.",
    @"iCloud, iMessage, FaceTime, the App Store and Continuity probably will not work. Some hardware (Wi-Fi, Bluetooth, sleep, audio, graphics acceleration) may not work.",
    @"Never use Apple's Software Update on this system: it would break it. Updates come only from anathema.",
    @"Real PCs are much less tested than virtual machines. I use this entirely at my own risk.",
  ];
  NSStackView *stack = [NSStackView new];
  stack.orientation = NSUserInterfaceLayoutOrientationVertical;
  stack.alignment = NSLayoutAttributeLeading;
  stack.spacing = 10;
  NSMutableArray *boxes = [NSMutableArray array];
  for (NSString *s in items) {
    NSButton *b = [NSButton checkboxWithTitle:s target:nil action:nil];
    b.cell.wraps = YES;
    b.translatesAutoresizingMaskIntoConstraints = NO;
    [b.widthAnchor constraintEqualToConstant:520].active = YES;
    [b.heightAnchor constraintGreaterThanOrEqualToConstant:34].active = YES;
    [stack addArrangedSubview:b];
    [boxes addObject:b];
  }
  stack.frame = NSMakeRect(0, 0, 540, 50 * items.count);
  for (;;) {
    NSAlert *a = [NSAlert new];
    a.alertStyle = NSAlertStyleCritical;
    a.messageText = @"Read before you continue: anathema macOS 27 beta";
    a.informativeText = @"Tick every box to confirm you understand. If anything here is not OK for you, quit now: nothing has been changed.";
    a.accessoryView = stack;
    [a addButtonWithTitle:@"Quit"];
    [a addButtonWithTitle:@"I understand, continue"];
    if (RunFront(a) != NSAlertSecondButtonReturn) return NO;
    BOOL all = YES;
    for (NSButton *b in boxes) all = all && b.state == NSControlStateValueOn;
    if (all) return YES;
    NSAlert *m = [NSAlert new];
    m.alertStyle = NSAlertStyleWarning;
    m.messageText = @"Every box must be ticked to continue.";
    [m addButtonWithTitle:@"OK"];
    RunFront(m);
  }
}

#pragma mark - app

@interface AppDelegate : NSObject <NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate, NSTextFieldDelegate>
@end

@implementation AppDelegate {
  NSWindow *_win;
  NSTableView *_table;
  NSTextField *_status, *_confirm, *_confirmLabel;
  NSImageView *_statusIcon;
  NSButton *_go, *_refresh, *_restart, *_details;
  NSScrollView *_logScroll;
  BOOL _finishing;
  NSProgressIndicator *_bar;
  double _copyMiB;
  NSTextView *_log;
  NSArray *_disks;
  BOOL _installing;
  id<NSObject> _activity;          // keeps App Nap and idle sleep away while installing
  NSTimer *_follow;                // follows the install log file
  NSString *_followPath;
  unsigned long long _followOff;
}

static NSTextField *Label(NSString *s, CGFloat size, BOOL bold, NSColor *color) {
  NSTextField *t = [NSTextField labelWithString:s];
  t.font = bold ? [NSFont boldSystemFontOfSize:size] : [NSFont systemFontOfSize:size];
  if (color) t.textColor = color;
  t.lineBreakMode = NSLineBreakByWordWrapping;
  t.maximumNumberOfLines = 0;
  t.translatesAutoresizingMaskIntoConstraints = NO;
  // wrap inside the window instead of widening it
  [t setContentCompressionResistancePriority:NSLayoutPriorityDefaultLow forOrientation:NSLayoutConstraintOrientationHorizontal];
  return t;
}

// Quit and Copy only: without a menu their keyboard shortcuts do nothing
- (void)buildMenu {
  NSMenu *bar = [NSMenu new], *app = [NSMenu new], *edit = [[NSMenu alloc] initWithTitle:@"Edit"];
  [app addItemWithTitle:@"Quit" action:@selector(terminate:) keyEquivalent:@"q"];
  [edit addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
  for (NSMenu *m in @[ app, edit ]) {
    NSMenuItem *i = [NSMenuItem new];
    i.submenu = m;
    [bar addItem:i];
  }
  NSApp.mainMenu = bar;
}

// status text stays in the label colour, the coloured symbol carries the state; VoiceOver hears every change
- (void)setStatus:(NSString *)s symbol:(NSString *)symbol color:(NSColor *)color {
  BOOL changed = ![_status.stringValue isEqualToString:s];
  _status.stringValue = s;
  _statusIcon.image = [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil];
  _statusIcon.contentTintColor = color;
  if (changed)
    NSAccessibilityPostNotificationWithUserInfo(_win, NSAccessibilityAnnouncementRequestedNotification, @{
      NSAccessibilityAnnouncementKey : s, NSAccessibilityPriorityKey : @(NSAccessibilityPriorityHigh) });
}

- (void)applicationDidFinishLaunching:(NSNotification *)n {
  NSString *why = GateFailure();   // SAFETY GATE: must stay before any disk is listed or any window is built
  if (why) {
    [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
    [NSApp activateIgnoringOtherApps:YES];
    NSAlert *a = [NSAlert new];
    a.alertStyle = NSAlertStyleInformational;
    a.messageText = @"This installer only runs from the anathema 27.3 USB stick.";
    a.informativeText = [NSString stringWithFormat:@"%@ Nothing was changed.", why];
    [a addButtonWithTitle:@"Quit"];
    RunFront(a);
    exit(2);
  }
  [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
  [NSApp activateIgnoringOtherApps:YES];
  [self buildMenu];
  if (!AcceptWarnings()) exit(0);
  _win =[[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 960, 720)
                                     styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                                       backing:NSBackingStoreBuffered defer:NO];
  _win.title = gDry ? @"Install macOS 27 (anathema beta) [DRY RUN]" : @"Install macOS 27 (anathema beta)";
  _win.minSize = NSMakeSize(760, 600);
  NSView *c = _win.contentView;

  NSTextField *title = Label(@"Install macOS 27 (anathema beta)", 22, YES, nil);
  NSTextField *warn = Label(@"Warning: installing erases what you choose, and everything on it is lost. A disk is erased completely. "
                            @"A partition means two partitions are erased, that one and the startup partition before it, "
                            @"and other systems that start from it will stop booting. "
                            @"The system you booted from this USB stick is copied onto your choice.\n"
                            @"Quit other apps while installing, and do not open any until it finishes, or the PC can freeze.\n"
                            @"This is the live installer. It runs from the stick and isn't meant for daily use. "
                            @"Install to your disk, then restart and remove the stick. It is slow here, and that is expected. "
                            @"There may be no Wi-Fi: use Ethernet if you can. The install does not need the internet.", 13, NO, [NSColor systemRedColor]);
  NSTextField *pick = Label(@"Choose the disk to install onto:", 13, YES, nil);

  _table = [NSTableView new];
  // narrow enough together that no column is off screen at the default 960 pt width
  NSArray *cols = @[ @[ @"id", @"Disk", @60 ], @[ @"contents", @"Contents", @340 ], @[ @"model", @"Model", @180 ],
                     @[ @"sizeText", @"Size", @70 ], @[ @"kind", @"Type", @140 ] ];
  for (NSArray *cd in cols) {
    NSTableColumn *col = [[NSTableColumn alloc] initWithIdentifier:cd[0]];
    col.title = cd[1]; col.width = [cd[2] doubleValue]; col.minWidth = 40;
    [col.dataCell setLineBreakMode:NSLineBreakByTruncatingTail];
    [_table addTableColumn:col];
  }
  _table.dataSource = self; _table.delegate = self;
  _table.allowsEmptySelection = YES; _table.allowsMultipleSelection = NO;
  NSScrollView *ts = [NSScrollView new];
  ts.documentView = _table; ts.hasVerticalScroller = YES; ts.hasHorizontalScroller = YES; ts.borderType = NSBezelBorder;
  ts.translatesAutoresizingMaskIntoConstraints = NO;

  _status = Label(@"", 12, NO, [NSColor labelColor]);
  _statusIcon = [NSImageView new];
  _statusIcon.translatesAutoresizingMaskIntoConstraints = NO;
  _confirmLabel = Label(@"Type the disk identifier of the disk you chose (for example disk2) to confirm:", 13, NO, nil);
  _confirm = [NSTextField textFieldWithString:@""];
  _confirm.placeholderString = @"diskN"; _confirm.delegate = self; _confirm.enabled = NO;
  _confirm.translatesAutoresizingMaskIntoConstraints = NO;
  _go = [NSButton buttonWithTitle:@"Erase and Install" target:self action:@selector(go:)];
  _go.enabled = NO; _go.translatesAutoresizingMaskIntoConstraints = NO;
  _refresh = [NSButton buttonWithTitle:@"Rescan disks" target:self action:@selector(rescan:)];
  _refresh.translatesAutoresizingMaskIntoConstraints = NO;
  _restart = [NSButton buttonWithTitle:@"Restart" target:self action:@selector(restart:)];
  _restart.hidden = YES; _restart.translatesAutoresizingMaskIntoConstraints = NO;
  _details = [NSButton buttonWithTitle:@"Show Details" target:self action:@selector(toggleDetails:)];
  _details.hidden = YES; _details.translatesAutoresizingMaskIntoConstraints = NO;

  _bar = [NSProgressIndicator new];
  _bar.style = NSProgressIndicatorStyleBar; _bar.indeterminate = YES; _bar.displayedWhenStopped = NO;
  _bar.translatesAutoresizingMaskIntoConstraints = NO;

  _log = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, 800, 200)];
  _log.editable = NO; _log.font = [NSFont userFixedPitchFontOfSize:11];
  _log.autoresizingMask = NSViewWidthSizable;
  NSScrollView *ls = [NSScrollView new];
  _logScroll = ls;
  _confirm.accessibilityLabel = @"Disk identifier to confirm the erase";
  _bar.accessibilityLabel = @"Installation progress";
  _log.accessibilityLabel = @"Installation log";
  ls.documentView = _log; ls.hasVerticalScroller = YES; ls.borderType = NSBezelBorder;
  ls.translatesAutoresizingMaskIntoConstraints = NO;

  for (NSView *v in @[ title, warn, pick, ts, _statusIcon, _status, _confirmLabel, _confirm, _go, _refresh, _restart, _details, _bar, ls ]) [c addSubview:v];
  CGFloat m = 20;
  [NSLayoutConstraint activateConstraints:@[
    [title.topAnchor constraintEqualToAnchor:c.topAnchor constant:m],
    [title.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [warn.topAnchor constraintEqualToAnchor:title.bottomAnchor constant:8],
    [warn.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [warn.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [pick.topAnchor constraintEqualToAnchor:warn.bottomAnchor constant:14],
    [pick.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_refresh.centerYAnchor constraintEqualToAnchor:pick.centerYAnchor],
    [_refresh.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [ts.topAnchor constraintEqualToAnchor:pick.bottomAnchor constant:8],
    [ts.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [ts.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [ts.heightAnchor constraintGreaterThanOrEqualToConstant:130],
    [_status.topAnchor constraintEqualToAnchor:ts.bottomAnchor constant:6],
    [_statusIcon.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_statusIcon.topAnchor constraintEqualToAnchor:_status.topAnchor],
    [_statusIcon.widthAnchor constraintEqualToConstant:16],
    [_statusIcon.heightAnchor constraintEqualToConstant:16],
    [_status.leadingAnchor constraintEqualToAnchor:_statusIcon.trailingAnchor constant:6],
    [_status.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [_confirmLabel.topAnchor constraintEqualToAnchor:_status.bottomAnchor constant:12],
    [_confirmLabel.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_confirmLabel.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [_confirm.topAnchor constraintEqualToAnchor:_confirmLabel.bottomAnchor constant:6],
    [_confirm.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_confirm.widthAnchor constraintEqualToConstant:160],
    [_go.leadingAnchor constraintEqualToAnchor:_confirm.trailingAnchor constant:12],
    [_go.centerYAnchor constraintEqualToAnchor:_confirm.centerYAnchor],
    [_restart.leadingAnchor constraintEqualToAnchor:_go.trailingAnchor constant:12],
    [_restart.centerYAnchor constraintEqualToAnchor:_confirm.centerYAnchor],
    [_details.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [_details.centerYAnchor constraintEqualToAnchor:_confirm.centerYAnchor],
    [_bar.topAnchor constraintEqualToAnchor:_confirm.bottomAnchor constant:14],
    [_bar.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_bar.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [ls.topAnchor constraintEqualToAnchor:_bar.bottomAnchor constant:8],
    [ls.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [ls.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [ls.bottomAnchor constraintEqualToAnchor:c.bottomAnchor constant:-m],
    [ls.heightAnchor constraintGreaterThanOrEqualToConstant:160],
  ]];
  [_win center];
  [_win makeKeyAndOrderFront:nil];
  Front(_win);
  [self rescan:nil];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)a { return !_installing; }
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)a { return _installing ? NSTerminateCancel : NSTerminateNow; }

- (void)appendLog:(NSString *)s {
  if (!s.length) return;
  NSAttributedString *as = [[NSAttributedString alloc] initWithString:s attributes:@{
    NSFontAttributeName : [NSFont userFixedPitchFontOfSize:11], NSForegroundColorAttributeName : [NSColor textColor] }];
  [_log.textStorage appendAttributedString:as];
  [_log scrollRangeToVisible:NSMakeRange(_log.string.length, 0)];
}

- (void)appendOutput:(NSString *)chunk {
  // show whole lines only, and hide the harmless "dyld[N]: open() failed due to 2" noise
  // every child process prints on this system (the full log file on disk keeps it)
  static NSMutableString *partial;
  static NSRegularExpression *noise;
  if (!partial) partial = [NSMutableString string];
  if (!noise) noise = [NSRegularExpression regularExpressionWithPattern:@"^dyld\\[[0-9]+\\]: open\\(\\) failed due to 2$" options:0 error:nil];
  [partial appendString:chunk];
  NSRange nl = [partial rangeOfString:@"\n" options:NSBackwardsSearch];
  if (nl.location == NSNotFound) return;
  NSString *whole = [partial substringToIndex:NSMaxRange(nl)];
  [partial deleteCharactersInRange:NSMakeRange(0, NSMaxRange(nl))];
  NSMutableString *s = [NSMutableString string];
  for (NSString *line in [whole componentsSeparatedByString:@"\n"]) {
    if (!line.length) continue;
    if ([noise firstMatchInString:line options:0 range:NSMakeRange(0, line.length)]) continue;
    [s appendFormat:@"%@\n", line];
  }
  if (!s.length) return;
  [self appendLog:s];
  [self updateProgress:s];
}

// install-to-disk.sh prints "copy size: N MiB" once, then "... copying, M MiB used on target" every 30 s:
// turn the bar determinate for the copy (capped at 99%, the ESP step and sync come after).
- (void)updateProgress:(NSString *)s {
  static NSRegularExpression *sizeRe, *usedRe;
  if (!sizeRe) {
    sizeRe = [NSRegularExpression regularExpressionWithPattern:@"copy size: ([0-9]+) MiB" options:0 error:nil];
    usedRe = [NSRegularExpression regularExpressionWithPattern:@"copying, ([0-9]+) MiB used" options:0 error:nil];
  }
  NSTextCheckingResult *m = [sizeRe firstMatchInString:s options:0 range:NSMakeRange(0, s.length)];
  if (m) {
    _copyMiB = [[s substringWithRange:[m rangeAtIndex:1]] doubleValue];
    if (_copyMiB > 0) { _bar.indeterminate = NO; _bar.minValue = 0; _bar.maxValue = 100; _bar.doubleValue = 0; }
  }
  if ([s containsString:@"root copy done"]) { [self showFinishing]; return; }
  if (_copyMiB <= 0 || _finishing) return;
  for (NSTextCheckingResult *u in [usedRe matchesInString:s options:0 range:NSMakeRange(0, s.length)]) {
    double used = [[s substringWithRange:[u rangeAtIndex:1]] doubleValue];
    double pct = 100.0 * used / _copyMiB;
    if (pct >= 99.0) { [self showFinishing]; return; }  // the size is approximate: don't sit at 99%
    _bar.doubleValue = pct;
    [self setStatus:[NSString stringWithFormat:@"Copying the system: %.0f%% (%.1f of about %.1f GB). Do not power off or remove the stick.",
                     pct, used / 1024.0, _copyMiB / 1024.0]
             symbol:@"arrow.down.circle.fill" color:[NSColor systemBlueColor]];
  }
}

- (void)showFinishing {
  _finishing = YES;
  _bar.indeterminate = YES;
  [_bar startAnimation:nil];
  [self setStatus:@"Finishing\u2026 Do not power off or remove the stick." symbol:@"arrow.down.circle.fill" color:[NSColor systemBlueColor]];
}

- (void)rescan:(id)sender {
  if (_installing) return;
  NSString *note = nil;
  _disks = CandidateDisks(&note);
  [_table reloadData];
  [_table deselectAll:nil];
  _confirm.stringValue = @""; _confirm.enabled = NO; _go.enabled = NO;
  [self tableViewSelectionDidChange:[NSNotification notificationWithName:NSTableViewSelectionDidChangeNotification object:_table]];
  if (!_disks.count) {
    [self setStatus:note ?: @"No suitable disk found. The installer needs an internal or external disk of at least 64 GB "
                            @"(the USB stick you booted from is never offered). Connect one and press Rescan. "
                            @"If your disk is installed but not listed, set SATA mode to AHCI in your firmware settings "
                            @"(RAID / Intel RST mode hides SATA disks from macOS)."
             symbol:@"exclamationmark.triangle.fill" color:[NSColor systemOrangeColor]];
  } else {
    [self setStatus:[NSString stringWithFormat:@"%lu target%@ found (disks and partitions). Select one.", (unsigned long)_disks.count, _disks.count == 1 ? @"" : @"s"]
             symbol:@"info.circle" color:[NSColor secondaryLabelColor]];
  }
}

- (NSInteger)numberOfRowsInTableView:(NSTableView *)t { return (NSInteger)_disks.count; }
- (id)tableView:(NSTableView *)t objectValueForTableColumn:(NSTableColumn *)c row:(NSInteger)r { return _disks[r][c.identifier]; }
- (BOOL)tableView:(NSTableView *)t shouldEditTableColumn:(NSTableColumn *)c row:(NSInteger)r { return NO; }
- (void)tableViewSelectionDidChange:(NSNotification *)n {
  NSDictionary *d = [self selectedDisk];
  _confirm.enabled = d != nil && !_installing;
  _confirm.stringValue = @"";
  _go.enabled = NO;
  if (d) {
    _confirmLabel.stringValue = [d[@"isPartition"] boolValue]
        ? [NSString stringWithFormat:@"Two partitions are erased: %@ (%@) and the startup partition before it (%@). Other systems that "
                                     @"start from it will stop booting. Type %@ to confirm:", d[@"id"], d[@"sizeText"], d[@"esp"], d[@"id"]]
        : [NSString stringWithFormat:@"Type %@ to confirm that %@ (%@) will be erased:", d[@"id"], d[@"model"], d[@"sizeText"]];
    [_win makeFirstResponder:_confirm];
  } else {
    _confirmLabel.stringValue = @"Type the disk identifier of the disk you chose (for example disk2) to confirm:";
  }
}
- (NSDictionary *)selectedDisk {
  NSInteger r = _table.selectedRow;
  return (r >= 0 && r < (NSInteger)_disks.count) ? _disks[r] : nil;
}
- (void)controlTextDidChange:(NSNotification *)n {
  NSDictionary *d = [self selectedDisk];
  _go.enabled = d && !_installing && [_confirm.stringValue isEqualToString:d[@"id"]];
}

- (void)go:(id)sender {
  NSDictionary *d = [self selectedDisk];
  if (!d || _installing || ![_confirm.stringValue isEqualToString:d[@"id"]]) return;
  long long freeMiB = StickFreeMiB();
  if (!gDry && freeMiB >= 0 && freeMiB < kMinStickFreeMiB) {
    NSAlert *low = [NSAlert new];
    low.alertStyle = NSAlertStyleCritical;
    low.messageText = @"Not enough free space on the USB stick";
    low.informativeText = LowSpaceText(freeMiB);
    [low beginSheetModalForWindow:_win completionHandler:nil];
    return;
  }
  NSAlert *a = [NSAlert new];
  a.alertStyle = NSAlertStyleCritical;
  BOOL part = [d[@"isPartition"] boolValue];
  a.messageText = [NSString stringWithFormat:@"Erase %@ (%@)?", d[@"model"], d[@"sizeText"]];
  a.informativeText = part
      ? [NSString stringWithFormat:@"This erases: %@, and the startup partition before it (%@). Everything on them is permanently lost. "
                                   @"Other systems that start from that startup partition will stop booting. This cannot be undone.", d[@"erases"], d[@"esp"]]
      : [NSString stringWithFormat:@"This erases: %@. Everything on them is permanently lost. This cannot be undone.", d[@"erases"]];
  NSButton *cancel = [a addButtonWithTitle:@"Cancel"];
  NSButton *erase = [a addButtonWithTitle:@"Erase and Install"];
  erase.hasDestructiveAction = YES;
  [a beginSheetModalForWindow:_win completionHandler:^(NSModalResponse r) {
    if (r != NSAlertSecondButtonReturn) return;
    // disks can be swapped or renumbered while the question is on screen: look again before erasing
    NSArray *now = CandidateDisks(NULL);
    for (NSString *k in @[ @"id", @"model", @"size", @"contents" ]) {
      if ([[now valueForKey:k] isEqual:[self->_disks valueForKey:k]]) continue;
      [self rescan:nil];
      [self setStatus:@"The disks changed. Nothing was erased. Choose the disk again."
               symbol:@"exclamationmark.triangle.fill" color:[NSColor systemOrangeColor]];
      return;
    }
    [self startInstall:d];
  }];
  // AppKit gives a button titled "Cancel" Escape and drops it again for the sheet, so Return is set once it is up
  cancel.keyEquivalent = @"\r";                           // the safe button is the default
}

- (void)toggleDetails:(id)sender {
  _logScroll.hidden = !_logScroll.hidden;
  _details.title = _logScroll.hidden ? @"Show Details" : @"Hide Details";
}

- (void)setBusy:(BOOL)busy {
  _installing = busy;
  _table.enabled = !busy; _go.enabled = NO; _confirm.enabled = NO; _refresh.enabled = !busy;
  if (busy) [_bar startAnimation:nil]; else [_bar stopAnimation:nil];
}

- (void)startInstall:(NSDictionary *)d {
  [self setBusy:YES];
  _copyMiB = 0; _finishing = NO; _bar.indeterminate = YES;
  _log.string = @"";
  _logScroll.hidden = NO; _details.hidden = YES;
  [self setStatus:[NSString stringWithFormat:@"Installing onto %@ ... do not power off or remove the stick.", d[@"id"]]
           symbol:@"arrow.down.circle.fill" color:[NSColor systemBlueColor]];
  [[NSFileManager defaultManager] createFileAtPath:kStartedPath contents:[NSData data] attributes:nil];  // tells the agent not to relaunch
  // The display follows the log file rather than a pipe, so the script can never block on its output, and the
  // activity keeps App Nap, idle system sleep and idle display sleep away for the whole install (the copy takes long
  // enough for the default 10 min display sleep to blank the progress).
  _activity = [[NSProcessInfo processInfo] beginActivityWithOptions:(NSActivityUserInitiated | NSActivityIdleDisplaySleepDisabled |
                                                                     NSActivityLatencyCritical)
                                                             reason:@"Installing macOS 27"];
  _followPath = gDry ? @"/private/tmp/m27-install-dryrun.log" : kLogPath;
  NSDictionary *fa = [[NSFileManager defaultManager] attributesOfItemAtPath:_followPath error:nil];
  _followOff = fa ? [fa fileSize] : 0;
  NSTask *t = [NSTask new];
  t.executableURL = [NSURL fileURLWithPath:@"/bin/sh"];
  NSMutableArray *args = [NSMutableArray arrayWithObjects:gScript, d[@"id"], nil];
  if (gDry) [args addObject:@"--dry-run"];
  t.arguments = args;
  NSMutableDictionary *env = [[[NSProcessInfo processInfo] environment] mutableCopy];
  env[@"M27_LOG"] = _followPath;
  t.environment = env;
  t.standardInput = [NSFileHandle fileHandleWithNullDevice];
  t.standardOutput = [NSFileHandle fileHandleWithNullDevice];
  t.standardError = [NSFileHandle fileHandleWithNullDevice];
  __weak AppDelegate *ws = self;
  _follow = [NSTimer timerWithTimeInterval:1.0 repeats:YES block:^(NSTimer *tm) { [ws readLog]; }];
  _follow.tolerance = 0.2;
  [[NSRunLoop mainRunLoop] addTimer:_follow forMode:NSRunLoopCommonModes];
  t.terminationHandler = ^(NSTask *tt) {
    int rc = tt.terminationStatus;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.5 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
      [ws stopFollowing];
      [ws finished:rc];
    });
  };
  NSError *err = nil;
  if (![t launchAndReturnError:&err]) {
    [self appendLog:[NSString stringWithFormat:@"cannot start %@: %@\n", gScript, err.localizedDescription]];
    [self stopFollowing];
    [self finished:127];
  }
}

- (void)readLog {
  if (!_followPath) return;
  NSFileHandle *h = [NSFileHandle fileHandleForReadingAtPath:_followPath];
  if (!h) return;
  unsigned long long end = [h seekToEndOfFile];
  if (end < _followOff) _followOff = 0;  // the log was replaced
  if (end > _followOff) {
    [h seekToFileOffset:_followOff];
    NSData *data = [h readDataOfLength:(NSUInteger)(end - _followOff)];
    _followOff += data.length;
    NSString *s = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]
               ?: [[NSString alloc] initWithData:data encoding:NSISOLatin1StringEncoding];
    if (s.length) [self appendOutput:s];
  }
  [h closeFile];
}

- (void)stopFollowing {
  [self readLog];
  [_follow invalidate]; _follow = nil;
  if (_activity) { [[NSProcessInfo processInfo] endActivity:_activity]; _activity = nil; }
}

- (void)finished:(int)rc {
  [self setBusy:NO];
  if (rc == 0) {
    [self setStatus:gDry ? @"Dry run finished: nothing was changed." :
      @"Done. Restart now, and remove the stick when the screen goes dark. If the PC starts the stick again, pick the disk you installed onto in your firmware boot menu."
             symbol:@"checkmark.circle.fill" color:[NSColor systemGreenColor]];
    _restart.hidden = NO;
    _refresh.enabled = NO; _table.enabled = NO;
    _go.hidden = YES; _confirm.hidden = YES; _confirmLabel.hidden = YES;
  } else {
    [self appendLog:[NSString stringWithFormat:@"exit %d, full log: %@\n", rc, _followPath]];
    // the script logs "erasing now" before its first destructive command
    // only this run's part of the log; if it can't be read, assume the worst
    NSFileHandle *lh = [NSFileHandle fileHandleForReadingAtPath:_followPath];
    [lh seekToFileOffset:_followOff];
    NSData *run = [lh readDataToEndOfFile];
    BOOL erased = !run.length || [run rangeOfData:[@"m27inst: erasing now" dataUsingEncoding:NSUTF8StringEncoding]
                                          options:0 range:NSMakeRange(0, run.length)].location != NSNotFound;
    NSString *what = erased ? @"The chosen disk may already be erased and will not start. Choose Rescan, select it and try again."
                            : @"Nothing was erased. Choose Show Details for the reason, or Rescan and choose another disk.";
    [self setStatus:[@"The installation didn't finish. " stringByAppendingString:what]
             symbol:@"xmark.octagon.fill" color:[NSColor systemRedColor]];
    _logScroll.hidden = YES; _details.hidden = NO; _details.title = @"Show Details";
    NSAlert *a = [NSAlert new];
    a.alertStyle = NSAlertStyleCritical;
    a.messageText = @"The installation didn't finish.";
    a.informativeText = what;
    [a addButtonWithTitle:@"Rescan"];
    [a addButtonWithTitle:@"Show Details"];
    [a beginSheetModalForWindow:_win completionHandler:^(NSModalResponse r) {
      if (r == NSAlertFirstButtonReturn) [self rescan:nil];
      else [self toggleDetails:nil];
    }];
  }
}

- (void)restart:(id)sender {
  if (gDry) { [self setStatus:@"Dry run: would run /sbin/shutdown -r now." symbol:@"info.circle" color:[NSColor secondaryLabelColor]]; return; }
  NSTask *t = [NSTask new];
  t.executableURL = [NSURL fileURLWithPath:@"/sbin/shutdown"];
  t.arguments = @[ @"-r", @"now" ];
  [t launchAndReturnError:NULL];
}
@end

int main(int argc, const char *argv[]) {
  @autoreleasepool {
    for (int i = 1; i < argc; i++) if (!strcmp(argv[i], "--dry-run")) gDry = YES;
    if (getenv("M27_DRYRUN") && getenv("M27_DRYRUN")[0] == '1') gDry = YES;
    NSApplication *app = [NSApplication sharedApplication];
    AppDelegate *d = [AppDelegate new];
    app.delegate = d;
    [app run];
  }
  return 0;
}

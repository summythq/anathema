// M27Installer: "Install macOS 27 (anathema beta)". Programmatic Cocoa, no nib, x86_64.
// Runs as root inside the console user's GUI session (started by the m27.installer LaunchDaemon).
// Lists candidate internal disks, asks the user to type the disk id, then runs
//   /bin/sh /usr/local/m27/install-to-disk.sh diskN
// and shows its output live.
// --dry-run (or M27_DRYRUN=1): never touches a disk; the script is run with --dry-run (prints only),
//   the root disk is listed (flagged) instead of excluded, Restart does nothing.
// SAFETY GATE (GateOK below, runs first, no flag or env var overrides it): only on the real anathema 27.3 stick.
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

// returns array of dicts: id, model, size (NSNumber), sizeText, bus, kind, contents, isRoot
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
        [out addObject:@{
          @"id" : pid,
          @"model" : [NSString stringWithFormat:@"%@ \u2014 partition %@ (%@)", dmodel, pname.length ? pname : content, HumanSize(psize)],
          @"size" : @(psize),
          @"sizeText" : [NSString stringWithFormat:@"%@ (%llu bytes)", HumanSize(psize), psize],
          @"bus" : StrOf(info[@"BusProtocol"]).length ? info[@"BusProtocol"] : @"?",
          @"kind" : [NSString stringWithFormat:@"%@ partition: only this partition is erased", internal ? @"internal" : @"external"],
          @"contents" : [NSString stringWithFormat:@"%@ %@%@; ESP %@; rest of %@ is kept", pid, content,
                         pname.length ? [NSString stringWithFormat:@" \"%@\"", pname] : @"", eid, ident],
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
    NSString *bus = StrOf(info[@"BusProtocol"]);
    BOOL internal = [info[@"Internal"] boolValue];
    BOOL removable = [info[@"RemovableMedia"] boolValue] || [info[@"Removable"] boolValue] || [info[@"Ejectable"] boolValue];
    NSMutableArray *parts = [NSMutableArray array];
    for (NSDictionary *p in d[@"Partitions"] ?: @[]) {
      NSString *pid = StrOf(p[@"DeviceIdentifier"]), *name = StrOf(p[@"VolumeName"]), *content = StrOf(p[@"Content"]);
      NSArray *vols = volsByStore[pid];
      if (!name.length && vols.count) name = [vols componentsJoinedByString:@", "];
      [parts addObject:[NSString stringWithFormat:@"%@ %@%@", pid, content, name.length ? [NSString stringWithFormat:@" \"%@\"", name] : @""]];
    }
    NSString *kind = [NSString stringWithFormat:@"%@%@", internal ? @"internal" : @"external", removable ? @", removable" : @""];
    if (isRoot) kind = @"RUNNING SYSTEM";
    [out addObject:@{
      @"id" : ident, @"model" : model, @"size" : @(size),
      @"sizeText" : [NSString stringWithFormat:@"%@ (%llu bytes)", HumanSize(size), size],
      @"bus" : bus.length ? bus : @"?", @"kind" : kind,
      @"contents" : parts.count ? [parts componentsJoinedByString:@"; "] : @"(no partitions)",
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
  struct utsname u;
  if (uname(&u) != 0 || strcmp(u.machine, "x86_64") != 0) return @"not an x86_64 machine";
  int v = 0; size_t n = sizeof v;
  if (sysctlbyname("hw.optional.arm64", &v, &n, NULL, 0) == 0 && v != 0) return @"Apple Silicon";
  v = 0; n = sizeof v;
  if (sysctlbyname("sysctl.proc_translated", &v, &n, NULL, 0) == 0 && v != 0) return @"running under Rosetta";
  NSDictionary *sv = [NSDictionary dictionaryWithContentsOfFile:@"/System/Library/CoreServices/SystemVersion.plist"];
  if (![StrOf(sv[@"ProductVersion"]) hasPrefix:@"27.3"]) return @"not macOS 27.3";
  if (![StrOf(sv[@"ProductBuildVersion"]) isEqualToString:@"26C5056a"]) return @"not build 26C5056a";
  if (![[NSFileManager defaultManager] fileExistsAtPath:@"/usr/local/m27/installer-mode"]) return @"no installer-mode marker";
  if (![StrOf(DiskutilPlist(@[ @"info", @"-plist", @"/" ])[@"VolumeName"]) isEqualToString:@"M27"]) return @"root volume is not named M27";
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
static NSModalResponse RunFront(NSAlert *a) { [a layout]; Front(a.window); return [a runModal]; }

static BOOL AcceptWarnings(void) {
  NSArray *items = @[
    @"This is BETA software. It can fail, lose data, or leave the computer unable to boot.",
    @"Installing ERASES the disk or partition I choose. Everything on it (files, other systems, and on a whole disk all its partitions) is permanently lost. I have a backup.",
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
  NSButton *_go, *_refresh, *_restart;
  NSProgressIndicator *_bar;
  double _copyMiB;
  NSTextView *_log;
  NSArray *_disks;
  BOOL _installing;
  NSMutableString *_tail;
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
  return t;
}

- (void)applicationDidFinishLaunching:(NSNotification *)n {
  NSString *why = GateFailure();   // SAFETY GATE: must stay before any disk is listed or any window is built
  if (why) {
    [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
    [NSApp activateIgnoringOtherApps:YES];
    NSAlert *a = [NSAlert new];
    a.alertStyle = NSAlertStyleInformational;
    a.messageText = @"This installer only runs from the anathema 27.3 USB stick.";
    a.informativeText = [NSString stringWithFormat:@"Nothing was changed. (%@)", why];
    [a addButtonWithTitle:@"Quit"];
    RunFront(a);
    exit(2);
  }
  [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
  [NSApp activateIgnoringOtherApps:YES];
  if (!AcceptWarnings()) exit(0);
  _win =[[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 960, 720)
                                     styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                                       backing:NSBackingStoreBuffered defer:NO];
  _win.title = gDry ? @"Install macOS 27 (anathema beta) [DRY RUN]" : @"Install macOS 27 (anathema beta)";
  _win.minSize = NSMakeSize(760, 600);
  NSView *c = _win.contentView;

  NSTextField *title = Label(@"Install macOS 27 (anathema beta)", 22, YES, nil);
  NSTextField *warn = Label(@"Warning: this erases the selected disk completely. Everything on it is lost. "
                            @"The system you booted from this USB stick is copied onto it.", 13, NO, [NSColor systemRedColor]);
  NSTextField *pick = Label(@"Choose the disk to install onto:", 13, YES, nil);

  _table = [NSTableView new];
  NSArray *cols = @[ @[ @"id", @"Disk", @80 ], @[ @"model", @"Model", @170 ], @[ @"sizeText", @"Size", @250 ],
                     @[ @"bus", @"Bus", @90 ], @[ @"kind", @"Type", @140 ], @[ @"contents", @"Contents", @300 ] ];
  for (NSArray *cd in cols) {
    NSTableColumn *col = [[NSTableColumn alloc] initWithIdentifier:cd[0]];
    col.title = cd[1]; col.width = [cd[2] doubleValue]; col.minWidth = 40;
    [_table addTableColumn:col];
  }
  _table.dataSource = self; _table.delegate = self;
  _table.allowsEmptySelection = YES; _table.allowsMultipleSelection = NO;
  NSScrollView *ts = [NSScrollView new];
  ts.documentView = _table; ts.hasVerticalScroller = YES; ts.hasHorizontalScroller = YES; ts.borderType = NSBezelBorder;
  ts.translatesAutoresizingMaskIntoConstraints = NO;

  _status = Label(@"", 12, NO, [NSColor secondaryLabelColor]);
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

  _bar = [NSProgressIndicator new];
  _bar.style = NSProgressIndicatorStyleBar; _bar.indeterminate = YES; _bar.displayedWhenStopped = NO;
  _bar.translatesAutoresizingMaskIntoConstraints = NO;

  _log = [[NSTextView alloc] initWithFrame:NSMakeRect(0, 0, 800, 200)];
  _log.editable = NO; _log.font = [NSFont userFixedPitchFontOfSize:11];
  _log.autoresizingMask = NSViewWidthSizable;
  NSScrollView *ls = [NSScrollView new];
  ls.documentView = _log; ls.hasVerticalScroller = YES; ls.borderType = NSBezelBorder;
  ls.translatesAutoresizingMaskIntoConstraints = NO;

  for (NSView *v in @[ title, warn, pick, ts, _status, _confirmLabel, _confirm, _go, _refresh, _restart, _bar, ls ]) [c addSubview:v];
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
    [_status.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_status.trailingAnchor constraintEqualToAnchor:c.trailingAnchor constant:-m],
    [_confirmLabel.topAnchor constraintEqualToAnchor:_status.bottomAnchor constant:12],
    [_confirmLabel.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_confirm.topAnchor constraintEqualToAnchor:_confirmLabel.bottomAnchor constant:6],
    [_confirm.leadingAnchor constraintEqualToAnchor:c.leadingAnchor constant:m],
    [_confirm.widthAnchor constraintEqualToConstant:160],
    [_go.leadingAnchor constraintEqualToAnchor:_confirm.trailingAnchor constant:12],
    [_go.centerYAnchor constraintEqualToAnchor:_confirm.centerYAnchor],
    [_restart.leadingAnchor constraintEqualToAnchor:_go.trailingAnchor constant:12],
    [_restart.centerYAnchor constraintEqualToAnchor:_confirm.centerYAnchor],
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
  [_tail appendString:s];
  if (_tail.length > 4000) [_tail deleteCharactersInRange:NSMakeRange(0, _tail.length - 4000)];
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
  if (_copyMiB <= 0) return;
  for (NSTextCheckingResult *u in [usedRe matchesInString:s options:0 range:NSMakeRange(0, s.length)]) {
    double used = [[s substringWithRange:[u rangeAtIndex:1]] doubleValue];
    double pct = MIN(99.0, 100.0 * used / _copyMiB);
    _bar.doubleValue = pct;
    _status.stringValue = [NSString stringWithFormat:@"Copying the system: %.0f%% (%.1f of about %.1f GB). Do not power off or remove the stick.",
                           pct, used / 1024.0, _copyMiB / 1024.0];
  }
}

- (void)rescan:(id)sender {
  if (_installing) return;
  NSString *note = nil;
  _disks = CandidateDisks(&note);
  [_table reloadData];
  [_table deselectAll:nil];
  _confirm.stringValue = @""; _confirm.enabled = NO; _go.enabled = NO;
  if (!_disks.count) {
    _status.stringValue = note ?: @"No suitable disk found. The installer needs an internal or external disk of at least 64 GB "
                                  @"(the USB stick you booted from is never offered). Connect one and press Rescan. "
                                  @"If your disk is installed but not listed, set SATA mode to AHCI in your firmware settings "
                                  @"(RAID / Intel RST mode hides SATA disks from macOS).";
    _status.textColor = [NSColor systemOrangeColor];
  } else {
    _status.stringValue = [NSString stringWithFormat:@"%lu target%@ found (disks and partitions). Select one.", (unsigned long)_disks.count, _disks.count == 1 ? @"" : @"s"];
    _status.textColor = [NSColor secondaryLabelColor];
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
    _confirmLabel.stringValue = [NSString stringWithFormat:@"Type %@ to confirm that %@ (%@) will be erased%@:", d[@"id"], d[@"model"], HumanSize([d[@"size"] unsignedLongLongValue]),
                               [d[@"isPartition"] boolValue] ? @" (only this partition, the rest of the disk is kept)" : @""];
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
  NSAlert *a = [NSAlert new];
  a.alertStyle = NSAlertStyleCritical;
  BOOL part = [d[@"isPartition"] boolValue];
  a.messageText = [NSString stringWithFormat:@"Erase %@ (%@, %@)? This cannot be undone.", d[@"model"], HumanSize([d[@"size"] unsignedLongLongValue]), d[@"id"]];
  a.informativeText = part ? [NSString stringWithFormat:@"All data on the partition %@ will be destroyed, then macOS 27 is installed on it. The rest of the disk is not touched.", d[@"id"]]
                           : [NSString stringWithFormat:@"All data on %@ will be destroyed, then macOS 27 is installed on it.", d[@"id"]];
  [a addButtonWithTitle:@"Cancel"];                       // first button = default (Return)
  NSButton *erase = [a addButtonWithTitle:@"Erase and Install"];
  erase.hasDestructiveAction = YES;
  [a beginSheetModalForWindow:_win completionHandler:^(NSModalResponse r) {
    if (r == NSAlertSecondButtonReturn) [self startInstall:d];
  }];
}

- (void)setBusy:(BOOL)busy {
  _installing = busy;
  _table.enabled = !busy; _go.enabled = NO; _confirm.enabled = NO; _refresh.enabled = !busy;
  if (busy) [_bar startAnimation:nil]; else [_bar stopAnimation:nil];
}

- (void)startInstall:(NSDictionary *)d {
  [self setBusy:YES];
  _tail = [NSMutableString string];
  _copyMiB = 0; _bar.indeterminate = YES;
  _log.string = @"";
  _status.stringValue = [NSString stringWithFormat:@"Installing onto %@ ... do not power off or remove the stick.", d[@"id"]];
  _status.textColor = [NSColor labelColor];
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
    _status.stringValue = gDry ? @"Dry run finished: nothing was changed." :
      @"Done. Remove the USB stick and restart; pick the internal disk in your firmware boot menu.";
    _status.textColor = [NSColor systemGreenColor];
    _restart.hidden = NO;
    _refresh.enabled = NO; _table.enabled = NO;
    _go.hidden = YES; _confirm.hidden = YES; _confirmLabel.hidden = YES;
  } else {
    NSArray *lines = [_tail componentsSeparatedByString:@"\n"];
    NSUInteger from = lines.count > 12 ? lines.count - 12 : 0;
    NSString *last = [[lines subarrayWithRange:NSMakeRange(from, lines.count - from)] componentsJoinedByString:@"\n"];
    _status.stringValue = [NSString stringWithFormat:@"Install failed (exit %d). Log: %@. You can fix the problem and try again.", rc, gDry ? @"see the log above" : kLogPath];
    _status.textColor = [NSColor systemRedColor];
    NSAlert *a = [NSAlert new];
    a.alertStyle = NSAlertStyleCritical;
    a.messageText = @"The installation failed";
    a.informativeText = [NSString stringWithFormat:@"Last lines:\n%@\n\nFull log: %@", last, kLogPath];
    [a addButtonWithTitle:@"OK"];
    [a beginSheetModalForWindow:_win completionHandler:nil];
    [_table reloadData];
  }
}

- (void)restart:(id)sender {
  if (gDry) { _status.stringValue = @"Dry run: would run /sbin/shutdown -r now."; return; }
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

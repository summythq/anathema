// Every window (on screen or not) as pid, owner, layer, title, size, on screen (1/0), x, y: tab separated.
// CoreGraphics' window list needs no accessibility permission; titles stay empty without screen recording
// permission, which is fine here. Layer 0 is an ordinary window, 25 a menu bar status item, 8 an alert. Off-screen
// windows matter: on images without MenuBarAgent (D6) a status item exists but is never placed.
ObjC.import('CoreGraphics'); ObjC.import('Foundation');
function run(argv) {
  var a = ObjC.castRefToObject($.CGWindowListCopyWindowInfo(16, 0));  // all windows, without the desktop
  var out = [];
  for (var i = 0; i < a.count; i++) {
    var w = a.objectAtIndex(i);
    var g = function(k) { var v = w.objectForKey(k); return v.isNil() ? null : ObjC.unwrap(v); };
    var b = w.objectForKey('kCGWindowBounds');
    var n = function(k) { return Math.round(ObjC.unwrap(b.objectForKey(k))); };
    out.push([g('kCGWindowOwnerPID'), g('kCGWindowOwnerName'), g('kCGWindowLayer'), g('kCGWindowName') || '',
      n('Width') + 'x' + n('Height'), g('kCGWindowIsOnscreen') ? 1 : 0, n('X'), n('Y')].join('\t'));
  }
  return out.join('\n');
}

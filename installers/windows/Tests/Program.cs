using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Anathema;

int count = 0;
void Check(bool condition, string what) {
    if (!condition) throw new Exception(what);
    Console.WriteLine("PASS  " + what);
    count++;
}
void Refuses(Action fn, string what) {
    try { fn(); } catch (InvalidOperationException) { Check(true,what); return; }
    throw new Exception("Expected refusal: " + what);
}

string id = new('b',64);
var image = new BuiltImage(30_000_000_000,id,["Boot"]);
var disk = new UsbDrive(12,"USB 3",64_000_000_000,["W:"],id,"",true,false);
Check(Rules.CanConfirm(disk,image,true,"USB 3"),"Exact device name, backup and verified image");
Check(!Rules.CanConfirm(disk,image,true,"usb 3") && !Rules.CanConfirm(disk,image,true,"USB 3 "),"Case and spaces matter");
Check(!Rules.CanConfirm(disk,image,false,"USB 3"),"Backup acknowledgment is required");
Check(!Rules.CanConfirm(disk with {SystemDisk=true},image,true,"USB 3"),"Reject system disks");
Check(!Rules.CanConfirm(disk with {Removable=false},image,true,"USB 3"),"Reject fixed disks");
Check(!Rules.CanConfirm(disk,null,true,"USB 3") && !Rules.CanConfirm(disk,image with {Digest=""},true,"USB 3"),"Require the current build result");
Check(!Rules.CanConfirm(disk,image with {Size=65_000_000_000},true,"USB 3"),"The whole image must fit");
Check(!Rules.CanConfirm(disk with {Size=30_499_999_999},image,true,"USB 3"),"Enforce 32 GB label minimum");
Check(new Part("cpu","","unsupported","","","").Blocks && !new Part("gpu","","unsupported","","","").Blocks,"Only CPU or firmware blocks the check");
Check(Rules.AccountProblem("User_27","test","test")=="","Account passes");
Check(new[]{"","1bad","_bad","ab;","a b","élan",new string('x',32)}.All(n=>Rules.AccountProblem(n,"test","test")!=""),"Match the core's username rules");
Check(Rules.AccountProblem("User","😀😀","😀😀")!="" && Rules.AccountProblem("User","pass","Pass")!="" &&
        Rules.AccountProblem("User","a\nbcd","a\nbcd")!="","Count Unicode scalars and reject controls or mismatches");
const string sample = "terms\n";
string sha = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(sample)));
var phase = new Phase();
foreach (string line in new[]{"not json", "{malformed", "{\"event\":\"future\"}", "{\"event\":\"disk\",\"bus\":\"USB\",\"number\":1}"}) phase.Read(line);
Check(phase.Disks.Count==0,"Ignore noise and disks with unknown system status");
phase.Read(JsonSerializer.Serialize(new { @event="license",text=sample,sha256=sha }));
phase.Read("""{"event":"error","code":"license","text":"not accepted"}""");
phase.Require("license",3,"");
Check(Rules.LicenseMatches(sample,sha),"Expected preview exit 3 with matching license hash");
Refuses(()=>phase.Require("license",0,""),"No implicit license acceptance");
Check(!Rules.LicenseMatches("changed",sha),"Reject different terms");
var early = new Phase();
early.Read("""{"event":"built","out":"example"}""");
early.Read("""{"event":"done"}""");
Refuses(()=>early.Require("build",0,""),"Do not mistake an intermediate done for a complete image");
Refuses(()=>new Phase().Require("write",0,""),"Require readback completion");
var free = new EnvironmentInfo(650_000_000_000,80_000_000_000,28_000_000_000,"E:",false,0,false);
Check(free.Problem().Contains("E:"),"Host storage limits take precedence over virtual capacity");
Check((free with {VirtualDiskFree=65_000_000_000}).Problem()=="","Enough space on both physical drives");
Check((free with {VirtualDiskFree=50_000_000_000,Cached=18_754_553_255}).Problem()=="","Use the existing WSL download");
Check((free with {Busy=true}).Problem().Contains("already building"),"A running build blocks a second download");
Check((free with {VirtualDiskFree=80_000_000_000,SameDrive=true}).Problem()!="","Count shared-drive space once");
Check((free with {Resume=true}).Problem()=="","Recognize a complete cached build");
var native = new EnvironmentInfo(120_000_000_000,120_000_000_000,null,"C:",true,0,false,false,"native",16,13,21);
Check(native.Native && native.Problem()=="","Native mode: enough space on the profile drive");
Check((native with {LinuxFree=60_000_000_000,WindowsFree=60_000_000_000}).Problem().Contains("needs"),"Native mode: the build and the image must fit together");
Check((native with {LinuxFree=75_000_000_000,Cached=18_754_553_255,Resume=true}).Problem()=="","Native mode: a complete cached build only needs the image");
Check((native with {LinuxFree=40_000_000_000}).Problem()!="","Native mode: too little room is refused");
Check((native with {Busy=true}).Problem().Contains("already building on this PC"),"Native mode: a running build blocks a second one");
Check((native with {Clang=0}).Problem()!="" && !(native with {Clang=0}).Problem().Contains("WSL"),"Native mode: no WSL wording");
Check((native with {Resume=true,LinuxFree=31_000_000_000,Cached=19_000_000_000}).Problem()=="","Native mode: resume needs only the image space");
Check(EnvironmentInfo.From(JsonDocument.Parse("""{"event":"probe","free":100000000000,"used":0,"clang":21,"cached":0,"resume":false,"busy":false,"mode":"native","cores":8,"jobs":6}""").RootElement)
    is { Native: true, Cores: 8, Jobs: 6, VirtualDiskFree: null },"Parse the native probe without reading WSL settings");
Check(Rules.VirtualSlack(340_000_000_000,320_000_000_000)==20_000_000_000,"Count space freed inside the WSL virtual disk");
Check(Rules.VirtualSlack(300_000_000_000,320_000_000_000)==0,"Never count negative virtual slack");
var building = new Activity { ImageOnly = true };
building.Apply("step","write","",0,0,"",0);
Check(!building.CurrentTitle!.Contains("USB"),"The build never says it is writing the USB drive");
Check(StepNames.Title("source") != Texts.Working && StepNames.Title("seal") != Texts.Working,"Bridge step ids have plain names");

// ---- design checks (DESIGN.md 2.1, 5.10, 6.4, 7). Colour tokens are repeated from App/Desk.cs. ----
double Lum(uint rgb) {
    double Ch(int shift) { double c = ((rgb >> shift) & 0xFF) / 255.0; return c <= 0.03928 ? c / 12.92 : Math.Pow((c + 0.055) / 1.055,2.4); }
    return 0.2126 * Ch(16) + 0.7152 * Ch(8) + 0.0722 * Ch(0);
}
double Contrast(uint a, uint b) { double x = Lum(a), y = Lum(b); return (Math.Max(x,y) + 0.05) / (Math.Min(x,y) + 0.05); }
(uint fg, uint bg, string name)[] pairs = [
    (0x111111,0xFFFFFF,"ink on paper"),(0x3A3A3C,0xFFFFFF,"ink2 on paper"),(0x55555A,0xFFFFFF,"muted on paper"),
    (0x55555A,0xD1D1D2,"muted on desk"),(0x111111,0xD1D1D2,"ink on desk"),(0x111111,0xEFEFF0,"ink on pale"),
    (0x55555A,0xEFEFF0,"muted on pale"),(0xD7191F,0xFFFFFF,"red on paper"),(0xFFF6F3,0xD7191F,"on-red on red"),
    (0x141A04,0xC6F04E,"works chip"),(0xFFDAD6,0x4C070B,"no chip")];
foreach (var (fg, bg, name) in pairs) Check(Contrast(fg,bg) >= 4.5,$"Contrast {name} is at least 4.5 to 1");
Check(Contrast(0xD7191F,0xD1D1D2) < 4.5,"Red is not used as text on the desk");

string[] codes = ["license","network","timeout","space","assets","fetch","args","platform","confirm","disk","system-disk","fixed-disk",
    "too-small","drive-gone","admin","wsl","native","failed"];
string[] jargon = ["exception","stderr","stdin","exit code","0x","errno"];
foreach (var code in codes) {
    var f = Failures.For(code,"raw core text","a hint",3,"tail line");
    Check(f.Message.Length > 0 && f.Todo.Length > 0 && !jargon.Any(w => (f.Message + f.Todo).Contains(w,StringComparison.OrdinalIgnoreCase)),
        $"Error row {code} is plain words");
    Check(f.Details.Contains("Code: " + code) && f.Details.Contains("raw core text") && f.Details.Contains("Exit code: 3") &&
        f.Details.Contains("tail line"),$"Error row {code} keeps the raw text in Details");
}
Check(Failures.For("something-new").Message == "Something went wrong." && Failures.For(null).Action == ErrorAction.TryAgain,"Unknown codes use the fallback");
Check(Failures.For("windows","x").Message == "It stopped before it finished.","The Windows helper's generic code means it stopped");
Check(Failures.For("admin").Todo.Contains("when Windows asks"),"The admin row names Windows");
Check(Failures.From(new TimeoutException("slow")).Code == "timeout" && Failures.From(new FileNotFoundException("x")).Code == "assets","Timeouts and missing files map to their rows");
Check(Failures.From(new CoreFailure("license","x"),"failed").Code == "license" && Failures.From(new CoreFailure("weird","x"),"license").Code == "license","Core codes win, unknown ones take the step's row");
Check(Failures.For("space").Action == ErrorAction.GoBack && Failures.For("disk").Action == ErrorAction.ChooseAnother,"Buttons follow the table");

Check(StepNames.Title("download") == "Downloading macOS from Apple…" && StepNames.Title("seal-the-deal") == Texts.Working,"Unknown step ids show Working…");
var eta = new Eta();
Check(eta.Text(0) == null,"No estimate before there is data");
eta.Add(0.10,0); eta.Add(0.60,12);
Check(eta.Text(12) == "about 1 minute left","Estimate after ten seconds of data");
var act = new Activity();
act.Apply("step","download","",0,0,"",0);
act.Apply("progress","","",8_437_500_000,18_750_000_000,"bytes",1);
act.Apply("warn","","m27aot: example",0,0,"",1);
act.Apply("warn","","m27aot: example",0,0,"",1);
Check(act.ProgressLine(1).StartsWith("8.4 GB of 18.8 GB  /  45%  /  ") && act.Notes.Count == 1 && act.CurrentTitle == "Downloading macOS from Apple…",
    "Progress line, de-duplicated notes and step titles");

Check(Rules.AccountProblem("aiyan","abc","abc") == Texts.PasswordShort && Rules.AccountProblem("aiyan","abcd","abce") == Texts.PasswordMismatch &&
    Rules.AccountProblem("1x","abcd","abcd") == Texts.UserProblem && Rules.AccountProblem("aiyan","abcd","abcd") == "","Account messages follow DESIGN 6.4");
var small = new UsbDrive(3,"Tiny",8_000_000_000,[],id,"",true,false);
Check(small.Problem(0) == Texts.ReasonTooSmall && disk.Problem(image.Size) == "" && (disk with {Removable=false}).Problem(0) == Texts.ReasonNotRemovable &&
    disk.Problem(70_000_000_000) == Texts.ReasonImageTooBig,"Drive reasons follow DESIGN 7.3");
var inner = new UsbDrive(1,"WDC",1_000_000_000_000,["D:"],id,"",false,false,"SATA");
Check(inner.Internal && inner.Problem(0) == Texts.ReasonNotRemovable && inner.Problem(0,true) == "" &&
    (inner with {SystemDisk=true}).Problem(0,true) == Texts.ReasonNotRemovable,"Internal drives need the advanced tick and a system disk never qualifies");
Check(Rules.CanConfirm(inner,image,true,"WDC",true) && !Rules.CanConfirm(inner,image,true,"WDC"),"Confirm accepts an internal drive only with the tick");
Check(disk.Detail == "64.0 GB  /  Disk 12  /  W:" || disk.Detail.StartsWith("64"),"Drive card detail line");
Check(inner.Location == "Disk 1, Internal" && small.VolumeText == Texts.NoVolumes,"Location and volume text");

Check(Updates.Compare("1.10.0","1.9.0") > 0 && Updates.Compare("1.2.3","1.2.3") == 0 && Updates.ParseVersion("1.2") == null,"Versions compare number by number");
var releases = """
[{"tag_name":"installer-v1.9.0","html_url":"u9","assets":[]},
 {"tag_name":"installer-v1.10.0","html_url":"u10","assets":[{"name":"SHA256SUMS","browser_download_url":"s"}]},
 {"tag_name":"installer-v2.0.0","draft":true},{"tag_name":"installer-v3.0.0","prerelease":true},
 {"tag_name":"v4.0.0"},{"tag_name":"installer-v1.2.3-beta"}]
""";
var newest = Updates.Newest(releases);
Check(newest is { Version: "1.10.0", PageUrl: "u10" } && newest.Assets["SHA256SUMS"] == "s","Newest release skips drafts, prereleases and other tags");
Check(Updates.Offer("1.2.3","1.3.0","""{"installer":"1.3.0"}""") &&
    !Updates.Offer("1.2.3","1.2.3","""{"installer":"1.2.3","core":"core-b"}""") &&
    !Updates.Offer("1.2.3","1.2.2","""{"installer":"1.3.0"}"""),"Offer only a newer installer version");
Check(Failures.For("core").Message == "That version couldn’t be downloaded.","A failed version download says what to do");
var files = new Dictionary<string,string> { ["m.json"] = "m", ["m.json.sig"] = "s" };
Task<byte[]> Get(string url) => Task.FromResult(System.Text.Encoding.UTF8.GetBytes(url == "m" ? "{}" : "sig"));
Task Good(string path) => Task.CompletedTask;
Task Bad(string path) => Task.FromException(new CoreFailure("signature","the signature does not match"));
var signedDir = Path.Combine(Path.GetTempPath(),"anathema-checks-" + Guid.NewGuid().ToString("N"));
Check(await Releases.Signed(files,"m.json",signedDir,Get,Good) == "{}","A signed manifest is accepted");
Check(await Releases.Signed(files,"m.json",signedDir,Get,Bad) == null,"A bad signature is refused");
Check(await Releases.Signed(new() { ["m.json"] = "m" },"m.json",signedDir,Get,Good) == null,"An unsigned manifest is refused");
Directory.Delete(signedDir,true);
var hex = new string('a',64);
Check(Releases.InstallerMatches("""{"installer":"1.2.3"}""","1.2.3") &&
    !Releases.InstallerMatches("""{"installer":"1.2.2"}""","1.2.3"),"An installer manifest must match its release");
// Self-update: the download has to match a SHA256SUMS the helper accepts.
var updateDir = Path.Combine(Path.GetTempPath(),"anathema-update-checks-" + Guid.NewGuid().ToString("N"));
Directory.CreateDirectory(updateDir);
var payload = Path.Combine(updateDir,"a.zip");
File.WriteAllText(payload,"genuine");
var sumsText = "version: 1.2.4\n" + Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(File.ReadAllBytes(payload))) + "  a.zip\n";
var release = new Dictionary<string,string> { ["SHA256SUMS"] = "sums", ["SHA256SUMS.sig"] = "sig" };
Task<byte[]> Sums(string url) => Task.FromResult(System.Text.Encoding.UTF8.GetBytes(url == "sums" ? sumsText : "sig"));
async Task<bool> Accepts(Dictionary<string,string> assets, Func<string,Task> verify, string current = "1.2.3", string releaseVersion = "1.2.4") {
    try { await using var held = await Releases.SignedDownload(assets,"a.zip",payload,updateDir,Sums,verify,current,releaseVersion); return true; }
    catch (IOException) { return false; }
}
Check(await Accepts(release,Good),"A download matching the signed SHA256SUMS is accepted");
Check(!await Accepts(release,Bad),"A SHA256SUMS with a bad signature is refused");
Check(!await Accepts(new() { ["SHA256SUMS"] = "sums" },Good),"An unsigned SHA256SUMS is refused");
Check(!await Accepts(release,Good,"1.2.4") && !await Accepts(release,Good,"1.3.0"),"A signed release that isn't newer is refused");
Check(!await Accepts(release,Good,releaseVersion:"1.2.5"),"A signed version that differs from the tag is refused");
var signedSums = sumsText;
sumsText = signedSums[(signedSums.IndexOf('\n')+1)..];
Check(!await Accepts(release,Good),"A SHA256SUMS without a version line is refused");
sumsText = signedSums;
File.WriteAllText(payload,"tampered");
Check(!await Accepts(release,Good),"A tampered download is refused");
Directory.Delete(updateDir,true);
var coreFeed = """
[{"tag_name":"core-v1.9.0","assets":[{"name":"core-manifest.json","browser_download_url":"a"},{"name":"core-manifest.json.sig","browser_download_url":"b"}]},
 {"tag_name":"core-v1.10.0","assets":[{"name":"core-manifest.json","browser_download_url":"a"},{"name":"core-manifest.json.sig","browser_download_url":"b"}]},
 {"tag_name":"core-v2.0.0","assets":[{"name":"core-manifest.json","browser_download_url":"a"}]},
 {"tag_name":"core-v3.0.0","prerelease":true,"assets":[]}]
""";
Check(Releases.Cores(coreFeed).Select(c=>c.Version).SequenceEqual(["1.10.0","1.9.0"]),"Core releases: signed only, newest first");
var coreJson = """{"format":1,"version":"1.10.0","macos":"26C62","bundles":{"linux-x86_64":{"name":"b.tar.gz","sha256":"HEX","size":5}}}""".Replace("HEX",hex);
var coreAssets = new Dictionary<string,string> { ["b.tar.gz"] = "u" };
Check(Releases.Core(coreJson,"1.10.0",coreAssets) is { MacOS: "26C62", Size: 5 } &&
    Releases.Core(coreJson,"1.9.0",coreAssets) == null && Releases.Core(coreJson,"1.10.0",[]) == null,"A core manifest must fit its release");
Check(Texts.Names.Length == 9 && Texts.Names[5] == "Choose a USB drive" && Texts.Headlines.Length == 9,"Nine step names, with USB drive in the picker");

if (args.Contains("--live")) {
    var bridge = new Bridge();
    var host = await bridge.Run("check");
    Check(host.Parts.Any(p=>p.Kind=="gpu") && host.Issue.StartsWith("https://github.com/summythq/anathema-hwdb/"),"Native PCI scan and hwdb draft");
    var drives = await bridge.Run("disks");
    Check(drives.Disks.All(d=>!d.SystemDisk),"Only non-system USB devices");
    var env = (await bridge.Run("probe")).Environment!;
    Check(env.LinuxFree>0 && (!env.Native || env.Clang >= 17),"Pinned bundle (" + env.Mode + ")");
    Console.WriteLine("Storage check: " + env.Problem());
    var terms=await bridge.Run("license");
    Check(terms.License.Length>0 && Rules.LicenseMatches(terms.License,terms.Digest),"Preview real terms without accepting");
}
Console.WriteLine($"{count} checks passed.");

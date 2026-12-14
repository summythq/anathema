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
var free = new EnvironmentInfo(650_000_000_000,80_000_000_000,28_000_000_000,"E:",false,0,21,false);
Check(free.Problem().Contains("E:"),"Host storage limits take precedence over virtual capacity");
Check((free with {VirtualDiskFree=65_000_000_000}).Problem()=="","Enough space on both physical drives");
Check((free with {VirtualDiskFree=50_000_000_000,Cached=18_754_553_255}).Problem()=="","Use the existing WSL download");
Check((free with {Busy=true}).Problem().Contains("already building"),"A running build blocks a second download");
Check((free with {VirtualDiskFree=80_000_000_000,SameDrive=true}).Problem()!="","Count shared-drive space once");
Check((free with {Resume=true}).Problem()=="","Recognize a complete cached build");
if (args.Contains("--live")) {
    var bridge = new Bridge();
    var host = await bridge.Run("check");
    Check(host.Parts.Any(p=>p.Kind=="gpu") && host.Issue.StartsWith("https://github.com/summythq/anathema-hwdb/"),"Native PCI scan and hwdb draft");
    var drives = await bridge.Run("disks");
    Check(drives.Disks.All(d=>!d.SystemDisk),"Only non-system USB devices");
    var env = (await bridge.Run("probe")).Environment!;
    Check(env.LinuxFree>0 && env.Clang >= 17,"Pinned WSL 2 bundle and Clang");
    Console.WriteLine("Storage check: " + env.Problem());
    var terms=await bridge.Run("license");
    Check(terms.License.Length>0 && Rules.LicenseMatches(terms.License,terms.Digest),"Preview real terms without accepting");
}
Console.WriteLine($"{count} checks passed.");

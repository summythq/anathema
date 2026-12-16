using System.Runtime.InteropServices.WindowsRuntime;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.Graphics.Imaging;
using static Anathema.Desk;

namespace Anathema;

/// A stand-in for the helper: same events, same failures, nothing real is touched (`--mock`, `--snapshot`).
internal sealed class MockBridge : Bridge
{
    internal string Scenario = "ok";
    internal bool Missing;
    /// "check", "fetch", "build" or "write": wait here (so a snapshot can be taken) until released or cancelled.
    internal string? Hold;
    internal bool HoldIgnoresCancel;
    internal string[] BuildStop = [];
    internal TaskCompletionSource Gate = new(TaskCreationOptions.RunContinuationsAsynchronously);

    internal override bool Available => !Missing;

    private static string Hex(char c) => new(c,64);

    private static string[] CheckLines(bool bad)
    {
        string[] items = [
            Part("cpu",bad ? "Intel(R) Pentium(R) 4" : "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz",bad ? "unsupported" : "supported",
                bad ? "Too old for macOS 27" : "Your processor is supported. It runs on one core for now","cpu:0x06c3","family 6 model 60 stepping 3"),
            Part("ram","15.9 GB","supported","","",""),
            Part("firmware",bad ? "Legacy BIOS" : "UEFI",bad ? "unsupported" : "supported",bad ? "Boot in UEFI mode and turn CSM off" : "","",""),
            Part("secure-boot","Secure Boot off","supported","","",""),
            Part("storage","Intel SATA RAID","partial","Works on at least one PC like yours, not widely tested","8086:2822","Intel RAID mode, driven as AHCI"),
            Part("network","Intel I217-LM","unknown","Built in, but untested on hardware","8086:153a","e1000e-class controller, no verdict yet"),
            Part("gpu","Intel HD Graphics 4600","partial","Shows the desktop, but there is no graphics acceleration yet","8086:0412","Framebuffer only, drawn in software"),
            Part("audio","Intel HD Audio","unknown","Sound output on real hardware is unverified","8086:8c20","Class 0x0403"),
            Part("usb","Intel xHCI","partial","Keyboard, mouse and storage work. At most 15 ports","8086:8c31","xHCI over the loader"),
            JsonSerializer.Serialize(new { @event = "machine", board = "Dell OptiPlex 9020",
                issue = "https://github.com/summythq/anathema-hwdb/issues/new?title=Dell+OptiPlex+9020" }),
        ];
        return items;
    }

    private static string Part(string item,string name,string status,string detail,string id,string technical) =>
        JsonSerializer.Serialize(new { @event = "check", item, name, status, detail, id, technical });

    private static string Disk(uint n,string model,long size,string bus,bool removable,bool system,string[] volumes) =>
        JsonSerializer.Serialize(new { @event = "disk", id = "disk" + n, number = n, model, size, volumes, removable, system, bus,
            blocked = "", fingerprint = Hex("0123456789abcdef"[(int)n]) });

    internal static string LicenseText() => File.ReadAllText(Path.Combine(AppContext.BaseDirectory,"Assets","Mock","license.txt"));

    internal override async Task<Phase> Run(string command,CancellationToken ct = default,Action<JsonElement>? progress = null,
        string? argument = null,char[]? password = null)
    {
        ct.ThrowIfCancellationRequested();
        await Task.Delay(20,CancellationToken.None);
        var phase = new Phase();
        void Feed(params string[] lines) { foreach (var l in lines) phase.Read(l,progress); }
        async Task Wait(string at) {
            if (Hold != at) return;
            if (HoldIgnoresCancel) await Gate.Task; else await Gate.Task.WaitAsync(ct);
        }
        switch (command) {
            case "limits":
                foreach (var t in new[]{"No GPU acceleration","No Wi-Fi or Bluetooth","No driver for most Ethernet controllers",
                    "No sound on real hardware","Spotlight has no search window and `say` is silent","Apple Account services do not work"})
                    Feed(JsonSerializer.Serialize(new { @event = "limitation", text = t }));
                return phase;
            case "check":
                await Wait("check");
                if (Scenario == "check-error") throw new CoreFailure("failed","reading the PCI bus: access denied","",1);
                if (Scenario == "check-empty") throw new CoreFailure("failed","The check step returned an incomplete response.",incomplete:true);
                Feed(CheckLines(Scenario == "bad-hardware"));
                return phase;
            case "probe":
                await Wait("probe");
                if (Scenario == "wsl-missing") throw new CoreFailure("wsl","Cannot launch WSL.");
                // The Windows numbers come from the real machine in a real run. Here they are fixed.
                phase.SetEnvironment(new EnvironmentInfo(650_000_000_000,Scenario == "space" ? 21_000_000_000 : 212_400_000_000,
                    Scenario == "space" ? null : 480_000_000_000,"C:",true,0,21,false));
                return phase;
            case "license":
                await Wait("license");
                if (Scenario == "license-error") throw new CoreFailure("failed","error sending request for url (https://swscan.apple.com/)",
                    "check the internet connection and try again",1);
                Feed(JsonSerializer.Serialize(new { @event = "license", sha256 = Hex('0'), text = LicenseText() }));
                phase.ForceLicense(LicenseText(),Hex('0'));
                return phase;
            case "fetch":
                Feed(JsonSerializer.Serialize(new { @event = "license", sha256 = Hex('0'), text = LicenseText() }));
                phase.ForceLicense(LicenseText(),Hex('0'));
                Feed(EvStep("catalog"),JsonSerializer.Serialize(new { @event = "log", level = "info", text = "Apple product 142-68308: 18750000000 bytes" }),
                    EvStep("download"),JsonSerializer.Serialize(new { @event = "warn", text = "m27aot: usr/libexec/examplehelperd: unsupported instruction" }),
                    EvProgress(8_437_500_000,18_750_000_000,"bytes"));
                await Wait("fetch");
                return phase;
            case "build":
                await Wait("build");
                foreach (var line in BuildStop) Feed(line);
                if (BuildStop.Length > 0) await Wait("build-stop");
                if (Scenario == "build-error") {
                    Feed(EvStep("root"),EvProgress(164_800,412_000,"files"));
                    throw new CoreFailure("failed","step root: the dyld cache has an unexpected layout","",1);
                }
                Feed(EvStep("extract"),EvStep("aot"),EvStep("root"),EvStep("apfs"),EvStep("kernel"),EvStep("esp"));
                phase.SetImage(new BuiltImage(30_279_000_064,Hex('b'),Texts.NextSteps(false)));
                return phase;
            case "disks":
                await Wait("disks");
                if (Scenario == "disks-error") throw new CoreFailure("disk","list failed");
                if (Scenario != "no-disks")
                    Feed(Disk(4,"SanDisk Ultra",61_530_439_680,"USB",true,false,["W:"]),
                        Disk(5,"Kingston DataTraveler",31_004_295_168,"USB",true,false,[]),
                        Disk(6,"Generic Flash Disk",8_004_304_896,"USB",true,false,["X:"]),
                        Disk(1,"WDC WD10EZEX",1_000_204_886_016,"SATA",false,false,["D:"]),
                        Disk(0,"Samsung SSD 870 EVO",500_107_862_016,"SATA",false,true,["C:"]));
                if (Scenario == "none-qualify") phase.Disks.RemoveAll(d => d.Size >= 30_500_000_000);
                return phase;
        }
        return phase;
    }

    internal static string EvStep(string id) => JsonSerializer.Serialize(new { @event = "step", id, title = "x" });
    internal static string EvProgress(long done,long total,string unit) =>
        JsonSerializer.Serialize(new { @event = "progress", done, total, unit });

    internal override async Task Write(UsbDrive selected,BuiltImage image,bool backup,string typed,Action<JsonElement> progress,
        bool allowFixed = false,Action? onApproved = null)
    {
        void Send(string line) { var p = new Phase(); p.Read(line,progress); }
        if (Hold == "write-approval") await Gate.Task;
        if (Scenario == "admin") throw new CoreFailure("admin","Windows reported that the administrator prompt was declined (error 1223).");
        if (Scenario == "drive-gone") throw new CoreFailure("drive-gone","The USB drive changed since it was chosen.");
        onApproved?.Invoke();
        Send(EvStep("write"));
        Send(EvProgress(13_625_000_000,30_279_000_000,"bytes"));
        if (Hold == "write") await Gate.Task;
        if (Scenario == "write-error") throw new CoreFailure("failed","writing at byte 18253611008: Input/output error","",1);
        Send(EvProgress(30_279_000_000,30_279_000_000,"bytes"));
        Send(EvStep("verify"));
        Send(EvProgress(21_000_000_000,30_279_000_000,"bytes"));
        if (Hold == "verify") await Gate.Task;
        Send(EvProgress(30_279_000_000,30_279_000_000,"bytes"));
    }
}

internal sealed partial class InstallerWindow
{
    private Grid? snapshotHost;

    /// At scale s the window content is laid out at 982 x 704 DIPs and drawn s times larger, so the picture is device pixels.
    private FrameworkElement WrapForSnapshot(double scale)
    {
        root.Width = 982; root.Height = 704;
        root.HorizontalAlignment = HorizontalAlignment.Left;
        root.VerticalAlignment = VerticalAlignment.Top;
        root.RenderTransform = new ScaleTransform { ScaleX = scale, ScaleY = scale };
        snapshotHost = new Grid { Width = 982 * scale, Height = 704 * scale, Background = Paint(Ground) };
        snapshotHost.Children.Add(root);
        return snapshotHost;
    }

    private MockBridge Mock => (MockBridge)bridge;

    private async Task Settle()
    {
        for (int i = 0; i < 3; i++) {
            try { await Task.WhenAny(lastWork,Task.Delay(600)); } catch { }
            await Task.Delay(120);
        }
    }

    private async Task Capture(string dir,string name,double height = 704)
    {
        await Settle();
        double scale = options.SnapshotScale ?? 1;
        if (height != 704) { root.Height = height; snapshotHost!.Height = height * scale; await Task.Delay(250); }
        var rtb = new RenderTargetBitmap();
        int w = (int)Math.Round(982 * scale), h = (int)Math.Round(height * scale);
        await rtb.RenderAsync(snapshotHost,w,h);
        var pixels = await rtb.GetPixelsAsync();
        Directory.CreateDirectory(dir);
        using var file = File.Create(Path.Combine(dir,name + ".png"));
        var encoder = await BitmapEncoder.CreateAsync(BitmapEncoder.PngEncoderId,file.AsRandomAccessStream());
        encoder.SetPixelData(BitmapPixelFormat.Bgra8,BitmapAlphaMode.Premultiplied,(uint)rtb.PixelWidth,(uint)rtb.PixelHeight,96,96,pixels.ToArray());
        await encoder.FlushAsync();
        if (height != 704) { root.Height = 704; snapshotHost!.Height = 704 * scale; }
    }

    private void ResetMock(string scenario = "ok")
    {
        Mock.Scenario = scenario; Mock.Missing = false; Mock.Hold = null; Mock.HoldIgnoresCancel = false; Mock.BuildStop = [];
        Mock.Gate = new(TaskCreationOptions.RunContinuationsAsynchronously);
        options.OpenDetails = false;
        pending?.Cancel(); writing = false; dialogOpen = false; CloseSnapshotDialog();
        updateState = UpdateState.None; updateLater = false;
    }

    private void SeedLicense() => licenseHash = new string('0',64);
    private void SeedImage() => built = new BuiltImage(30_279_000_064,new string('b',64),Texts.NextSteps(false));

    private static T? Find<T>(DependencyObject root,Func<T,bool> match) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++) {
            var child = VisualTreeHelper.GetChild(root,i);
            if (child is T t && match(t)) return t;
            if (Find(child,match) is { } found) return found;
        }
        return null;
    }

    private async Task Fill(string name,string pass,string again)
    {
        fName!.Text = name; fPass!.Password = pass; fAgain!.Password = again;
        await Task.Delay(250);
        revealAccount!();
        await Task.Delay(900);
    }

    internal async Task RunSnapshots(string dir)
    {
        try {
            await Task.Delay(1500);
            await Walk(dir);
            File.WriteAllText(Path.Combine(dir,"done.txt"),"ok");
        } catch (Exception e) {
            Directory.CreateDirectory(dir);
            File.WriteAllText(Path.Combine(dir,"error.txt"),e.ToString());
        }
        Application.Current.Exit();
    }

    private async Task Walk(string dir)
    {
        Task S(string n,double h = 704) => Capture(dir,n,h);
        var pickerImage = () => { SeedImage(); };
        // 01 welcome
        ResetMock(); ShowWelcome(); limitations = ["No GPU acceleration","No Wi-Fi or Bluetooth","No driver for most Ethernet controllers",
            "No sound on real hardware","Spotlight has no search window and say is silent","Apple Account services do not work"];
        await S("01-welcome");
        _ = ShowLimits(); await S("01-welcome-limitations-dialog");
        CloseSnapshotDialog(); dialogOpen = false; _ = ShowLicenses(); await S("01-welcome-licenses-dialog");
        ResetMock(); Mock.Missing = true; ShowWelcome(); await S("01-welcome-core-missing");
        ResetMock(); ShowWelcome(); offer = new("installer-v9.9.9","9.9.9","",[]); updateState = UpdateState.Available; RefreshBanner();
        await S("01-welcome-update-banner");
        updateState = UpdateState.Working; RefreshBanner(); await S("01-welcome-update-working");
        updateState = UpdateState.FellBack; RefreshBanner(); await S("01-welcome-update-fallback");
        ResetMock(); SeedImage(); showInternal = false; ShowPicker(true); await S("01-usb-drives-page");

        // 02 check
        ResetMock(); Mock.Hold = "check"; ShowCheck(); await S("02-check-reading"); Mock.Gate.TrySetResult(); await Settle();
        ResetMock(); ShowCheck(); await S("02-check"); await S("02-check-full",1500);
        skipTick!.IsChecked = true; await S("02-check-other-pc-ticked");
        ResetMock("bad-hardware"); otherPC = false; ShowCheck(); await S("02-check-blocked",1500);
        ResetMock(); options.OpenDetails = true; ShowCheck(); await S("02-check-details-open",1500);
        ResetMock(); otherPC = false; ShowCheck(); await Settle(); _ = HardwareDraft(hardware!); await S("02-check-add-hardware-dialog");
        ResetMock("check-empty"); ShowCheck(); await S("02-check-no-parts");
        ResetMock("check-error"); ShowCheck(); await S("02-check-error");
        ResetMock("wsl-missing"); ShowCheck(); await S("02-check-wsl-unavailable");

        // 03 license
        ResetMock(); Mock.Hold = "license"; ShowLicense(); await S("03-license-loading"); Mock.Gate.TrySetResult(); await Settle();
        ResetMock(); ShowLicense(); await S("03-license");
        ResetMock("license-error"); ShowLicense(); await S("03-license-error");

        // 04 account
        ResetMock(); SeedLicense(); user = ""; ShowAccount(); await S("04-account-empty");
        await Fill("aiyan","hunter22","hunter22"); await S("04-account");
        await Fill("aiyan","hunter22","hunter23"); await S("04-account-mismatch");
        await Fill("1bad","",""); await S("04-account-bad-name");
        ResetMock("space"); SeedLicense(); ShowAccount(); await Fill("aiyan","hunter22","hunter22"); await S("04-account-no-space");

        // 05 build
        string[] mid = [MockBridge.EvStep("catalog"),MockBridge.EvStep("download"),MockBridge.EvProgress(8_437_500_000,18_750_000_000,"bytes")];
        ResetMock(); SeedLicense(); user = "aiyan"; Mock.Hold = "fetch"; ShowBuild("hunter22".ToCharArray(),new string('0',64));
        await Settle(); activity!.Model.Estimate.Fixed = "about 12 minutes left"; activity.Redraw(); await S("05-build");
        Mock.Gate.TrySetResult(); Mock.Hold = null; pending?.Cancel(); await Settle();
        ResetMock(); SeedLicense(); Mock.Hold = "build"; Mock.BuildStop = [MockBridge.EvStep("catalog"),MockBridge.EvStep("apfs")];
        Mock.Hold = "build-stop"; ShowBuild("hunter22".ToCharArray(),new string('0',64)); await S("05-build-indeterminate");
        Mock.Gate.TrySetResult(); await Settle();
        ResetMock(); SeedLicense(); Mock.Hold = "fetch"; Mock.HoldIgnoresCancel = true; ShowBuild("hunter22".ToCharArray(),new string('0',64));
        await Settle(); Press(cancelButton); await S("05-build-stopping"); Mock.Gate.TrySetResult(); await Settle();
        ResetMock(); SeedLicense(); ShowBuild("hunter22".ToCharArray(),new string('0',64)); await S("05-build-finished");
        ResetMock(); SeedLicense(); Mock.Hold = "fetch"; ShowBuild("hunter22".ToCharArray(),new string('0',64));
        await Settle(); Press(cancelButton); await S("05-build-cancelled");
        ResetMock("build-error"); SeedLicense(); ShowBuild("hunter22".ToCharArray(),new string('0',64)); await S("05-build-error");
        ResetMock("build-error"); options.OpenDetails = true; SeedLicense(); ShowBuild("hunter22".ToCharArray(),new string('0',64)); await S("05-build-error-details-open",900);
        ResetMock(); SeedLicense(); Mock.Hold = "fetch"; ShowBuild("hunter22".ToCharArray(),new string('0',64)); await Settle();
        _ = Dialog(Texts.StopBuildingTitle,Voice(Texts.StopBuildingBody,20),(Texts.StopBuild,false),(Texts.KeepBuilding,true));
        await S("05-build-stop-dialog"); CloseSnapshotDialog(); dialogOpen = false; Mock.Gate.TrySetResult(); pending?.Cancel(); await Settle();

        // 06 drive
        ResetMock(); SeedImage(); Mock.Hold = "disks"; ShowPicker(false); await S("06-drive-loading"); Mock.Gate.TrySetResult(); await Settle();
        ResetMock(); SeedImage(); showInternal = false; ShowPicker(false); await S("06-drive-none-selected");
        var card = Find<DriveCard>(body,c => c.IsEnabled); if (card != null) card.IsChecked = true; await S("06-drive");
        ResetMock(); SeedImage(); showInternal = true; ShowPicker(false); await S("06-drive-internal-on",1000); showInternal = false;
        ResetMock("no-disks"); SeedImage(); ShowPicker(false); await S("06-drive-empty");
        ResetMock("none-qualify"); SeedImage(); ShowPicker(false); await S("06-drive-none-qualify");

        // 07 confirm
        ResetMock(); SeedImage(); user = "aiyan"; showInternal = false; ShowPicker(false); await Settle();
        card = Find<DriveCard>(body,c => c.IsEnabled); if (card != null) card.IsChecked = true; ShowConfirm(); await S("07-confirm");
        confirmBackup!.IsChecked = true; confirmTyped!.Text = "SanDisk Ultra"; await S("07-confirm-ready");
        ResetMock(); SeedImage(); showInternal = true; ShowPicker(false); await Settle();
        selected = lastDisks!.Disks.First(d => d.Number == 1); ShowConfirm(); await S("07-confirm-internal",1000); showInternal = false;

        // 08 write
        async Task<(UsbDrive, BuiltImage)> Ready() {
            ResetMock(); SeedImage(); showInternal = false; ShowPicker(false); await Settle();
            selected = lastDisks!.Disks.First(d => d.Number == 4); return (selected, built!);
        }
        var (drive, image) = await Ready(); Mock.Hold = "write-approval"; var wt = ShowWrite(drive,image,true,drive.Name);
        await S("08-write-waiting-admin"); Mock.Gate.TrySetResult(); await Settle(); await wt;
        (drive, image) = await Ready(); Mock.Hold = "write"; wt = ShowWrite(drive,image,true,drive.Name); await Task.Delay(200);
        await S("08-write");
        _ = Dialog(Texts.KeepWritingTitle,Voice(Texts.KeepWritingBody,20),(Texts.KeepWriting,true)); await S("08-write-keep-writing-dialog");
        CloseSnapshotDialog(); dialogOpen = false; Mock.Gate.TrySetResult(); await Settle(); await wt;
        (drive, image) = await Ready(); Mock.Hold = "verify"; wt = ShowWrite(drive,image,true,drive.Name); await Task.Delay(200);
        await S("08-write-reading-back"); Mock.Gate.TrySetResult(); await wt;
        (drive, image) = await Ready(); Mock.Scenario = "admin"; await ShowWrite(drive,image,true,drive.Name); await S("08-write-admin-refused");
        (drive, image) = await Ready(); Mock.Scenario = "write-error"; await ShowWrite(drive,image,true,drive.Name); await S("08-write-error");
        (drive, image) = await Ready(); Mock.Scenario = "drive-gone"; await ShowWrite(drive,image,true,drive.Name); await S("08-write-drive-gone");

        // 09 done
        (drive, image) = await Ready(); user = "aiyan"; await ShowWrite(drive,image,true,drive.Name);
        await S("09-done",960);
        Press(Find<Button>(body,b => b.Content as string == Texts.MakeReport)); await Task.Delay(120); await S("09-done-making-report",960);
        await Task.Delay(800); await S("09-done-report",960);
        (drive, image) = await Ready(); await ShowWrite(drive,image,true,drive.Name); Reports.Fail = true;
        Press(Find<Button>(body,b => b.Content as string == Texts.MakeReport)); await Task.Delay(800); await S("09-done-report-failed",1100);
        Reports.Fail = false;

        // focus rings, keyboard only
        ResetMock(); ShowWelcome(); await Settle(); defaultButton!.Focus(FocusState.Keyboard); await S("10-focus-primary");
        ResetMock(); SeedImage(); showInternal = false; ShowPicker(false); await Settle();
        card = Find<DriveCard>(body,c => c.IsEnabled); card?.Focus(FocusState.Keyboard); await S("10-focus-card");
        ResetMock(); SeedLicense(); ShowAccount(); await Settle(); fName!.Focus(FocusState.Keyboard); await S("10-focus-field");
    }
}

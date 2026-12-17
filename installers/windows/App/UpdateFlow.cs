using System.Diagnostics;
using System.Net.Http;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

internal enum UpdateState { None, Available, Working, FellBack }

internal sealed partial class InstallerWindow
{
    private UpdateState updateState;
    private bool updateLater, updateChecked;
    private ReleaseOffer? offer;
    private static readonly HttpClient Http = MakeHttp();

    private static HttpClient MakeHttp()
    {
        var c = new HttpClient { Timeout = TimeSpan.FromSeconds(5) };
        c.DefaultRequestHeaders.UserAgent.ParseAdd("Anathema-Installer/" + Updates.AppVersion);
        c.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return c;
    }

    /// At most one check per launch. Any failure means nothing happens and nothing is said (CONTRACT.md).
    private async Task CheckUpdates()
    {
        if (updateChecked) return;
        updateChecked = true;
        try {
            if (options.MockUpdate != null) {
                offer = new("installer-v9.9.9","9.9.9",Repository+"/releases/tag/installer-v9.9.9",[]);
            } else {
                var release = Updates.Newest(await Http.GetStringAsync("https://api.github.com/repos/summythq/anathema/releases?per_page=30"));
                if (release == null) return;
                // An unsigned or badly signed manifest is the same as no update.
                var folder = Path.Combine(Path.GetTempPath(),"anathema-manifest-" + Guid.NewGuid().ToString("N"));
                var manifest = await Releases.Signed(release.Assets,Releases.InstallerManifestName,folder,
                    url => Http.GetByteArrayAsync(url), path => bridge.Run("verify",argument:path));
                if (manifest == null || !Releases.InstallerMatches(manifest,release.Version)) return;
                if (!Updates.Offer(BundleInfo.Load(),Updates.AppVersion,release.Version,manifest)) return;
                offer = release;
            }
            updateState = UpdateState.Available;
            RefreshBanner();
        } catch { /* The app stays usable if release metadata is unavailable. */ }
    }

    /// The banner sits between the headline and the panel and is held back while a build or a write runs (5.8).
    private void RefreshBanner()
    {
        bool held = current is Step.Build or Step.Write || writing;
        if (updateState == UpdateState.None || updateLater || held || offer == null) {
            bannerHost.Visibility = Visibility.Collapsed;
            return;
        }
        var message = SystemText(updateState switch {
            UpdateState.Working => Texts.UpdateWorking, UpdateState.FellBack => Texts.UpdateFellBack, _ => Texts.UpdateAvailable
        },15,Ink,true);
        message.VerticalAlignment = VerticalAlignment.Center;
        var row = Columns(0,-1);
        row.ColumnSpacing = 12;
        row.Put(message);
        var buttons = Stack(8,true);
        if (updateState != UpdateState.Working) {
            if (updateState == UpdateState.Available) {
                var update = Desk.Button(Texts.Update,()=>_=ApplyUpdate());
                update.MinHeight = 32;
                buttons.Children.Add(Framed(update,false));
            }
            var later = Desk.Button(Texts.Later,()=>{ updateLater = true; RefreshBanner(); });
            later.MinHeight = 32;
            buttons.Children.Add(Framed(later,false));
        }
        row.Put(buttons,1);
        var layers = new Grid();
        layers.Children.Add(new Border { Background = Paint(Ink), Margin = new(4,4,0,0) });
        layers.Children.Add(new Border { Background = Paint(Paper), BorderBrush = Paint(Ink), BorderThickness = new(2),
            Margin = new(0,0,4,4), Padding = new(14,4,14,4), Child = row });
        bannerHost.Margin = new(0,0,0,4);
        bannerHost.Child = layers;
        bannerHost.Visibility = Visibility.Visible;
    }

    private void ShowBannerIfAny() => RefreshBanner();

    private async Task ApplyUpdate()
    {
        if (offer == null || current is Step.Build or Step.Write || writing) return;
        updateState = UpdateState.Working;
        RefreshBanner();
        Announce(Texts.UpdateWorking,false);
        try {
            if (options.MockUpdate == "fail") throw new IOException("mock");
            if (options.MockUpdate != null) return;
            await Task.Run(()=>Install(offer, path => bridge.Run("verify",argument:path)));
        } catch (Exception) {
            updateState = UpdateState.FellBack;
            RefreshBanner();
            Open(offer.PageUrl);
        }
    }

    /// Download, check the sha256 against the Ed25519-signed SHA256SUMS, then swap the files after this app exits.
    private static async Task Install(ReleaseOffer release, Func<string,Task> verify)
    {
        string name = $"Anathema-windows-{release.Version}.zip";
        if (!release.Assets.TryGetValue(name,out var zipUrl))
            throw new IOException("The release has no Windows download.");
        var work = Path.Combine(Path.GetTempPath(),"anathema-update-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(work);
        using var long5 = new HttpClient { Timeout = TimeSpan.FromMinutes(10) };
        long5.DefaultRequestHeaders.UserAgent.ParseAdd("Anathema-Installer/" + Updates.AppVersion);
        var zip = Path.Combine(work,name);
        await using (var file = File.Create(zip))
            await (await long5.GetStreamAsync(zipUrl)).CopyToAsync(file);
        var fresh = Path.Combine(work,"new");
        // Extract from the handle that was verified.
        await using (var held = await Releases.SignedDownload(release.Assets,name,zip,work,
            url => Http.GetByteArrayAsync(url), verify, Updates.AppVersion))
            System.IO.Compression.ZipFile.ExtractToDirectory(held,fresh);
        var exe = Path.Combine(fresh,"Anathema.exe");
        // As on macOS: if this app carries a platform signature, the new one must too.
        if (!File.Exists(exe) || Environment.ProcessPath is { } running && SignatureValid(running) && !SignatureValid(exe))
            throw new IOException("The new app is not signed.");
        // Replace the file the person started. AppContext.BaseDirectory is the temporary unpack folder.
        var current = Environment.ProcessPath ?? throw new IOException("Cannot find this app.");
        var probe = current + ".write-test";
        File.WriteAllText(probe,"");
        File.Delete(probe);
        var script = Path.Combine(work,"swap.cmd");
        File.WriteAllText(script,
            "@echo off\r\nchcp 65001 >nul\r\nping -n 3 127.0.0.1 >nul\r\n" +
            $"copy /y \"{exe}\" \"{current.Replace("%","%%")}\" >nul\r\n" +
            $"start \"\" \"{current.Replace("%","%%")}\"\r\n");
        Process.Start(new ProcessStartInfo("cmd.exe","/c \"" + script + "\"") { CreateNoWindow = true, UseShellExecute = false });
        Environment.Exit(0);
    }

    private static bool SignatureValid(string path)
    {
        try {
            using var p = Process.Start(new ProcessStartInfo("powershell.exe",
                $"-NoProfile -NonInteractive -Command \"(Get-AuthenticodeSignature -LiteralPath '{path.Replace("'","''")}').Status\"")
                { RedirectStandardOutput = true, UseShellExecute = false, CreateNoWindow = true })!;
            var status = p.StandardOutput.ReadToEnd().Trim();
            p.WaitForExit(15000);
            return status == "Valid";
        } catch { return false; }
    }
}

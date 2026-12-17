using System.Net.Http;
using System.Security.Cryptography;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using static Anathema.Desk;

namespace Anathema;

/// The version dropdown on Welcome. Published cores come from GitHub with a signed manifest; the bundle built into
/// this installer is always there, so it still works offline.
internal sealed partial class InstallerWindow
{
    private List<CoreRelease> cores = [];
    private CoreRelease? chosenCore;
    private bool coreChosen, coresRequested;
    private ComboBox? coreBox;

    private static string CoreFolder(string version) => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Anathema","cores",version);

    /// Once per launch. A failure leaves only the built-in version, and says nothing.
    private async Task LoadCores()
    {
        if (coresRequested) return;
        coresRequested = true;
        try {
            var found = new List<CoreRelease>();
            foreach (var (version,assets) in Releases.Cores(await Http.GetStringAsync(Releases.Feed))) {
                var json = await Releases.Signed(assets,Releases.ManifestName,CoreFolder(version),
                    url => Http.GetByteArrayAsync(url), path => bridge.Run("verify",argument:path));
                if (json != null && Releases.Core(json,version,assets) is { } core) found.Add(core);
            }
            cores = found;
            // Newest by default, unless the person already picked or has left Welcome.
            if (!coreChosen && current == Step.Welcome) chosenCore = cores.FirstOrDefault();
            FillCoreBox();
        } catch { /* The built-in version stays. */ }
    }

    private void AddCorePicker()
    {
        coreBox = new ComboBox { MinWidth = 360, CornerRadius = new(0) };
        AutomationProperties.SetName(coreBox,Texts.VersionLabel);
        FillCoreBox();
        coreBox.SelectionChanged += (sender,_) => {
            if (sender is ComboBox { SelectedItem: ComboBoxItem item }) { chosenCore = item.Tag as CoreRelease; coreChosen = true; }
        };
        var row = Stack(12,true);
        var label = SystemText(Texts.VersionLabel,16,Ink,true);
        label.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(label);
        row.Children.Add(coreBox);
        body.Children.Add(row);
    }

    private void FillCoreBox()
    {
        if (coreBox == null) return;
        bool byUser = coreChosen;
        var selected = chosenCore;
        coreBox.Items.Clear();
        foreach (var core in cores)
            coreBox.Items.Add(new ComboBoxItem { Content = $"{core.Version} · macOS {core.MacOS}", Tag = core });
        coreBox.Items.Add(new ComboBoxItem { Content = Texts.BuiltInVersion });
        int index = selected == null ? cores.Count : cores.IndexOf(selected);
        coreBox.SelectedIndex = index < 0 ? cores.Count : index;
        chosenCore = selected;
        coreChosen = byUser;
    }

    /// Downloads the chosen core if needed and points the helper at it. The helper checks the signature again.
    private async Task UseCore(CancellationToken token)
    {
        var core = chosenCore;
        if (core == null) {
            Environment.SetEnvironmentVariable("ANATHEMA_CORE",null);
            Phase.ExpectedBuild = Phase.BuiltInBuild;
            return;
        }
        try { await Download(core,token); }
        catch (Exception e) when (e is HttpRequestException or IOException or UnauthorizedAccessException) {
            throw new CoreFailure("core",e.Message);
        }
        Phase.ExpectedBuild = core.MacOS;
    }

    private async Task Download(CoreRelease core, CancellationToken token)
    {
        var folder = CoreFolder(core.Version);
        var file = Path.Combine(folder,core.Name);
        if (!await Matches(file,core,token)) {
            var partial = file + ".partial";
            using var client = new HttpClient { Timeout = TimeSpan.FromMinutes(30) };
            client.DefaultRequestHeaders.UserAgent.ParseAdd("Anathema-Installer/" + Updates.AppVersion);
            using (var response = await client.GetAsync(core.Assets[core.Name],HttpCompletionOption.ResponseHeadersRead,token)) {
                response.EnsureSuccessStatusCode();
                await using var source = await response.Content.ReadAsStreamAsync(token);
                await using var target = File.Create(partial);
                var buffer = new byte[1 << 20];
                long total = 0, shown = -1;
                int read;
                body.Children.Clear();
                var percent = Voice("",18,Muted);
                body.Children.Add(Loading(Texts.CoreDownloading(core.Version),""));
                body.Children.Add(percent);
                while ((read = await source.ReadAsync(buffer,token)) > 0) {
                    total += read;
                    if (total > core.Size) break;
                    await target.WriteAsync(buffer.AsMemory(0,read),token);
                    if (total * 100 / core.Size != shown) percent.Text = Texts.CoreDownloaded(shown = total * 100 / core.Size);
                }
            }
            body.Children.Clear();
            body.Children.Add(Loading(Texts.LicenseLoading));
            if (!await Matches(partial,core,token)) {
                File.Delete(partial);
                throw new CoreFailure("core","The download did not match its signed checksum.");
            }
            File.Move(partial,file,true);
        }
        Environment.SetEnvironmentVariable("ANATHEMA_CORE",folder);
    }

    private static async Task<bool> Matches(string path, CoreRelease core, CancellationToken token)
    {
        if (!File.Exists(path) || new FileInfo(path).Length != core.Size) return false;
        await using var stream = File.OpenRead(path);
        return Convert.ToHexString(await SHA256.HashDataAsync(stream,token)).ToLowerInvariant() == core.Sha256;
    }
}

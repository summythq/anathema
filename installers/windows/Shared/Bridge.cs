using System.ComponentModel;
using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Anathema;

internal sealed class Bridge
{
    private readonly string path = Path.Combine(AppContext.BaseDirectory,"anathema-bridge.exe");
    private static readonly UTF8Encoding Utf8 = new(false);
    private static readonly TimeSpan QuickTimeout = TimeSpan.FromMinutes(2);

    private ProcessStartInfo StartInfo(string command, string[] args)
    {
        if (!File.Exists(path)) throw new FileNotFoundException("The Windows helper is missing. Reinstall Anathema.");
        var info = new ProcessStartInfo(path) {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true,
            RedirectStandardInput = true, StandardInputEncoding = Utf8,
            StandardOutputEncoding = Utf8, StandardErrorEncoding = Utf8
        };
        info.ArgumentList.Add(command);
        foreach (var value in args) info.ArgumentList.Add(value);
        return info;
    }

    private static async Task<string> TailAsync(StreamReader reader)
    {
        var tail = new StringBuilder();
        var chars = new char[4096];
        int count;
        while ((count = await reader.ReadAsync(chars).ConfigureAwait(false)) > 0) {
            tail.Append(chars,0,count);
            if (tail.Length > 4096) tail.Remove(0,tail.Length - 4096);
        }
        return tail.ToString().Replace("\0","");
    }

    private async Task CancelAsync(Process child, string? session)
    {
        try {
            if (child.HasExited) return;
            if (session != null) {
                using var signal = Process.Start(StartInfo("cancel",[session]))!;
                signal.StandardInput.Close();
                await signal.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(10));
                await child.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(12));
            }
        }
        catch (Exception e) when (e is TimeoutException or IOException or Win32Exception or InvalidOperationException) { }
        finally {
            try { if (!child.HasExited) child.Kill(entireProcessTree:true); }
            catch (Exception e) when (e is Win32Exception or InvalidOperationException) { }
        }
    }

    internal async Task<Phase> Run(string command, CancellationToken ct = default,
        Action<JsonElement>? progress = null, string? argument = null, char[]? password = null)
    {
        ct.ThrowIfCancellationRequested();
        string? session = command is "license" or "fetch" or "build" ? Guid.NewGuid().ToString("N") : null;
        var args = new List<string>();
        if (session != null) args.Add(session);
        if (argument != null) args.Add(argument);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct);
        if (command is not ("build" or "fetch")) timeout.CancelAfter(QuickTimeout);
        using var child = Process.Start(StartInfo(command,args.ToArray())) ?? throw new IOException("Cannot start the installer.");
        var stderr = TailAsync(child.StandardError);
        var phase = new Phase();
        try {
            if (password != null) {
                child.StandardInput.NewLine = "\n";
                await child.StandardInput.WriteLineAsync(password.AsMemory(),timeout.Token);
                Array.Clear(password);
            }
            child.StandardInput.Close();
            while (await child.StandardOutput.ReadLineAsync(timeout.Token) is { } line) {
                phase.Read(line,progress);
            }
            await child.WaitForExitAsync(timeout.Token);
            timeout.Token.ThrowIfCancellationRequested();
            phase.Require(command,child.ExitCode,await stderr);
            return phase;
        }
        catch (OperationCanceledException) {
            await CancelAsync(child,session);
            if (ct.IsCancellationRequested) throw;
            throw new TimeoutException("This step took too long. Check WSL and your network, then try again.");
        }
        catch {
            await CancelAsync(child,session);
            throw;
        }
        finally { if (password != null) Array.Clear(password); }
    }

    [DllImport("kernel32.dll",SetLastError=true)]
    private static extern bool GetNamedPipeClientProcessId(Microsoft.Win32.SafeHandles.SafePipeHandle pipe, out uint pid);

    internal async Task Write(UsbDrive selected, BuiltImage image, bool backup, string typed, Action<JsonElement> progress)
    {
        if (!Rules.CanConfirm(selected,image,backup,typed)) throw new InvalidOperationException("Confirm the selected USB drive first.");
        var fresh = await Run("disks");
        if (!fresh.Disks.Any(d => d.Number == selected.Number && d.Fingerprint == selected.Fingerprint &&
            d.Name == selected.Name && d.Size == selected.Size && d.Problem(image.Size) == ""))
            throw new IOException("The USB drive changed. Rescan and select it again.");
        var session = Guid.NewGuid().ToString("N");
        await using var pipe = new NamedPipeServerStream("Anathema-"+session, PipeDirection.InOut,1,
            PipeTransmissionMode.Byte, PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
        Process child;
        try {
            child = Process.Start(new ProcessStartInfo(path) {
                Verb = "runas", UseShellExecute = true, Arguments = "write " + session, WindowStyle = ProcessWindowStyle.Hidden
            }) ?? throw new IOException("The USB writer could not start.");
        }
        catch (Win32Exception e) when (e.NativeErrorCode == 1223) {
            throw new InvalidOperationException("Administrator access is needed to write the stick.");
        }
        using (child) {
            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(30));
            var connected = pipe.WaitForConnectionAsync(deadline.Token);
            var exited = child.WaitForExitAsync();
            if (await Task.WhenAny(connected,exited) != connected)
                throw new IOException("The writer stopped before connecting. Reopen the installer and try again.");
            await connected;
            if (!GetNamedPipeClientProcessId(pipe.SafePipeHandle,out var client) || client != child.Id)
                throw new IOException("The writer could not be identified. Nothing was sent.");
            await using var writer = new StreamWriter(pipe,Utf8,4096,leaveOpen:true) { AutoFlush = true, NewLine = "\n" };
            using var reader = new StreamReader(pipe,Utf8,false,4096,leaveOpen:true);
            var request = JsonSerializer.Serialize(new {
                number=selected.Number, fingerprint=selected.Fingerprint, typed, backup, size=image.Size, digest=image.Digest
            });
            var phase = new Phase();
            await writer.WriteLineAsync(request);
            // Never cancel the elevated worker, including if the progress channel drops.
            try {
                while (await reader.ReadLineAsync() is { } line) phase.Read(line,progress);
            }
            finally { await exited; }
            phase.Require("write",child.ExitCode,"The USB writer stopped before confirming readback.");
        }
    }
}

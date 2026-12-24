namespace Anathema.Kit;

/// <summary>Auto mode: the whole flow with no clicks. Used by CI and the tests.</summary>
public static class Autorun
{
    public static bool Requested(IEnumerable<string> args, Func<string, string?> env)
    {
        foreach (var a in args)
        {
            if (string.Equals(a, "--autorun", StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }
        return env("ANATHEMA_FLASH_AUTORUN") == "1";
    }

    /// <summary>Returns 0 at Done and 1 on any failure. Writes the next steps (or the failure) to <paramref name="logPath"/> when given.</summary>
    public static async Task<int> RunAsync(IFlashRunner? runner, string cacheDir, string? logPath)
    {
        using var c = new Controller(runner, cacheDir, TimeSpan.Zero);
        var code = await Flow(c).ConfigureAwait(false);
        var text = code == 0
            ? string.Join(Environment.NewLine, c.NextSteps.Select((s, i) => (i + 1) + ". " + s))
            : "Failed: " + (c.Problem?.Message ?? Text(c)) + Environment.NewLine + (c.Problem?.Details ?? "");
        if (!string.IsNullOrEmpty(logPath))
        {
            try
            {
                File.WriteAllText(logPath, text + Environment.NewLine);
            }
            catch (Exception)
            {
                // the exit code still says what happened
            }
        }
        return code;
    }

    private static string Text(Controller c)
    {
        if (c.HelperMissing)
        {
            return "A part of this app is missing. Download the installer again.";
        }
        return c.Notice.Length > 0 ? c.Notice : "It stopped before it finished.";
    }

    private static async Task<int> Flow(Controller c)
    {
        if (c.HelperMissing)
        {
            return 1;
        }
        await c.BeginAsync().ConfigureAwait(false);
        if (c.Screen != Screen.ChooseDrive)
        {
            return 1;
        }
        for (var i = 0; i < 5 && c.Drives.Count == 0; i++)
        {
            await c.RefreshDrivesAsync().ConfigureAwait(false);
            if (c.Drives.Count == 0)
            {
                await Task.Delay(1000).ConfigureAwait(false);
            }
        }
        if (c.Drives.Count == 0)
        {
            return 1;
        }
        var drive = c.Drives[0];
        // Only the plain file a debug helper lists in place of a drive. Nobody confirms anything here, so never a real one.
        if (drive.Id != "testfile")
        {
            return 1;
        }
        c.Select(drive);
        if (c.Screen != Screen.Confirm)
        {
            return 1;
        }
        c.SetTyped(drive.Confirm);
        await c.EraseAsync().ConfigureAwait(false);
        return c.Screen == Screen.Done ? 0 : 1;
    }
}

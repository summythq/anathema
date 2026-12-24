using System.Globalization;

namespace Anathema.Kit;

/// <summary>Numbers as plain words: decimal units, one decimal at most.</summary>
public static class Format
{
    public static string Bytes(long n)
    {
        if (n < 0)
        {
            n = 0;
        }
        var inv = CultureInfo.InvariantCulture;
        if (n >= 1_000_000_000L)
        {
            return (n / 1e9).ToString("0.#", inv) + " GB";
        }
        if (n >= 1_000_000L)
        {
            return (n / 1e6).ToString("0.#", inv) + " MB";
        }
        if (n >= 1_000L)
        {
            return (n / 1e3).ToString("0.#", inv) + " KB";
        }
        return n.ToString(inv) + " B";
    }

    /// <summary>A download as "about X" wants it: whole gigabytes, or the plain size below one.</summary>
    public static string RoundBytes(long n) =>
        n < 1_000_000_000L ? Bytes(n) : Math.Round(n / 1e9, MidpointRounding.AwayFromZero).ToString("0", CultureInfo.InvariantCulture) + " GB";

    /// <summary>
    /// The size on the box of the smallest drive that holds <paramref name="n"/> bytes. Drives hold a little less than
    /// they say (a "16 GB" one about 15.5).
    /// </summary>
    public static string SoldSize(long n)
    {
        foreach (var gb in new long[] { 4, 8, 16, 32, 64, 128, 256, 512 })
        {
            if (n <= gb * 968_750_000L)
            {
                return gb + " GB";
            }
        }
        return Bytes(n);
    }

    public static int Percent(long done, long total)
    {
        if (total <= 0)
        {
            return 0;
        }
        var p = (int)(done * 100 / total);
        return Math.Clamp(p, 0, 100);
    }

    /// <summary><c>{done} of {total}  /  {percent}%  /  about {n} minutes left</c>, leaving out what is unknown.</summary>
    /// <param name="from">What was already there when the step began (a download carried on), left out of the rate.</param>
    public static string ProgressLine(long done, long total, TimeSpan elapsed, long from = 0)
    {
        if (total <= 0)
        {
            return done > 0 ? Bytes(done) : "";
        }
        var parts = new List<string>
        {
            Bytes(done) + " of " + Bytes(total),
            Percent(done, total) + "%",
        };
        if (done >= total)
        {
            return string.Join("  /  ", parts);
        }
        if (done > from && elapsed.TotalSeconds >= 5 && Percent(done, total) >= 1)
        {
            var left = elapsed.TotalSeconds * (total - done) / (done - from);
            var minutes = (int)Math.Ceiling(left / 60.0);
            parts.Add(minutes <= 1 ? "about a minute left" : "about " + minutes + " minutes left");
        }
        else
        {
            parts.Add("Estimating the time…");
        }
        return string.Join("  /  ", parts);
    }
}

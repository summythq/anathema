using System.Text;

namespace Anathema.Kit;

/// <summary>Quoting for a command line that cmd.exe reads and then hands to a program.</summary>
public static class CmdQuote
{
    /// <summary>
    /// Wraps one argument in double quotes. Inside double quotes cmd.exe treats &amp; | &lt; &gt; ^ as plain text.
    /// Three things stay dangerous and are refused instead of escaped: a double quote (it would end the quoting),
    /// a percent sign (cmd expands %NAME% even inside quotes) and line breaks or NUL.
    /// Backslashes in front of the closing quote are doubled so the program does not read them as an escape.
    /// </summary>
    public static string Arg(string arg)
    {
        foreach (var c in arg)
        {
            if (c == '"' || c == '%' || c == '\r' || c == '\n' || c == '\0')
            {
                throw new ArgumentException("This text cannot be passed safely to cmd.exe.", nameof(arg));
            }
        }
        var sb = new StringBuilder(arg.Length + 2);
        sb.Append('"');
        sb.Append(arg);
        var trailing = 0;
        for (var i = arg.Length - 1; i >= 0 && arg[i] == '\\'; i--)
        {
            trailing++;
        }
        sb.Append('\\', trailing);
        sb.Append('"');
        return sb.ToString();
    }

    public static bool IsSafe(string arg)
    {
        try
        {
            Arg(arg);
            return true;
        }
        catch (ArgumentException)
        {
            return false;
        }
    }

    /// <summary>
    /// The parameters for <c>cmd.exe</c>: <c>/d /c ""exe" arg arg &gt; "out""</c>. <c>/d</c>: without the commands the registry may hold for every start of cmd. The outer pair of quotes is the one
    /// cmd removes, so the inner quoting survives.
    /// </summary>
    public static string CmdParameters(string exe, IEnumerable<string> args, string outputFile)
    {
        var sb = new StringBuilder();
        sb.Append("/d /c \"");
        sb.Append(Arg(exe));
        foreach (var a in args)
        {
            sb.Append(' ');
            sb.Append(Arg(a));
        }
        sb.Append(" > ");
        sb.Append(Arg(outputFile));
        sb.Append('"');
        return sb.ToString();
    }
}

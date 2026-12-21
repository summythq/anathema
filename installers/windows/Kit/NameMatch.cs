namespace Anathema.Kit;

/// <summary>The typed confirmation: it must equal the text the helper asks for exactly (spaces around it are ignored).</summary>
public static class NameMatch
{
    public static bool Matches(Drive drive, string? typed)
    {
        if (typed is null)
        {
            return false;
        }
        var asked = drive.Confirm.Trim();
        if (asked.Length == 0)
        {
            return false;
        }
        return string.Equals(typed.Trim(), asked, StringComparison.Ordinal);
    }
}

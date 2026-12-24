using System.Text.Json;

namespace Anathema.Kit;

/// <summary>One partition as the bar draws it. Kind: "this" (the one that can be made smaller), "data" or "system".</summary>
public sealed record RoomPart(long Offset, long Size, string Kind, string Letter);

/// <summary>One <c>room</c> event: a Windows volume that could give room to macOS, or why it can't.</summary>
public sealed class RoomInfo
{
    public int Disk { get; init; }
    public string Volume { get; init; } = "";
    public string Letter { get; init; } = "";
    public string Label { get; init; } = "";
    public string Model { get; init; } = "";
    public long DiskSize { get; init; }
    public long Size { get; init; }
    public long Used { get; init; }
    public long Least { get; init; }
    public long Most { get; init; }
    public long Suggest { get; init; }
    public bool BitLocker { get; init; }
    /// <summary>Windows did not say whether the drive is encrypted: it is taken to be.</summary>
    public bool BitLockerUnknown { get; init; }
    /// <summary>Said on the plan: something that could not be checked.</summary>
    public string Warning { get; init; } = "";
    /// <summary>With reason "already": the free space there is, and what to do with it.</summary>
    public long Free { get; init; }
    public IReadOnlyList<string> Steps { get; init; } = Array.Empty<string>();
    public string Confirm { get; init; } = "";
    public bool Ok { get; init; }
    public string Reason { get; init; } = "";
    public string Why { get; init; } = "";
    public string Hint { get; init; } = "";
    public IReadOnlyList<RoomPart> Parts { get; init; } = Array.Empty<RoomPart>();

    internal static RoomInfo Read(JsonElement e)
    {
        static string Str(JsonElement e, string n) => e.TryGetProperty(n, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";
        static long Num(JsonElement e, string n) => e.TryGetProperty(n, out var v) && v.ValueKind == JsonValueKind.Number && v.TryGetInt64(out var i) ? i : 0;
        static bool Bool(JsonElement e, string n) => e.TryGetProperty(n, out var v) && v.ValueKind == JsonValueKind.True;
        var parts = new List<RoomPart>();
        if (e.TryGetProperty("parts", out var list) && list.ValueKind == JsonValueKind.Array)
        {
            foreach (var p in list.EnumerateArray())
            {
                if (p.ValueKind == JsonValueKind.Object)
                {
                    parts.Add(new RoomPart(Num(p, "offset"), Num(p, "size"), Str(p, "kind"), Str(p, "letter")));
                }
            }
        }
        return new RoomInfo
        {
            Disk = (int)Num(e, "disk"),
            Volume = Str(e, "volume"),
            Letter = Str(e, "letter"),
            Label = Str(e, "label"),
            Model = Str(e, "model"),
            DiskSize = Num(e, "disk_size"),
            Size = Num(e, "size"),
            Used = Num(e, "used"),
            Least = Num(e, "least"),
            Most = Num(e, "most"),
            Suggest = Num(e, "suggest"),
            BitLocker = Bool(e, "bitlocker"),
            BitLockerUnknown = Bool(e, "bitlocker_unknown"),
            Warning = Str(e, "warning"),
            Free = Num(e, "free"),
            Steps = e.TryGetProperty("steps", out var steps) && steps.ValueKind == JsonValueKind.Array
                ? steps.EnumerateArray().Where(x => x.ValueKind == JsonValueKind.String).Select(x => x.GetString() ?? "").ToArray()
                : Array.Empty<string>(),
            Confirm = Str(e, "confirm"),
            Ok = Bool(e, "ok"),
            Reason = Str(e, "reason"),
            Why = Str(e, "why"),
            Hint = Str(e, "hint"),
            Parts = parts,
        };
    }
}

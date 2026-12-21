using Anathema.Kit;

namespace Anathema.Tests;

/// <summary>Scripted helper: each command gets the events the test wants.</summary>
public sealed class FakeRunner : IFlashRunner
{
    public List<IReadOnlyList<string>> Calls { get; } = new();
    public Func<IReadOnlyList<string>, IEnumerable<string>> Script { get; set; } = _ => Array.Empty<string>();
    public int ExitCode { get; set; }
    public bool Declined { get; set; }

    public Task<FlashResult> RunAsync(IReadOnlyList<string> args, Action<FlashEvent> onEvent, CancellationToken ct) =>
        Task.FromResult(Play(args, onEvent));

    public Task<FlashResult> WriteAsync(IReadOnlyList<string> args, Action<FlashEvent> onEvent) =>
        Task.FromResult(Declined ? new FlashResult { ExitCode = -1, Declined = true } : Play(args, onEvent));

    private FlashResult Play(IReadOnlyList<string> args, Action<FlashEvent> onEvent)
    {
        lock (Calls)
        {
            Calls.Add(args);
        }
        FlashEvent? lastError = null;
        var done = false;
        foreach (var line in Script(args))
        {
            var e = FlashEvent.Parse(line);
            if (e is null)
            {
                continue;
            }
            if (e.Kind == "error")
            {
                lastError = e;
            }
            if (e.Kind == "done")
            {
                done = true;
            }
            onEvent(e);
        }
        return new FlashResult { ExitCode = lastError is null ? ExitCode : 1, SawDone = done, LastError = lastError };
    }

    public static string Disk(string id, string model, bool ok, long size = 16_000_000_000) =>
        "{\"event\":\"disk\",\"id\":\"" + id + "\",\"model\":\"" + model + "\",\"serial\":\"SN0C41\",\"identity\":\"aa\",\"confirm\":\"" + model + " 0C41\",\"size\":" + size + ",\"ok\":" + (ok ? "true" : "false") + ",\"why\":\"no\"}";
}

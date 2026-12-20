using Velopack;

internal static partial class Program
{
#if SYNC_MAIN
    public static void Main() => VelopackApp.Build().Run();
#elif ASYNC_TASK_MAIN
    public static async Task Main()
    {
        VelopackApp.Build().Run();
        await Task.Yield();
    }
#elif ASYNC_TASK_INT_MAIN
    public static async Task<int> Main()
    {
        VelopackApp.Build().Run();
        await Task.Yield();
        return 0;
    }
#elif SYNC_MAIN_CALLING_ASYNC_HELPER
    public static void Main() => InitializeAsync().GetAwaiter().GetResult();
#elif ASYNC_MAIN_WITH_UNRELATED_RUN
    public static async Task Main()
    {
        await Task.Yield();
    }
#endif

#if SYNC_MAIN_CALLING_ASYNC_HELPER || ASYNC_MAIN_WITH_UNRELATED_RUN
    private static async Task InitializeAsync()
    {
        VelopackApp.Build().Run();
        await Task.Yield();
    }
#endif
}

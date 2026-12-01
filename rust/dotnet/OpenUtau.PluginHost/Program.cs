using System.Text;
using OpenUtau.Core;
using Serilog;
using Serilog.Core;
using Serilog.Events;

namespace OpenUtau.PluginHost;

/// <summary>
/// Hosts community phonemizer DLLs for the Rust app. Usage:
/// OpenUtau.PluginHost --plugins &lt;dir&gt; [--data &lt;dir&gt;]
/// Requests and responses are one JSON object per line on stdin/stdout; logs go to stderr.
/// </summary>
public static class Program {
    public static int Main(string[] args) {
        // Plugins may write to the console; only this writer may touch the protocol stream.
        var protocolOut = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { NewLine = "\n" };
        var protocolIn = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));
        Console.SetOut(Console.Error);
        Console.SetIn(TextReader.Null);

        Log.Logger = new LoggerConfiguration()
            .MinimumLevel.Information()
            .WriteTo.Sink(new StderrSink())
            .CreateLogger();
        Encoding.RegisterProvider(CodePagesEncodingProvider.Instance);

        string? pluginsPath = null;
        string? dataPath = null;
        bool includeHostBuiltins = false;
        for (int i = 0; i < args.Length; i++) {
            switch (args[i]) {
                case "--plugins" when i + 1 < args.Length: pluginsPath = args[++i]; break;
                case "--data" when i + 1 < args.Length: dataPath = args[++i]; break;
                case "--include-builtins": includeHostBuiltins = true; break;
            }
        }
        if (string.IsNullOrEmpty(pluginsPath)) {
            Console.Error.WriteLine("Usage: OpenUtau.PluginHost --plugins <dir> [--data <dir>] [--include-builtins]");
            return 2;
        }
        UseDataPath(dataPath ?? Path.GetDirectoryName(Path.GetFullPath(pluginsPath))!);

        var service = new PluginHostService(pluginsPath, includeHostBuiltins);
        string? line;
        while ((line = protocolIn.ReadLine()) != null) {
            if (line.Length == 0) {
                continue;
            }
            protocolOut.WriteLine(service.Handle(line));
            protocolOut.Flush();
        }
        return 0;
    }

    /// <summary>
    /// PathManager puts a portable install's data next to the executable, which is the host's folder here.
    /// Plugins read DictionariesPath and PluginDir from it, so point it at the app's data folder.
    /// Must run before anything reads Preferences, which loads prefs.json from the data folder.
    /// </summary>
    static void UseDataPath(string dataPath) {
        var pathManager = PathManager.Inst;
        typeof(PathManager).GetProperty(nameof(PathManager.DataPath))!.SetValue(pathManager, dataPath);
        if (OperatingSystem.IsWindows()) {
            typeof(PathManager).GetProperty(nameof(PathManager.CachePath))!.SetValue(pathManager, Path.Combine(dataPath, "Cache"));
        }
    }

    sealed class StderrSink : ILogEventSink {
        public void Emit(LogEvent logEvent) {
            var message = $"[{logEvent.Level}] {logEvent.RenderMessage()}";
            if (logEvent.Exception != null) {
                message += Environment.NewLine + logEvent.Exception;
            }
            Console.Error.WriteLine(message);
        }
    }
}

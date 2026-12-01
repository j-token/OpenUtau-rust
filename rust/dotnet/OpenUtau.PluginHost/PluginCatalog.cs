using System.Reflection;
using OpenUtau.Api;
using OpenUtau.Core;
using Serilog;

namespace OpenUtau.PluginHost;

/// <summary>
/// Finds phonemizers in the plugins folder the way DocManager.SearchAllPlugins does,
/// keeping only those from external DLLs: the Rust app ports the builtin ones.
/// </summary>
public static class PluginCatalog {
    const string kBuiltin = "OpenUtau.Plugin.Builtin.dll";

    public static Dictionary<string, PhonemizerFactory> Load(string pluginsPath, bool includeHostBuiltins = false) {
        var factories = new Dictionary<string, PhonemizerFactory>();
        var files = new List<string>();
        try {
            if (Directory.Exists(pluginsPath)) {
                SearchPluginInternal(pluginsPath, files);
            }
        } catch (Exception e) {
            Log.Error(e, "Failed to search plugins.");
        }
        foreach (var file in files) {
            // DocManager deletes this copy instead of loading it; the host must not touch user files.
            if (Path.GetFileName(file) == kBuiltin) {
                continue;
            }
            try {
                if (!IsManagedAssembly(file)) {
                    Log.Information($"Skipping {file}");
                    continue;
                }
                var assembly = Assembly.LoadFile(file);
                AddPhonemizersFromAssembly(assembly, factories);
            } catch (Exception e) {
                Log.Warning(e, $"Failed to load {file}.");
            }
        }
        if (includeHostBuiltins) {
            AddPhonemizersFromAssembly(typeof(PathManager).Assembly, factories);
            try {
                var builtinAsm = Assembly.Load("OpenUtau.Plugin.Builtin");
                AddPhonemizersFromAssembly(builtinAsm, factories);
            } catch (Exception e) {
                Log.Warning(e, "Failed to inspect OpenUtau.Plugin.Builtin assembly.");
            }
        }
        Log.Information($"Found {factories.Count} phonemizers (pluginsPath={pluginsPath}, includeHostBuiltins={includeHostBuiltins})");
        return factories;
    }

    static void AddPhonemizersFromAssembly(Assembly assembly, Dictionary<string, PhonemizerFactory> factories) {
        foreach (var type in assembly.GetExportedTypes()) {
            if (type.IsAbstract || !type.IsSubclassOf(typeof(Phonemizer))) {
                continue;
            }
            var factory = PhonemizerFactory.Get(type);
            if (factory != null) {
                factories.TryAdd(factory.Id, factory);
            }
        }
    }

    static void SearchPluginInternal(string path, List<string> result) {
        if (Directory.EnumerateFiles(path, "plugin.txt", SearchOption.TopDirectoryOnly).Any()) {
            return;
        }
        result.AddRange(Directory.EnumerateFiles(path, "*.dll", SearchOption.TopDirectoryOnly));
        foreach (var directory in Directory.EnumerateDirectories(path, "*", SearchOption.TopDirectoryOnly)) {
            SearchPluginInternal(directory, result);
        }
    }

    // LibraryLoader is internal to OpenUtau.Core; reflection keeps the exact check DocManager uses.
    static readonly MethodInfo isManagedAssembly = typeof(PathManager).Assembly
        .GetType("OpenUtau.LibraryLoader", throwOnError: true)!
        .GetMethod("IsManagedAssembly", BindingFlags.Public | BindingFlags.Static)!;

    static bool IsManagedAssembly(string file) => (bool)isManagedAssembly.Invoke(null, new object[] { file })!;
}

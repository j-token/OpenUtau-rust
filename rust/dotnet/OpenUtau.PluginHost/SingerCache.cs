using System.Reflection;
using OpenUtau.Classic;
using OpenUtau.Core;
using OpenUtau.Core.Ustx;
using Serilog;

namespace OpenUtau.PluginHost;

/// <summary>
/// Loads voicebanks with the original C# loaders, so plugins see the same USinger as in OpenUtau.
/// </summary>
public sealed class SingerCache {
    readonly Dictionary<string, USinger> singersByLocation = new();

    public USinger? Get(SingerDescriptor? descriptor) {
        if (descriptor == null || string.IsNullOrEmpty(descriptor.Location)) {
            return null;
        }
        if (singersByLocation.TryGetValue(descriptor.Location, out var cached)) {
            return cached;
        }
        var singer = descriptor.SingerType == "vogen" ? LoadVogen(descriptor) : LoadVoicebank(descriptor);
        singer.EnsureLoaded();
        Log.Information($"Loaded singer {singer.Id} ({singer.SingerType}) from {descriptor.Location}");
        singersByLocation[descriptor.Location] = singer;
        return singer;
    }

    // ClassicSingerLoader.AdjustSingerType is private; it picks Classic/Enunu/DiffSinger/Voicevox singers.
    static readonly MethodInfo adjustSingerType = typeof(ClassicSingerLoader)
        .GetMethod("AdjustSingerType", BindingFlags.NonPublic | BindingFlags.Static)!;

    static USinger LoadVoicebank(SingerDescriptor descriptor) {
        var file = Path.Combine(descriptor.Location, VoicebankLoader.kCharTxt);
        if (!File.Exists(file)) {
            throw new FileNotFoundException($"Voicebank not found: {file}", file);
        }
        var voicebank = new Voicebank();
        VoicebankLoader.LoadInfo(voicebank, file, BasePathOf(descriptor));
        return (USinger)adjustSingerType.Invoke(null, new object[] { voicebank })!;
    }

    // VogenSingerLoader is internal to OpenUtau.Core.
    static USinger LoadVogen(SingerDescriptor descriptor) {
        var loaderType = typeof(PathManager).Assembly.GetType("OpenUtau.Core.Vogen.VogenSingerLoader", throwOnError: true)!;
        var loader = Activator.CreateInstance(loaderType, BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic,
            null, new object[] { BasePathOf(descriptor) }, null)!;
        return (USinger)loaderType.GetMethod("LoadSinger")!.Invoke(loader, new object[] { descriptor.Location })!;
    }

    /// <summary>
    /// The singers root the voicebank was found under. The C# loader derives the singer id from it,
    /// so when Rust does not know it, it is recovered from the id, which is the path relative to that root.
    /// </summary>
    static string BasePathOf(SingerDescriptor descriptor) {
        if (!string.IsNullOrEmpty(descriptor.BasePath)) {
            return descriptor.BasePath;
        }
        var location = Path.TrimEndingDirectorySeparator(Path.GetFullPath(descriptor.Location));
        var relativeId = descriptor.Id.Replace('/', Path.DirectorySeparatorChar).Replace('\\', Path.DirectorySeparatorChar);
        var suffix = Path.DirectorySeparatorChar + relativeId;
        if (!string.IsNullOrEmpty(relativeId) && location.EndsWith(suffix, StringComparison.OrdinalIgnoreCase)) {
            return location[..^suffix.Length];
        }
        return Path.GetDirectoryName(location) ?? location;
    }
}

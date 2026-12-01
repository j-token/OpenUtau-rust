using System.Reflection;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenUtau.Api;
using OpenUtau.Core.Ustx;
using Serilog;

namespace OpenUtau.PluginHost;

/// <summary>
/// Serves one request line at a time. Every failure becomes an error response for that request.
/// </summary>
public sealed class PluginHostService {
    sealed class Instance {
        public required Phonemizer Phonemizer;
        public USinger? Singer;
        public UProject Project = new();
    }

    public static readonly JsonSerializerOptions JsonOptions = new() {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
    };

    readonly Dictionary<string, PhonemizerFactory> factories;
    readonly Dictionary<long, Instance> instances = new();
    readonly SingerCache singers = new();

    public PluginHostService(string pluginsPath, bool includeHostBuiltins = false) {
        factories = PluginCatalog.Load(pluginsPath, includeHostBuiltins);
    }

    public string Handle(string line) {
        JsonNode? id = null;
        try {
            var request = JsonNode.Parse(line)!.AsObject();
            id = request["id"]?.DeepClone();
            var method = request["method"]?.GetValue<string>() ?? "";
            var parameters = request["params"] ?? new JsonObject();
            var result = Dispatch(method, parameters);
            return new JsonObject { ["id"] = id, ["ok"] = true, ["result"] = result }.ToJsonString();
        } catch (Exception e) {
            var error = e is TargetInvocationException { InnerException: not null } ? e.InnerException : e;
            Log.Error(error, "Request failed.");
            return new JsonObject { ["id"] = id, ["ok"] = false, ["error"] = error.Message }.ToJsonString();
        }
    }

    JsonNode? Dispatch(string method, JsonNode parameters) {
        switch (method) {
            case "list":
                return ToJson(factories.Values.Select(f => new FactoryInfo {
                    Id = f.Id, Name = f.name, Tag = f.tag, Author = f.author, Language = f.language,
                }).ToList());
            case "create":
                return ToJson(Create(Parse<CreateParams>(parameters)));
            case "dispose":
                instances.Remove(Parse<InstanceParams>(parameters).InstanceId);
                return null;
            case "setSinger":
                SetSinger(Parse<SetSingerParams>(parameters));
                return null;
            case "setTiming":
                SetTiming(Parse<SetTimingParams>(parameters));
                return null;
            case "setUp":
                SetUp(Parse<SetUpParams>(parameters));
                return null;
            case "process":
                return ToJson(Process(Parse<ProcessParams>(parameters)));
            case "cleanUp":
                Get(Parse<InstanceParams>(parameters).InstanceId).Phonemizer.CleanUp();
                return null;
            default:
                throw new InvalidOperationException($"Unknown method '{method}'.");
        }
    }

    CreateResult Create(CreateParams p) {
        if (!factories.TryGetValue(p.FactoryId, out var factory)) {
            throw new KeyNotFoundException($"Phonemizer '{p.FactoryId}' is not installed.");
        }
        var phonemizer = factory.Create();
        var instance = new Instance { Phonemizer = phonemizer };
        phonemizer.SetTiming(instance.Project.timeAxis);
        instances[p.InstanceId] = instance;
        return new CreateResult { LegacyMapping = phonemizer.LegacyMapping };
    }

    void SetSinger(SetSingerParams p) {
        var instance = Get(p.InstanceId);
        instance.Singer = singers.Get(p.Singer);
        instance.Phonemizer.SetSinger(instance.Singer!);
    }

    void SetTiming(SetTimingParams p) {
        var instance = Get(p.InstanceId);
        var project = new UProject();
        if (p.Tempos.Count > 0) {
            project.tempos = p.Tempos.Select(t => new UTempo(t.Position, t.Bpm)).ToList();
        }
        if (p.TimeSignatures.Count > 0) {
            project.timeSignatures = p.TimeSignatures.Select(t => new UTimeSignature(t.BarPosition, t.BeatPerBar, t.BeatUnit)).ToList();
        }
        project.timeAxis.BuildSegments(project);
        project.expressions = instance.Project.expressions;
        instance.Project = project;
        instance.Phonemizer.SetTiming(project.timeAxis);
    }

    void SetUp(SetUpParams p) {
        var instance = Get(p.InstanceId);
        var project = instance.Project;
        project.expressions = p.Expressions.Project
            .Select(d => d.ToDescriptor())
            .GroupBy(d => d.abbr)
            .ToDictionary(g => g.Key, g => g.First());
        var track = new UTrack("Track1") {
            Singer = instance.Singer!,
            Phonemizer = instance.Phonemizer,
            TrackNo = 0,
            TrackExpressions = p.Expressions.Track.Select(d => d.ToDescriptor()).ToList(),
        };
        track.VoiceColorExp = p.Expressions.VoiceColor?.ToDescriptor()!;
        track.VoiceColor2Exp = p.Expressions.VoiceColor2?.ToDescriptor()!;
        project.tracks = new List<UTrack> { track };
        var groups = p.Notes.Select(NoteDto.ToNotes).ToArray();
        instance.Phonemizer.SetUp(groups, project, track);
    }

    ProcessResult Process(ProcessParams p) {
        var phonemizer = Get(p.InstanceId).Phonemizer;
        var result = phonemizer.Process(
            NoteDto.ToNotes(p.Notes),
            p.Prev?.ToNote(),
            p.Next?.ToNote(),
            p.PrevNeighbour?.ToNote(),
            p.NextNeighbour?.ToNote(),
            NoteDto.ToNotes(p.Prevs));
        return new ProcessResult {
            Phonemes = (result.phonemes ?? Array.Empty<Phonemizer.Phoneme>()).Select(ph => new PhonemeDto {
                Index = ph.index,
                Phoneme = ph.phoneme ?? "",
                Position = ph.position,
                Error = ph.error?.Message,
                Expressions = (ph.expressions ?? new()).Select(e => new PhonemeExpressionDto { Abbr = e.abbr, Value = e.value }).ToList(),
            }).ToList(),
        };
    }

    Instance Get(long instanceId) => instances.TryGetValue(instanceId, out var instance)
        ? instance
        : throw new KeyNotFoundException($"No phonemizer instance {instanceId}.");

    static T Parse<T>(JsonNode node) => node.Deserialize<T>(JsonOptions)
        ?? throw new ArgumentException($"Missing parameters for {typeof(T).Name}.");

    static JsonNode? ToJson<T>(T value) => JsonSerializer.SerializeToNode(value, JsonOptions);
}

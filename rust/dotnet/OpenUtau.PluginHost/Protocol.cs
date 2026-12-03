using OpenUtau.Api;
using OpenUtau.Core.Ustx;

namespace OpenUtau.PluginHost;

public sealed class FactoryInfo {
    public string Id { get; set; } = "";
    public string Name { get; set; } = "";
    public string Tag { get; set; } = "";
    public string? Author { get; set; }
    public string? Language { get; set; }
}

public sealed class InstanceParams {
    public long InstanceId { get; set; }
}

public sealed class CreateParams {
    public long InstanceId { get; set; }
    public string FactoryId { get; set; } = "";
}

public sealed class CreateResult {
    public bool LegacyMapping { get; set; }
}

public sealed class SingerDescriptor {
    public string Id { get; set; } = "";
    public string Location { get; set; } = "";
    public string BasePath { get; set; } = "";
    public string SingerType { get; set; } = "";
}

public sealed class SetSingerParams {
    public long InstanceId { get; set; }
    public SingerDescriptor? Singer { get; set; }
}

public sealed class TempoDto {
    public int Position { get; set; }
    public double Bpm { get; set; }
}

public sealed class TimeSignatureDto {
    public int BarPosition { get; set; }
    public int BeatPerBar { get; set; }
    public int BeatUnit { get; set; }
}

public sealed class SetTimingParams {
    public long InstanceId { get; set; }
    public List<TempoDto> Tempos { get; set; } = new();
    public List<TimeSignatureDto> TimeSignatures { get; set; } = new();
}

public sealed class ExpressionDescriptorDto {
    public string Name { get; set; } = "";
    public string Abbr { get; set; } = "";
    public string Type { get; set; } = "Numerical";
    public float Min { get; set; }
    public float Max { get; set; }
    public float DefaultValue { get; set; }
    public float? CustomDefaultValue { get; set; }
    public bool IsFlag { get; set; }
    public string? Flag { get; set; }
    public string[]? Options { get; set; }
    public bool SkipOutputIfDefault { get; set; }

    public UExpressionDescriptor ToDescriptor() => new() {
        name = Name,
        abbr = Abbr,
        type = Enum.TryParse<UExpressionType>(Type, out var type) ? type : UExpressionType.Numerical,
        min = Min,
        max = Max,
        defaultValue = DefaultValue,
        _customDefaultValue = CustomDefaultValue,
        isFlag = IsFlag,
        flag = Flag!,
        options = Options!,
        skipOutputIfDefault = SkipOutputIfDefault,
    };
}

public sealed class ExpressionTableDto {
    public List<ExpressionDescriptorDto> Project { get; set; } = new();
    public List<ExpressionDescriptorDto> Track { get; set; } = new();
    public ExpressionDescriptorDto? VoiceColor { get; set; }
    public ExpressionDescriptorDto? VoiceColor2 { get; set; }
}

public sealed class PhonemeAttributesDto {
    public int Index { get; set; }
    public double? ConsonantStretchRatio { get; set; }
    public int? ToneShift { get; set; }
    public int? Alternate { get; set; }
    public string? VoiceColor { get; set; }
}

public sealed class NoteDto {
    public string Lyric { get; set; } = "";
    public string? PhoneticHint { get; set; }
    public int Tone { get; set; }
    public int Position { get; set; }
    public int Duration { get; set; }
    public List<PhonemeAttributesDto>? PhonemeAttributes { get; set; }

    public Phonemizer.Note ToNote() => new() {
        lyric = Lyric,
        phoneticHint = PhoneticHint!,
        tone = Tone,
        position = Position,
        duration = Duration,
        phonemeAttributes = (PhonemeAttributes ?? new()).Select(a => new Phonemizer.PhonemeAttributes {
            index = a.Index,
            consonantStretchRatio = a.ConsonantStretchRatio,
            toneShift = a.ToneShift,
            alternate = a.Alternate,
            voiceColor = a.VoiceColor,
        }).ToArray(),
    };

    public static Phonemizer.Note[] ToNotes(List<NoteDto>? notes) =>
        (notes ?? new()).Select(n => n.ToNote()).ToArray();
}

public sealed class SetUpParams {
    public long InstanceId { get; set; }
    public List<List<NoteDto>> Notes { get; set; } = new();
    public ExpressionTableDto Expressions { get; set; } = new();
}

public sealed class ProcessParams {
    public long InstanceId { get; set; }
    public List<NoteDto> Notes { get; set; } = new();
    public NoteDto? Prev { get; set; }
    public NoteDto? Next { get; set; }
    public NoteDto? PrevNeighbour { get; set; }
    public NoteDto? NextNeighbour { get; set; }
    public List<NoteDto> Prevs { get; set; } = new();
}

public sealed class PhonemeExpressionDto {
    public string Abbr { get; set; } = "";
    public float Value { get; set; }
}

public sealed class PhonemeDto {
    public int? Index { get; set; }
    public string Phoneme { get; set; } = "";
    public int Position { get; set; }
    public string? Error { get; set; }
    public List<PhonemeExpressionDto> Expressions { get; set; } = new();
}

public sealed class ProcessResult {
    public List<PhonemeDto> Phonemes { get; set; } = new();
}

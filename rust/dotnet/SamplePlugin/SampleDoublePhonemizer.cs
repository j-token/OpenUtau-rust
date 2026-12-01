using OpenUtau.Api;
using OpenUtau.Core.Ustx;

namespace OpenUtau.SamplePlugin;

/// <summary>
/// Test phonemizer for the Rust plugin bridge. Emits the lyric twice, at the start and the middle of the notes.
/// A few lyrics report what the phonemizer sees instead, so tests can check the host's state:
/// "singer", "bpm", "clr", "track", "throw" and "crash" (kills the host process).
/// </summary>
[Phonemizer("Sample Double Phonemizer", "TEST DOUBLE", "Bridge Tests", language: "EN")]
public class SampleDoublePhonemizer : Phonemizer {
    USinger? singer;

    public override void SetSinger(USinger singer) => this.singer = singer;

    public override Result Process(Note[] notes, Note? prev, Note? next, Note? prevNeighbour, Note? nextNeighbour, Note[] prevs) {
        var lyric = notes[0].lyric;
        var text = lyric switch {
            "singer" => singer == null ? "no singer" : $"{singer.Id}|{singer.Name}|{singer.SingerType}",
            "bpm" => timeAxis.GetBpmAtTick(notes[0].position).ToString(System.Globalization.CultureInfo.InvariantCulture),
            "clr" => GetParentVoiceColor(),
            "track" => track == null ? "no track" : $"{track.Singer?.Id}|{project?.tracks.Count}",
            "prev" => prev?.lyric ?? "none",
            "throw" => throw new InvalidOperationException("sample failure"),
            "crash" => Crash(),
            _ => lyric,
        };
        int total = notes.Sum(n => n.duration);
        return new Result {
            phonemes = new[] {
                new Phoneme { phoneme = text, position = 0 },
                new Phoneme {
                    phoneme = text,
                    position = total / 2,
                    expressions = new List<PhonemeExpression> { new PhonemeExpression { abbr = "vel", value = 120 } },
                },
            },
        };
    }

    static string Crash() {
        Environment.Exit(3);
        return "";
    }
}

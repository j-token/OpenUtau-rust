using System;
using System.Buffers.Binary;
using System.Globalization;
using System.Text;
using K4os.Hash.xxHash;

namespace Serilog {
    public static class Log {
        public static void Warning(string m) { }
        public static void Warning(Exception e, string m) { }
        public static void Information(string m) { }
        public static void Error(Exception e, string m) { }
    }
}

namespace OpenUtau.Core {
    public class MessageCustomizableException : Exception {
        public MessageCustomizableException(string m, string k, Exception e, bool b) : base(m) { }
    }
    public class YamlSer { public string Serialize(object o) => ""; }
    public static class Yaml { public static YamlSer DefaultSerializer = new YamlSer(); }
}

namespace OpenUtau.Core.Format {
    public static class Ustx { public const string kUstxVersion = "0.10"; }
}

namespace OpenUtau.Core.Ustx {
    public class UProject {
        public string? FilePath;
        public string ustxVersion = "";
        public void BeforeSave() { }
        public void AfterSave() { }
    }
}

namespace OpenUtau.Core.DawIntegration {
    public class DawServerInfo {
        [System.Text.Json.Serialization.JsonPropertyName("port")] public int Port { get; set; }
        [System.Text.Json.Serialization.JsonPropertyName("name")] public string Name { get; set; } = string.Empty;
        [System.Text.Json.Serialization.JsonPropertyName("apiVersion")] public string ApiVersion { get; set; } = string.Empty;
    }

    // Verbatim copy of the non-extraction members of DawAudio.cs.
    public static class DawAudio {
        public const int SampleRate = 44100;
        public const int Channels = 2;
        public const string FramePrefix = "audio ";
        public const int MaxFrameBytes = 1 << 28;

        public static int MsToInterleavedIndex(double ms) {
            if (ms <= 0) {
                return 0;
            }
            return (int)(ms * SampleRate / 1000) * Channels;
        }

        public static byte[] ToPcmBytes(float[] samples) {
            var bytes = new byte[samples.Length * sizeof(float)];
            Buffer.BlockCopy(samples, 0, bytes, 0, bytes.Length);
            return bytes;
        }

        public static ulong Hash(byte[] pcm) => XXH64.DigestOf(pcm);
        public static string FormatHash(ulong hash) => hash.ToString(CultureInfo.InvariantCulture);
        public static bool TryParseHash(string? text, out ulong hash) {
            return ulong.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out hash);
        }
        public static byte[] BuildFrameHeader(string hash, int length) {
            return Encoding.UTF8.GetBytes($"{FramePrefix}{hash} {length.ToString(CultureInfo.InvariantCulture)}\n");
        }
        public static bool IsFrameHeader(string line) => line.StartsWith(FramePrefix, StringComparison.Ordinal);
        public static bool TryParseFrameHeader(string line, out string hash, out int length) {
            hash = string.Empty;
            length = 0;
            if (!IsFrameHeader(line)) {
                return false;
            }
            var parts = line.Substring(FramePrefix.Length).Split(' ');
            if (parts.Length != 2) {
                return false;
            }
            if (!TryParseHash(parts[0], out _)) {
                return false;
            }
            if (!int.TryParse(parts[1], NumberStyles.None, CultureInfo.InvariantCulture, out length)) {
                return false;
            }
            if (length > MaxFrameBytes) {
                return false;
            }
            hash = parts[0];
            return true;
        }
    }
}

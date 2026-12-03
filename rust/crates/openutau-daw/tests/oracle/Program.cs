using System;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using OpenUtau.Core.DawIntegration;

static class Program {
    static void P(string key, string value) => Console.WriteLine($"{key}\t{value}");

    static string Try(Func<string> f) {
        try { return f(); } catch (Exception e) { return "EXC:" + e.GetType().Name; }
    }

    static async Task Main() {
        Console.OutputEncoding = new UTF8Encoding(false);
        string tricky = "name: test\n<&>'+`\"\\/ " + (char)0xE9 + " " + (char)0x3042 + char.ConvertFromUtf32(0x1F600) + (char)0x2028 + (char)1 + (char)0x7F + "\t\r\b\f"; /*<&>'+`\"\\/ é あ😀 \u0001\u007f*/
        P("json.init", DawJson.Serialize<object>(new InitRequest { Ustx = tricky }));
        P("json.initResponse", DawJson.Serialize<object>(new InitResponse()));
        P("json.updateUstx", DawJson.Serialize<object>(new UpdateUstxNotification { Ustx = "a" }));
        P("json.layout", DawJson.Serialize<object>(new UpdatePartLayoutRequest {
            Parts = new List<DawPartLayout> {
                new DawPartLayout { TrackNo = 0, StartMs = 1200.0, EndMs = 8400.0, AudioHash = "13507256038857166760" },
                new DawPartLayout { TrackNo = 1, StartMs = 0.1, EndMs = 1234.5678, AudioHash = "1" },
            }
        }));
        P("json.layoutEmpty", DawJson.Serialize<object>(new UpdatePartLayoutRequest()));
        P("json.layoutResponse", DawJson.Serialize<object>(new UpdatePartLayoutResponse { MissingAudios = new List<string> { "1", "2" } }));
        P("json.getAudio", DawJson.Serialize<object>(new GetAudioRequest { Hash = "42" }));
        P("json.tracksV12", DawJson.Serialize<object>(new UpdateTracksNotification {
            Tracks = new List<DawTrackInfo> {
                new DawTrackInfo { Name = "Lead", Volume = -3, Pan = -20, Muted = false, Singer = "Test Singer", Engine = "DIFFSINGER" },
                new DawTrackInfo { Name = "Harmony", Volume = 0, Pan = 15, Muted = true, Singer = "", Engine = "" },
            }
        }));
        P("json.tracksV11", DawJson.Serialize<object>(new UpdateTracksNotification {
            Tracks = new List<DawTrackInfo> {
                new DawTrackInfo { Name = "Lead", Volume = -3.5, Pan = 0, Muted = true, Singer = null, Engine = null },
            }
        }));
        P("json.projectInfo", DawJson.Serialize<object>(new UpdateProjectInfoNotification { Name = "my song", Saved = true }));
        P("json.playhead", DawJson.Serialize<object>(new PlayheadNotification { PositionMs = 12500.0, Playing = false }));
        P("json.bpm", DawJson.Serialize<object>(new BpmNotification { Bpm = 137.5 }));
        P("json.empty", DawJson.Serialize<object>(new DawEmptyPayload()));
        P("json.ok", DawJson.Serialize(DawResult.Ok()));
        P("json.okData", DawJson.Serialize(DawResult.Ok(new InitResponse { ApiVersion = "1.2" })));
        P("json.fail", DawJson.Serialize(DawResult.Fail("no such hash")));
        P("json.serverInfo", DawJson.Serialize(new DawServerInfo { Port = 52341, Name = "OpenUtau Bridge (Track 1)", ApiVersion = "1.2" }));

        double[] doubles = { 0, -0.0, -3, 15, 0.1, 1e14, 1e15, 1e16, 123456789012345.6, 1e-4, 1e-5, 1e-7, 1.5e-5,
            123456789.123456, 5e-324, double.MaxValue, 100.5, 1.0 / 3, 2.5e20, -1e21, double.NaN,
            double.PositiveInfinity, double.NegativeInfinity, 1e300, 9007199254740993.0, 0.000123, 1e17, 12345678901234567.0, 123456789012345678.0, 1.25e-3, 99999999999999999.0 };
        foreach (var d in doubles) {
            P("double." + d.ToString("R", System.Globalization.CultureInfo.InvariantCulture), DawJson.Serialize(new BpmNotification { Bpm = d }));
        }

        string[] envelopes = {
            "{\"success\":true,\"data\":{\"apiVersion\":\"1.2\"},\"error\":null}",
            "{\"Success\":true}",
            "{\"success\":true,\"data\":null}",
            "{\"success\":false,\"error\":\"boom\",\"extra\":[1,2]}",
            "{}",
            "null",
            "",
            "{\"success\":\"yes\"}",
        };
        foreach (var env in envelopes) {
            P("envelope." + env, Try(() => {
                var r = JsonSerializer.Deserialize<DawResult>(env, DawJson.Options);
                if (r == null) return "NULL";
                return $"success={r.Success} data={(r.Data.HasValue ? r.Data.Value.GetRawText() : "<none>")} error={r.Error ?? "<null>"}";
            }));
        }
        string[] playheads = {
            "{\"positionMs\":\"NaN\",\"playing\":true}",
            "{\"positionMs\":\"Infinity\"}",
            "{\"positionMs\":\"-Infinity\"}",
            "{\"positionMs\":\"12\"}",
            "{\"positionMs\":12,\"playing\":1}",
            "{\"positionMs\":1e3}",
        };
        foreach (var ph in playheads) {
            P("playhead." + ph, Try(() => {
                var r = JsonSerializer.Deserialize<PlayheadNotification>(ph, DawJson.Options)!;
                return $"{r.PositionMs.ToString("R", System.Globalization.CultureInfo.InvariantCulture)} {r.Playing}";
            }));
        }
        string[] infos = {
            "{\"port\":52341,\"name\":\"x\",\"apiVersion\":\"1.2\"}",
            "{\"port\":\"52341\"}",
            "{\"port\":1.5}",
            "{\"port\":70000,\"name\":null}",
            "{\"port\": ",
        };
        foreach (var info in infos) {
            P("serverInfo." + info, Try(() => {
                var r = JsonSerializer.Deserialize<DawServerInfo>(info, DawJson.Options)!;
                return $"{r.Port} {r.Name ?? "<null>"} {r.ApiVersion ?? "<null>"}";
            }));
        }
        string[] versions = { "1.2", " 1.2", "1.2 ", "+1.2", "01.02", "1.-2", "1.2.3", "１.２", "", "99999999999.1", "1.", ".1" };
        foreach (var v in versions) {
            P("version." + v, DawApiVersion.TryParse(v, out var parsed) ? parsed.ToString() : "false");
        }
        string[] hashes = { "0", "18446744073709551615", "18446744073709551616", "+1", " 1", "1 ", "00012", "", "١٢" };
        foreach (var h in hashes) {
            P("hash." + h, DawAudio.TryParseHash(h, out var parsed) ? parsed.ToString() : "false");
        }
        string[] headers = { "audio 1 2", "audio  1 2", "audio 1 2 ", "audio 1 +2", "audio 1 02", "audio 1 2147483648",
            "audio 18446744073709551616 2", "audio 007 2", "audio 1 268435456" };
        foreach (var h in headers) {
            P("header." + h, DawAudio.TryParseFrameHeader(h, out var hh, out var len) ? $"{hh} {len}" : "false");
        }
        double[] msValues = { 0, -25, 1000, 500, 0.017, 22.6757, 1234.5678, 0.0113 };
        foreach (var ms in msValues) {
            P("ms." + ms.ToString("R", System.Globalization.CultureInfo.InvariantCulture), DawAudio.MsToInterleavedIndex(ms).ToString());
        }
        var pcm = DawAudio.ToPcmBytes(new[] { 1f, -1f, 0.5f });
        P("hash.pcm", DawAudio.FormatHash(DawAudio.Hash(pcm)));
        P("hash.empty", DawAudio.FormatHash(DawAudio.Hash(Array.Empty<byte>())));
        var ramp = new byte[4096];
        for (int i = 0; i < ramp.Length; i++) ramp[i] = (byte)(i % 256);
        P("hash.ramp4096", DawAudio.FormatHash(DawAudio.Hash(ramp)));
        P("frameHeader", Convert.ToBase64String(DawAudio.BuildFrameHeader("13507256038857166760", 3528000)));

        await CaptureClientAsync();
        await CapturePluginAsync(ramp);
    }

    /// The C# transport dialling a raw recorder: what OpenUtau writes on the wire.
    static async Task CaptureClientAsync() {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int port = ((IPEndPoint)listener.LocalEndpoint).Port;
        var accepting = listener.AcceptTcpClientAsync();
        var transport = await DawTransport.ConnectAsync(port);
        using var raw = await accepting;
        listener.Stop();
        await transport.SendNotificationAsync(DawMessageKind.UpdateUstx, new UpdateUstxNotification { Ustx = "name: a\nあ" });
        await transport.SendNotificationAsync(DawMessageKind.UpdateTracks, new UpdateTracksNotification {
            Tracks = new List<DawTrackInfo> { new DawTrackInfo { Name = "T", Volume = -3, Pan = 10, Singer = "S", Engine = "CLASSIC" } },
        });
        var request = transport.SendRequestAsync(DawMessageKind.UpdatePartLayout, new UpdatePartLayoutRequest {
            Parts = new List<DawPartLayout> { new DawPartLayout { TrackNo = 0, StartMs = 0, EndMs = 500, AudioHash = "5" } },
        }, TimeSpan.FromSeconds(5));
        var stream = raw.GetStream();
        var received = new MemoryStream();
        var buffer = new byte[65536];
        string text = "";
        while (!text.Contains("updatePartLayout")) {
            int n = await stream.ReadAsync(buffer);
            received.Write(buffer, 0, n);
            text = Encoding.UTF8.GetString(received.ToArray());
        }
        int start = text.IndexOf("request:") + "request:".Length;
        string uuid = text.Substring(start, 36);
        var reply = Encoding.UTF8.GetBytes($"response:{uuid} {{\"success\":true,\"data\":{{\"missingAudios\":[\"5\"]}},\"error\":null}}\n");
        await stream.WriteAsync(reply);
        var answer = await request;
        P("client.answer", $"{answer.Success} {answer.Data!.Value.GetRawText()}");
        await transport.CloseAsync();
        while (true) {
            int n = await stream.ReadAsync(buffer);
            if (n <= 0) break;
            received.Write(buffer, 0, n);
        }
        var bytes = Encoding.UTF8.GetBytes(Encoding.UTF8.GetString(received.ToArray()).Replace(uuid, "00000000-0000-0000-0000-000000000000"));
        P("client.transcript", Convert.ToBase64String(bytes));
        transport.Dispose();
    }

    /// The C# transport playing the plugin, answered by a raw client: what a peer's replies look like.
    static async Task CapturePluginAsync(byte[] ramp) {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int port = ((IPEndPoint)listener.LocalEndpoint).Port;
        using var raw = new TcpClient();
        await raw.ConnectAsync(IPAddress.Loopback, port);
        var plugin = DawTransport.Adopt(await listener.AcceptTcpClientAsync());
        listener.Stop();
        string rampHash = DawAudio.FormatHash(DawAudio.Hash(ramp));
        plugin.RequestHandler = async request => {
            switch (request.Kind) {
                case DawMessageKind.GetAudio:
                    await request.RespondWithAudioAsync(request.ReadPayload<GetAudioRequest>().Hash, ramp);
                    break;
                case DawMessageKind.Init:
                    await request.RespondAsync(DawResult.Ok(new InitResponse { ApiVersion = "1.2" }));
                    break;
                case DawMessageKind.UpdatePartLayout:
                    await request.RespondAsync(DawResult.Ok(new UpdatePartLayoutResponse { MissingAudios = new List<string> { rampHash } }));
                    break;
            }
        };
        var stream = raw.GetStream();
        async Task Send(string line) {
            await stream.WriteAsync(Encoding.UTF8.GetBytes(line + "\n"));
            await Task.Delay(150);
        }
        await Send("request:11111111-1111-1111-1111-111111111111:init {\"ustx\":\"x\"}");
        await Send("request:22222222-2222-2222-2222-222222222222:updatePartLayout {\"parts\":[]}");
        await Send($"request:33333333-3333-3333-3333-333333333333:getAudio {{\"hash\":\"{rampHash}\"}}");
        await Send("request:44444444-4444-4444-4444-444444444444:mystery {}");
        await plugin.SendNotificationAsync(DawMessageKind.Ping, new DawEmptyPayload());
        await plugin.SendNotificationAsync(DawMessageKind.Playhead, new PlayheadNotification { PositionMs = 12500, Playing = true });
        await plugin.SendNotificationAsync(DawMessageKind.Bpm, new BpmNotification { Bpm = 137.5 });
        await plugin.SendNotificationAsync(DawMessageKind.PlaybackStarted, new DawEmptyPayload());
        await Task.Delay(150);
        await plugin.CloseAsync();
        var received = new MemoryStream();
        var buffer = new byte[65536];
        while (true) {
            int n = await stream.ReadAsync(buffer);
            if (n <= 0) break;
            received.Write(buffer, 0, n);
        }
        P("plugin.transcript", Convert.ToBase64String(received.ToArray()));
        plugin.Dispose();
    }
}

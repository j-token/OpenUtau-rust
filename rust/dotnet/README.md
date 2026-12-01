# .NET plugin host

Rust cannot load .NET assemblies, so community phonemizer DLLs from the OpenUtau `Plugins` folder run in
`OpenUtau.PluginHost`, a small .NET 10 console app that references the real `OpenUtau.Core` and
`OpenUtau.Plugin.Builtin` (plugins inherit from their classes). The `openutau-plugin-bridge` crate starts it
and registers one proxy phonemizer factory per plugin.

## Build

```
dotnet build rust/dotnet/OpenUtau.PluginHost -c Release
```

Needs the .NET 10 SDK. The dev build output (`OpenUtau.PluginHost/bin/{Release,Debug}/net10.0`) is found
automatically when running from the repository.

## Ship

```
dotnet publish rust/dotnet/OpenUtau.PluginHost -c Release -o <app dir>/PluginHost
```

Framework-dependent: users need a .NET 10 (or later) runtime. The bridge looks for
`OpenUtau.PluginHost.dll` in `<app dir>/PluginHost/`, then next to the app executable, and for `dotnet` on
`PATH`, `DOTNET_ROOT`, and the default install folders, picking one that has a 10+ runtime. Without either,
the app logs it and keeps only its built-in phonemizers.

## Protocol

One JSON object per line on stdin/stdout; the host logs to stderr. Request `{"id", "method", "params"}`,
response `{"id", "ok": true, "result"}` or `{"id", "ok": false, "error"}`. Methods: `list`, `create`,
`dispose`, `setSinger`, `setTiming`, `setUp`, `process`, `cleanUp`. See `Protocol.cs` for the shapes.
Closing stdin stops the host.

## SamplePlugin

A phonemizer that emits the lyric twice, used by `crates/openutau-plugin-bridge/tests/sample_plugin.rs`.

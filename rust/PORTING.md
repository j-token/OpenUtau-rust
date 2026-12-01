# OpenUtau Rust port

Goal: a complete Rust + GPUI port of OpenUtau with the same UI and UX, lower memory use and better performance.
The C# sources in the repository root are the specification. When in doubt, match the C# behaviour exactly.

## Crates (`rust/crates/`)

| crate | ports | depends on |
|---|---|---|
| `openutau-core` | `OpenUtau.Core/Ustx`, `Util` (TimeAxis, MusicMath, NotePresets, Preferences, PathManager), `Format/USTx.cs`, `Api/Phonemizer*.cs` | – |
| `openutau-classic` | `OpenUtau.Core/Classic` (voicebanks, oto, prefix map, presamp, frq, ClassicSinger, installers) | core |
| `openutau-phonemizers` | `OpenUtau.Core/G2p`, `Api/G2p*`, `BaseChinesePhonemizer`, `KoreanPhonemizerUtil`, `OpenUtau.Plugin.Builtin` | core |
| `openutau-audio` | `Format/Wave.cs` and readers, `Audio/`, `SignalChain/` | core |
| `openutau-formats` | `Classic/Ust*.cs`, `Format/` (VSQx, MIDI, MusicXML, SVP, ufdata) | core, classic |
| `openutau-doc` | `Commands/`, `DocManager.cs`, `Editing/`, `Api/PhonemizerRunner.cs` | core |
| `openutau-render` | `Render/`, `Pipeline/`, `Classic` renderers/resamplers/wavtools, worldline | core, classic, audio |
| `openutau-ml` | `DiffSinger/`, `Vogen/`, `Enunu/`, `Voicevox/`, `Analysis/` | core, render |
| `openutau-plugin-bridge` | external .NET phonemizer DLLs via a .NET host process (`dotnet/OpenUtau.PluginHost`) | core |
| `openutau` | `OpenUtau/` (GPUI app, binary `OpenUtau`) | all |

## Model conventions (already in `openutau-core`)

- Object graph references become indexes or ids. `UNote.prev/next/extends` and `UPhoneme.parent/prev/next`
  are indexes into the owning part's `notes` / `phonemes`, rebuilt by `validate`. Notes have a session id
  (`NoteId`) and parts a `PartId`; commands and selection refer to those, not to indexes.
- `UVoicePart.notes` is a `Vec` kept sorted by `(position, id)` (the C# `SortedSet`). Use `insert_note`.
- `UExpression` stores only `abbr`; descriptors are looked up through `UTrack::exp_table`
  (`ExpressionTable`: project descriptors overridden by track ones and voice color options).
- Singers implement `ustx::Singer` (`Arc<dyn Singer>`, interior mutability for lazy loading). Otos are `Arc<UOto>`.
- Phonemizers implement `api::Phonemizer`; register with `api::register_factories`. The factory `id` must be
  the C# full type name (e.g. `OpenUtau.Plugin.Builtin.JapaneseVCVPhonemizer`) so existing projects load.
  Project/track access in phonemizers goes through `PhonemizerContext`.
- `.ustx` is read with serde_yaml and written with `format::yaml_writer` (YamlDotNet-compatible output).
- C# `Math.Round` is banker's rounding: use `f64::round_ties_even`. C# integer division truncates like Rust.
- C# `float` math must stay `f32` where results are user-visible or saved, so values match.

## Rules for porting

- Port behaviour faithfully, including edge cases and numeric details. Do not "improve" algorithms.
- Prefer zero-copy and compact representations (memory is a goal), but never at the cost of behaviour.
- Port the C# unit tests of your area (`OpenUtau.Test`) to Rust tests where they apply.
- Follow `~/.claude/rules/readable-code.md`: no narrating comments; comments only for reasons and constraints.
- Use your own build directory to avoid lock contention: `CARGO_TARGET_DIR=rust/target-<crate>`.
  The GPUI app crate uses the shared `rust/target`.
- Only edit files inside your crate, unless your task says otherwise. If you need a change in `openutau-core`,
  make it additive (new items), never change existing signatures without saying so in your report.
- Do not commit.

## UI parity (the `openutau` crate)

- The Avalonia XAML (`OpenUtau/Views`, `OpenUtau/Controls`, `OpenUtau/Styles`) is the reference for layout,
  sizes, margins, colors, fonts, icons and texts. Reproduce them exactly; check every dimension in the XAML.
- Colors and themes: `OpenUtau/Colors`, `OpenUtau/Styles`. Strings: `OpenUtau/Strings/*.axaml` (all languages).
- A reference build of the original app is at `C:\Users\WinUser\ou-ref\OpenUtau.exe` for side-by-side comparison.

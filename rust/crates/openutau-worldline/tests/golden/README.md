# Golden data

Outputs of the original C++ worldline for `tests/golden.rs`. Raw little-endian arrays: `*.f32`
are inputs, `*.f64` outputs.

Built from OpenUtau's `cpp/worldline` and its pinned dependencies with their patches from
`cpp/third_party`: WORLD f8dd5fb2 (`world.patch`), ttk592/spline 5894beaf (`spline.patch`),
libpyin b3813539 (`libpyin.patch`) and libgvps 2f1b4106, `FP_TYPE=double`. Compiled with MinGW-w64
g++ 16.1 `-O2 -ffp-contract=off`, `vec_utils.cpp` without its npy functions. Two harness-only
adjustments: libpyin needs the `min` macro MSVC's `stdlib.h` provides, and array `new`/`delete`
go through `malloc`/`free`, because `PyinEstimator` frees `pyin_analyze`'s `calloc` buffer with
`delete[]`, which works with MSVC and corrupts MinGW's heap.

The generator makes a deterministic test signal (noise, then a vowel with a gliding vibrato f0
and formant-like harmonics, then noise), stores it as f32 and runs on it:

| file | call |
|---|---|
| `f0_input.f32` | 0.5 s at 44100 Hz |
| `f0_method{0,1,2}.f64` | `F0(..., 44100, 5, method)`: dio, harvest, pyin |
| `f0_dio_ss.f64` | `DioSsEstimator::Estimate(..., 44100, 5)` |
| `ana_input.f32`, `ana_harmonic.f32` | 0.25 s at 22050 Hz, and its noiseless part |
| `ana_f0.f64` | `F0` dio at `InitAnalysisConfig(22050, 220, 1024)`'s `frame_ms` |
| `ana_sp.f64`, `ana_ap.f64` | `WorldAnalysisF0In` |
| `hn_*.f64` | `HnAnalysisF0In` |
| `mgc.f64`, `bap.f64` | WORLD's `CodeSpectralEnvelope` (60 dims) and `CodeAperiodicity` of `ana_*` |
| `decoded_*.f64` | `DecodeMgc`, `DecodeBap` |
| `synth_plain.f64` | `WorldSynthesis` of `ana_sp`/`ana_ap`, no controls |
| `synth_controls.f64` | the same with ramps: gender 0.3→0.7, tension 0→1, breathiness 0.2→0.9, voicing 1→0.6 |
| `synth_mgc.f64` | `WorldSynthesis` of `mgc`/`bap` |
| `synth_continuous_noise.f64` | `WorldSynthesisContinuousNoise` of `hn_*`, the ramps, stretch 0.8→2.5, seed 7 |

Ramps are `from + (to - from) * i / (frames - 1)`.

## C# references (`cs_*.f32`, for `tests/synth.rs`)

Outputs of the C# `Worldline.cs` from the reference build's `OpenUtau.Core.dll` (net10.0) with the
repository's `runtimes/win-x64/native/worldline.dll`, called from a console harness that builds
`ResamplerItem`s field by field. All are raw little-endian `float`.

| file | call |
|---|---|
| `cs_resample_input.f32` | 0.5 s of `sum(k = 1..10) 0.25 sin(k phase) / k` at 220 Hz, written with `Wave.WriteMono16Wav` and read back as the renderers read sources (no .frq file, so pyin) |
| `cs_resample_output.f32` | `Worldline.Resample`: offset 100, consonant 50, cutoff 0, velocity 100, durRequired 300, volume 100, tone 64, tempo 120, pitches `(i * 7) % 61 - 30` (100), flags g-20 Mt30 P70, tension `i % 40 - 20` and breathiness 30 (100 each) |
| `cs_phrase_output.f32` | `PhraseSynthV2(44100, 441, 2048).Synth()` of two requests on that source, each with tone 64, tempo 120 and those pitches: (offset 100, consonant 50, cutoff 0, velocity 100, durRequired 300, volume 100) at pos 0, skip 0, length 250, fades 30/30, and (offset 150, consonant 60, cutoff -300, velocity 80, durRequired 250, volume 80) at pos 220, skip 10, length 230, fades 30/40; curves over 48 frames: f0 `261.5 + i`, gender `0.5 + 0.002 (i % 10)`, tension 0.6, breathiness 0.4, voicing `1 - 0.005 i` |

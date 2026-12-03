//! Ports of `OpenUtau.Test/Plugins/JsPhonemizerTest.cs` and `JaVcvJsTest.cs`. Expected values not in those
//! tests come from running the C# JsPhonemizer with Jint.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use openutau_classic::{voicebank_loader, ClassicSinger, Voicebank};
use openutau_core::api::{Note, PhonemeAttributes, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{abbr, ExpressionTable, Singer, SingerRef, UExpressionDescriptor};
use openutau_core::util::music_math;

use crate::factory::{create_package_in, load_package, JsPhonemizerFactory};
use crate::sandbox::{JsSandboxError, JsSandboxErrorKind, MAX_READ_SIZE};
use crate::JsPhonemizer;

const INFO: &str = "export const info = { name: 'Test', tag: 'TEST' };\n";

fn test_files_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../OpenUtau.Test/Files")
}

/// A fresh folder per test, like the C# test's `dir`.
fn test_dir() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("openutau-js-tests").join(format!("{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_package(dir: &Path, script: &str) -> PathBuf {
    let package_dir = dir.join("pkg");
    std::fs::create_dir_all(&package_dir).unwrap();
    std::fs::write(
        package_dir.join("oudep.yaml"),
        "id: test_pkg\nversion: '1.0'\nentrypoints:\n  - loader: JsPhonemizer\n    path: main.js\n",
    )
    .unwrap();
    std::fs::write(package_dir.join("main.js"), script).unwrap();
    package_dir
}

fn load_in(dir: &Path, script: &str) -> anyhow::Result<JsPhonemizerFactory> {
    load_package(&write_package(dir, script))
}

fn load(script: &str) -> JsPhonemizerFactory {
    load_in(&test_dir(), script).unwrap()
}

fn sandbox_error(result: anyhow::Result<impl std::fmt::Debug>) -> JsSandboxError {
    result.unwrap_err().downcast::<JsSandboxError>().expect("a JsSandboxError")
}

fn note(lyric: &str) -> Note {
    Note { lyric: lyric.into(), tone: 60, position: 0, duration: 480, ..Default::default() }
}

fn process(phonemizer: &mut JsPhonemizer, lyric: &str) -> anyhow::Result<PhonemizerResult> {
    phonemizer.process(&[note(lyric)], None, None, None, None, &[], &PhonemizerContext::default())
}

fn phoneme(phonemizer: &mut JsPhonemizer, lyric: &str) -> String {
    let result = process(phonemizer, lyric).unwrap();
    assert_eq!(result.phonemes.len(), 1);
    result.phonemes[0].phoneme.clone()
}

/// Runs `body` as the body of `process` and returns `String(...)` of what it returns.
fn eval(body: &str) -> String {
    let script = format!(
        "{INFO}import {{ readText, toUnicodeElements, tickToMs, msToTick, getParentConsonantStretchRatio, \
         getParentToneShift, getParentAlternate, getParentVoiceColor }} from 'openutau';\n\
         export function process(notes, prev, next, prevNeighbour, nextNeighbour, prevNeighbours) {{\n\
         return {{ phonemes: [{{ phoneme: String((() => {{ {body} }})()) }}] }};\n}}"
    );
    phoneme(&mut load(&script).create(), "a")
}

fn load_singer(name: &str) -> SingerRef {
    voicebank_loader::set_is_test(true);
    let base_path = test_files_dir();
    let singer = ClassicSinger::new(Voicebank::new(base_path.join(name).join("character.txt"), base_path));
    singer.ensure_loaded();
    singer
}

#[test]
fn reads_info() {
    let factory = load(
        "export const info = { name: 'Test Phonemizer', tag: 'XX TEST', author: 'me', language: 'XX' };\n\
         export function process(notes) { return { phonemes: [] }; }",
    );

    assert_eq!(factory.name, "Test Phonemizer");
    assert_eq!(factory.tag, "XX TEST");
    assert_eq!(factory.author.as_deref(), Some("me"));
    assert_eq!(factory.language.as_deref(), Some("XX"));
    assert_eq!(factory.id(), "js:test_pkg/main.js");
    assert_eq!(factory.create().id(), factory.id());
    assert_eq!(factory.to_phonemizer_factory().to_string(), "[XX TEST] Test Phonemizer (Contributed by me)");
}

#[test]
fn requires_info_and_process() {
    let cases = [
        ("export function process(notes) { return { phonemes: [] }; }", "js:test_pkg/main.js: does not export info."),
        (
            "export const info = { name: 'Test' };\nexport function process() {}",
            "js:test_pkg/main.js: info.tag must be a non-empty string.",
        ),
        (INFO, "js:test_pkg/main.js: does not export a process function."),
        (
            "export const info = { name: 'Test', tag: 'T', author: null };\nexport function process() {}",
            "js:test_pkg/main.js: info.author must be a string.",
        ),
    ];
    for (script, message) in cases {
        assert_eq!(sandbox_error(load_in(&test_dir(), script)).message, message);
    }
}

#[test]
fn converts_notes_and_result() {
    let mut phonemizer = load(&format!(
        "{INFO}export function process(notes, prev, next, prevNeighbour, nextNeighbour, prevNeighbours) {{
    const n = notes[0];
    return {{ phonemes: [
        {{ phoneme: `${{n.lyric}}|${{n.phoneticHint}}|${{n.tone}}|${{n.duration}}|${{prev}}|${{prevNeighbours.length}}` }},
        {{ phoneme: 'b', position: 120, expressions: [{{ abbr: 'vel', value: 50 }}] }},
    ] }};
}}"
    ))
    .create();

    let result = process(&mut phonemizer, "x").unwrap();

    assert_eq!(result.phonemes[0].phoneme, "x|null|60|480|null|0");
    assert_eq!(result.phonemes[0].position, 0);
    assert_eq!(result.phonemes[1].position, 120);
    assert_eq!(result.phonemes[1].expressions.len(), 1);
    assert_eq!(result.phonemes[1].expressions[0].abbr, "vel");
    assert_eq!(result.phonemes[1].expressions[0].value, 50.0);
}

#[test]
fn rounds_positions_and_indexes_to_even() {
    let mut phonemizer = load(&format!(
        "{INFO}export function process() {{ return {{ phonemes: [{{ phoneme: 'a', position: 120.5, index: 1.5 }}, \
         {{ phoneme: 'b', position: 121.5, index: 2.5 }}] }}; }}"
    ))
    .create();

    let result = process(&mut phonemizer, "a").unwrap();

    let positions: Vec<(i32, Option<i32>)> = result.phonemes.iter().map(|p| (p.position, p.index)).collect();
    assert_eq!(positions, [(120, Some(2)), (122, Some(2))]);
}

#[test]
fn creates_package_from_template() {
    let dependency_dir = test_dir();
    let id = "test_template_pkg";

    let package_dir = create_package_in(&dependency_dir, id).unwrap();

    assert!(create_package_in(&dependency_dir, id).is_err());
    assert!(create_package_in(&dependency_dir, "../bad").is_err());
    let factory = load_package(&package_dir).unwrap();
    assert_eq!(factory.id(), format!("js:{id}/main.js"));
    assert_eq!(factory.name, id);
    assert_eq!(factory.tag, "TEST TEMPLATE PKG");
    assert_eq!(factory.author, None);
    assert_eq!(factory.language.as_deref(), Some(""));
    assert_eq!(phoneme(&mut factory.create(), "a"), "a");
    assert!(package_dir.join("openutau.d.ts").is_file());
    assert!(package_dir.join("jsconfig.json").is_file());
}

#[test]
fn template_sings_each_lyric_as_its_mapped_oto() {
    let package_dir = create_package_in(&test_dir(), "my_pkg").unwrap();
    let factory = load_package(&package_dir).unwrap();
    let notes = [("あ", 60, None), ("い", 57, None), ("x", 62, Some("- う")), ("zz", 64, None), ("か", 74, None)];
    let run = |singer: Option<SingerRef>| -> Vec<String> {
        let mut phonemizer = factory.create();
        let ctx = PhonemizerContext::default();
        phonemizer.set_singer(singer).unwrap();
        phonemizer.set_up(&[], &ctx).unwrap();
        notes
            .iter()
            .map(|&(lyric, tone, hint)| {
                let note = Note { tone, phonetic_hint: hint.map(String::from), ..note(lyric) };
                let result = phonemizer.process(&[note], None, None, None, None, &[], &ctx).unwrap();
                result.phonemes[0].phoneme.clone()
            })
            .collect()
    };

    assert_eq!(run(None), ["あ", "い", "- う", "zz", "か"]);
    assert_eq!(run(Some(load_singer("ja_vcv"))), ["あ", "い", "- うD4", "zz", "か"]);
}

#[test]
fn rejects_invalid_result() {
    let cases = [
        ("export function process() { return [{ phoneme: 'a' }]; }", "process must return { phonemes: [...] }."),
        ("export function process() { return (async () => ({ phonemes: [] }))(); }", "process must return { phonemes: [...] }."),
        ("export function process() { return { phonemes: [{ phoneme: 1 }] }; }", "phonemes[0].phoneme is not a string."),
        ("export function process() { return { phonemes: [1] }; }", "phonemes[0] is not an object."),
        (
            "export function process() { return { phonemes: [{ phoneme: 'a', position: 'x' }] }; }",
            "phonemes[0].position is not a number.",
        ),
        (
            "export function process() { return { phonemes: [{ phoneme: 'a', index: Infinity }] }; }",
            "phonemes[0].index is not a number.",
        ),
        (
            "export function process() { return { phonemes: [{ phoneme: 'a', expressions: {} }] }; }",
            "phonemes[0].expressions is not an array.",
        ),
        (
            "export function process() { return { phonemes: [{ phoneme: 'a', expressions: [{ abbr: 'vel' }] }] }; }",
            "phonemes[0].expressions must be [{ abbr: string, value: number }].",
        ),
    ];
    for (script, message) in cases {
        let mut phonemizer = load(&format!("{INFO}{script}")).create();

        let error = sandbox_error(process(&mut phonemizer, "a"));

        assert_eq!(error.message, format!("js:test_pkg/main.js: {message}"));
    }
}

#[test]
fn each_phonemizer_has_its_own_vm() {
    let factory = load(&format!(
        "{INFO}
globalThis.loads = (globalThis.loads ?? 0) + 1;
let calls = 0;
export function process() {{
    calls++;
    return {{ phonemes: [{{ phoneme: `${{globalThis.loads}}/${{calls}}` }}] }};
}}"
    ));
    let mut a = factory.create();
    let mut b = factory.create();

    assert_eq!(phoneme(&mut a, "a"), "1/1");
    assert_eq!(phoneme(&mut a, "a"), "1/2");
    assert_eq!(phoneme(&mut b, "a"), "1/1");
}

#[test]
fn has_no_host_access() {
    let names = "['System', 'importNamespace', 'require', 'fetch', 'XMLHttpRequest', 'process', 'host', 'clr']";

    let types = eval(&format!("return {names}.map(n => typeof globalThis[n]).join(',');"));

    assert_eq!(types, ["undefined"; 8].join(","));
}

#[test]
fn exposes_no_global_that_jint_does_not() {
    const JINT_GLOBALS: &[&str] = &[
        "AggregateError", "Array", "ArrayBuffer", "AsyncDisposableStack", "AsyncIterator", "Atomics", "BigInt",
        "BigInt64Array", "BigUint64Array", "Boolean", "DataView", "Date", "DisposableStack", "Error", "EvalError",
        "FinalizationRegistry", "Float16Array", "Float32Array", "Float64Array", "Function", "Generator", "Infinity",
        "Int16Array", "Int32Array", "Int8Array", "Intl", "Iterator", "JSON", "Map", "Math", "NaN", "Number", "Object",
        "Promise", "Proxy", "RangeError", "ReferenceError", "Reflect", "RegExp", "Set", "ShadowRealm",
        "SharedArrayBuffer", "String", "SuppressedError", "Symbol", "SyntaxError", "Temporal", "TypeError",
        "TypedArray", "URIError", "Uint16Array", "Uint32Array", "Uint8Array", "Uint8ClampedArray", "WeakMap",
        "WeakRef", "WeakSet", "console", "decodeURI", "decodeURIComponent", "encodeURI", "encodeURIComponent",
        "escape", "eval", "globalThis", "isFinite", "isNaN", "parseFloat", "parseInt", "toString", "undefined",
        "unescape",
    ];

    let globals = eval("return Object.getOwnPropertyNames(globalThis).sort().join(',');");

    let extra: Vec<&str> = globals.split(',').filter(|g| !JINT_GLOBALS.contains(g)).collect();
    assert_eq!(extra, Vec::<&str>::new());
}

#[test]
fn disallows_string_compilation() {
    let result = eval(
        "try { eval('1'); return 'eval'; } catch (e) { }
         try { new Function('return 1')(); return 'Function'; } catch (e) { }
         try { (function(){}).constructor('return 1')(); return 'constructor'; } catch (e) { }
         try { Object.getPrototypeOf(function*(){}).constructor('')(); return 'GeneratorFunction'; } catch (e) { }
         try { Object.getPrototypeOf(async function(){}).constructor('')(); return 'AsyncFunction'; } catch (e) { }
         try { (0, eval)('1'); return 'indirect eval'; } catch (e) { return e.name; }",
    );

    assert_eq!(result, "TypeError");
}

#[test]
fn imports_only_from_package() {
    let dir = test_dir();
    std::fs::create_dir_all(dir.join("pkg").join("lib")).unwrap();
    std::fs::write(dir.join("pkg").join("lib").join("util.js"), "export const value = 'util';").unwrap();
    std::fs::write(dir.join("outside.js"), "export const value = 'outside';").unwrap();
    let import = |specifier: &str| {
        let script = format!(
            "{INFO}import {{ value }} from '{specifier}';\nexport function process() {{ return {{ phonemes: [{{ phoneme: value }}] }}; }}"
        );
        load_in(&dir, &script)
    };

    assert_eq!(phoneme(&mut import("./lib/util.js").unwrap().create(), "a"), "util");
    assert_eq!(phoneme(&mut import("./lib/../lib/util.js").unwrap().create(), "a"), "util");
    let errors = [
        ("../outside.js", "Unauthorized Module Path in module 'main.js': '../outside.js'"),
        ("/abs.js", "Unauthorized Module Path in module 'main.js': '/abs.js'"),
        ("./lib/util", "Could not load module ./lib/util"),
        ("./lib", "Unsupported Directory Import in module 'main.js': './lib'"),
        ("./missing.js", "Could not load module ./missing.js"),
        ("lib/util.js", "Attempted to resolve: 'lib/util.js'."),
    ];
    for (specifier, message) in errors {
        let error = sandbox_error(import(specifier));
        assert!(error.message.contains(message), "{specifier}: {}", error.message);
    }
}

#[test]
fn reads_package_text() {
    let dir = test_dir();
    std::fs::create_dir_all(dir.join("pkg").join("data")).unwrap();
    std::fs::write(dir.join("pkg").join("data").join("dict.txt"), "あ=a\n").unwrap();
    std::fs::write(dir.join("pkg").join("data").join("utf16.txt"), [0xFF, 0xFE, 0x42, 0x30]).unwrap();
    let factory = load_in(
        &dir,
        &format!(
            "{INFO}
import {{ readText }} from 'openutau';
const atLoad = readText('data/dict.txt').trim();
export function process() {{
    return {{ phonemes: [{{ phoneme: atLoad }}, {{ phoneme: readText('./data/../data/dict.txt').trim() }}, {{ phoneme: readText('data/utf16.txt') }}] }};
}}"
        ),
    )
    .unwrap();

    let result = process(&mut factory.create(), "a").unwrap();

    let phonemes: Vec<&str> = result.phonemes.iter().map(|p| p.phoneme.as_str()).collect();
    assert_eq!(phonemes, ["あ=a", "あ=a", "あ"]);
}

const READ_TEXT_ERRORS: &str = "
import { readText } from 'openutau';
export function process(notes) {
    try {
        readText(notes[0].lyric);
        return { phonemes: [{ phoneme: 'read' }] };
    } catch (e) {
        return { phonemes: [{ phoneme: `${e.name}: ${e.message}` }] };
    }
}";

#[test]
fn read_text_errors_are_catchable() {
    let dir = test_dir();
    std::fs::create_dir_all(dir.join("pkg").join("data")).unwrap();
    std::fs::write(dir.join("outside.txt"), "outside").unwrap();
    let mut phonemizer = load_in(&dir, &format!("{INFO}{READ_TEXT_ERRORS}")).unwrap().create();
    let cases = [
        ("../outside.txt", "Error: Path is outside of the package"),
        ("data/../../outside.txt", "Error: Path is outside of the package"),
        ("/outside.txt", "TypeError: Path must be relative to the package"),
        ("", "TypeError: Path must be relative to the package"),
        ("missing.txt", "Error: File not found"),
        ("data", "Error: File not found"),
    ];
    for (path, error) in cases {
        let result = phoneme(&mut phonemizer, path);
        assert!(result.starts_with(error), "{path}: {result}");
    }
}

#[test]
fn read_text_refuses_links() {
    let dir = test_dir();
    std::fs::create_dir_all(dir.join("pkg")).unwrap();
    std::fs::write(dir.join("outside.txt"), "outside").unwrap();
    #[cfg(windows)]
    let links = std::os::windows::fs::symlink_file(dir.join("outside.txt"), dir.join("pkg").join("link.txt"))
        .and_then(|_| std::os::windows::fs::symlink_dir(&dir, dir.join("pkg").join("linkdir")));
    #[cfg(not(windows))]
    let links = std::os::unix::fs::symlink(dir.join("outside.txt"), dir.join("pkg").join("link.txt"))
        .and_then(|_| std::os::unix::fs::symlink(&dir, dir.join("pkg").join("linkdir")));
    if let Err(e) = links {
        eprintln!("Cannot create symbolic links: {e}");
        return;
    }
    let mut phonemizer = load_in(&dir, &format!("{INFO}{READ_TEXT_ERRORS}")).unwrap().create();

    assert!(phoneme(&mut phonemizer, "link.txt").starts_with("Error: Path is a link"));
    assert!(phoneme(&mut phonemizer, "linkdir/outside.txt").starts_with("Error: Path is a link"));
}

#[test]
fn read_text_limits_size() {
    let dir = test_dir();
    std::fs::create_dir_all(dir.join("pkg")).unwrap();
    std::fs::File::create(dir.join("pkg").join("big.txt")).unwrap().set_len(MAX_READ_SIZE + 1).unwrap();
    let mut phonemizer = load_in(&dir, &format!("{INFO}{READ_TEXT_ERRORS}")).unwrap().create();

    assert!(phoneme(&mut phonemizer, "big.txt").starts_with("Error: File is larger than 64 MB"));
}

#[test]
fn reports_script_errors() {
    let mut phonemizer =
        load(&format!("{INFO}function inner() {{\n    throw new Error('boom');\n}}\nexport function process() {{ inner(); }}"))
            .create();

    let error = sandbox_error(process(&mut phonemizer, "a"));

    assert_eq!(error.kind, JsSandboxErrorKind::Script);
    assert!(error.message.starts_with("js:test_pkg/main.js: process: boom\n"), "{}", error.message);
    assert!(error.message.contains("at inner (main.js:3:"), "{}", error.message);
}

#[test]
fn reports_thrown_values_like_jint() {
    let cases = [("'str'", "str"), ("{ a: 1 }", "undefined"), ("{ message: 'custom' }", "custom"), ("42", "42"), ("null", "null")];
    for (value, message) in cases {
        let mut phonemizer = load(&format!("{INFO}export function process() {{ throw {value}; }}")).create();

        let error = sandbox_error(process(&mut phonemizer, "a"));

        assert!(error.message.starts_with(&format!("js:test_pkg/main.js: process: {message}")), "{}", error.message);
    }
}

#[test]
fn reports_syntax_errors() {
    let dir = test_dir();

    let error = sandbox_error(load_in(&dir, &format!("{INFO}export function process( {{")));

    assert!(error.message.starts_with("js:test_pkg/main.js: load: "), "{}", error.message);
    assert!(error.message.contains("main.js:2:"), "{}", error.message);
    let dir_text = dir.to_string_lossy().to_lowercase();
    assert!(!error.message.to_lowercase().contains(&dir_text), "{}", error.message);
}

#[test]
fn reports_errors_at_load() {
    let error = sandbox_error(load_in(&test_dir(), &format!("{INFO}throw new Error('at load');")));

    assert!(error.message.starts_with("js:test_pkg/main.js: load: at load\n"), "{}", error.message);
}

#[test]
fn runs_top_level_await_but_no_jobs_after_a_call() {
    let mut phonemizer = load(&format!(
        "{INFO}await Promise.resolve(1);
let n = 0; const order = [];
export function process() {{ Promise.resolve().then(() => {{ n++; order.push('job'); }}); order.push('call'); return {{ phonemes: [{{ phoneme: n + ':' + order.join(',') }}] }}; }}"
    ))
    .create();

    assert_eq!(phoneme(&mut phonemizer, "a"), "0:call");
    assert_eq!(phoneme(&mut phonemizer, "a"), "0:call,call");
}

#[test]
fn limits_recursion() {
    let mut phonemizer =
        load(&format!("{INFO}function f(n) {{ return 1 + f(n + 1); }}\nexport function process() {{ f(0); }}")).create();

    let error = sandbox_error(process(&mut phonemizer, "a"));

    assert!(error.message.starts_with("js:test_pkg/main.js: process: "), "{}", error.message);
}

#[test]
fn allows_the_recursion_depth_jint_allows() {
    let depth = eval("function g(n) { return n === 0 ? 0 : 1 + g(n - 1); }\nreturn g(256);");

    assert_eq!(depth, "256");
}

#[test]
fn allows_the_recursion_depth_jint_allows_through_callbacks() {
    let depth = eval("function g(n) { return n === 0 ? 0 : [1].map(() => 1 + g(n - 1))[0]; }\nreturn g(256);");

    assert_eq!(depth, "256");
}

#[test]
fn limits_memory() {
    let script = "export function process() { const a = []; while (true) { a.push(new Array(1000000).fill(1)); } }";
    let mut phonemizer = load(&format!("{INFO}{script}")).create();

    let error = sandbox_error(process(&mut phonemizer, "a"));

    assert_eq!(error.kind, JsSandboxErrorKind::MemoryLimit);
    assert!(error.message.starts_with("js:test_pkg/main.js: process: Script has allocated "), "{}", error.message);
}

#[test]
fn memory_limit_is_not_catchable() {
    let script = "export function process() { try { const a = []; while (true) { a.push(new Array(1000000).fill(1)); } } \
                  catch (e) { return { phonemes: [{ phoneme: 'caught' }] }; } }";
    let mut phonemizer = load(&format!("{INFO}{script}")).create();

    let error = sandbox_error(process(&mut phonemizer, "a"));

    assert_eq!(error.kind, JsSandboxErrorKind::MemoryLimit);
    assert_eq!(phoneme(&mut load(&format!("{INFO}export function process() {{ return {{ phonemes: [{{ phoneme: 'ok' }}] }}; }}")).create(), "a"), "ok");
}

#[test]
fn limits_time_even_when_caught() {
    let script = "export function process() { try { while (true) { } } catch (e) { return { phonemes: [{ phoneme: 'caught' }] }; } }";
    let mut phonemizer = load(&format!("{INFO}{script}")).create();

    let error = sandbox_error(process(&mut phonemizer, "a"));

    assert_eq!(error.kind, JsSandboxErrorKind::Timeout);
    assert_eq!(error.message, "js:test_pkg/main.js: process: The operation has timed out.");
}

#[test]
fn passes_notes_in_the_jint_shape() {
    let note_json = eval("return JSON.stringify(notes[0]) + '|' + JSON.stringify([prev, next, prevNeighbour, nextNeighbour, prevNeighbours]);");

    assert_eq!(
        note_json,
        r#"{"lyric":"a","phoneticHint":null,"tone":60,"position":0,"duration":480,"phonemeAttributes":[]}|[null,null,null,null,[]]"#
    );
}

#[test]
fn passes_phoneme_attributes_in_the_jint_shape() {
    let mut phonemizer =
        load(&format!("{INFO}export function process(notes) {{ return {{ phonemes: [{{ phoneme: JSON.stringify(notes[0].phonemeAttributes) }}] }}; }}"))
            .create();
    let attributes = PhonemeAttributes { index: 0, consonant_stretch_ratio: Some(1.0), voice_color: Some(String::new()), ..Default::default() };
    let note = Note { phoneme_attributes: vec![attributes], ..note("a") };

    let result = phonemizer.process(&[note], None, None, None, None, &[], &PhonemizerContext::default()).unwrap();

    assert_eq!(
        result.phonemes[0].phoneme,
        r#"[{"index":0,"consonantStretchRatio":1,"toneShift":null,"alternate":null,"voiceColor":""}]"#
    );
}

#[test]
fn passes_the_singer_in_the_jint_shape() {
    let mut phonemizer = load(&format!(
        "{INFO}let singer;\nexport function setSinger(s) {{ singer = s; }}\n\
         export function process() {{ return {{ phonemes: [{{ phoneme: [Object.keys(singer).join(','), singer.name, singer.found, \
         JSON.stringify(singer.tryGetOto('- あA3')), JSON.stringify(singer.tryGetOto('nope')), JSON.stringify(singer.tryGetMappedOto('あ')), \
         String(singer.tryGetOto), singer.tryGetMappedOto.name].join('|') }}] }}; }}"
    ))
    .create();
    phonemizer.set_singer(Some(load_singer("ja_vcv"))).unwrap();

    let result = phoneme(&mut phonemizer, "a");

    let parts: Vec<&str> = result.split('|').collect();
    assert_eq!(parts[0], "id,name,found,tryGetOto,tryGetMappedOto");
    assert_eq!(parts[1], "ja_vcv");
    assert_eq!(parts[2], "true");
    assert_eq!(parts[3], r#"{"alias":"- あA3","phonetic":"- あ","set":"N_A3","prefix":"","suffix":"A3","colors":[""]}"#);
    assert_eq!(parts[4], "null");
    assert_eq!(parts[5], "null");
    assert!(parts[6].starts_with("function tryGetOto()"), "{}", parts[6]);
    assert_eq!(parts[7], "tryGetMappedOto");
}

#[test]
fn passes_null_without_a_singer() {
    let mut phonemizer = load(&format!(
        "{INFO}let singer = 1;\nexport function setSinger(s) {{ singer = s; }}\nexport function process() {{ return {{ phonemes: [{{ phoneme: String(singer) }}] }}; }}"
    ))
    .create();
    phonemizer.set_singer(None).unwrap();

    assert_eq!(phoneme(&mut phonemizer, "a"), "null");
}

#[test]
fn host_functions_match_jint() {
    let timing = eval(
        "return [tickToMs(480), tickToMs(1), msToTick(250), msToTick(1.3), msToTick(-1), tickToMs('x'), \
         getParentConsonantStretchRatio(), getParentToneShift(), getParentAlternate(), JSON.stringify(getParentVoiceColor()), \
         readText.name, readText.length, typeof readText].join('|');",
    );
    let unicode = eval("return toUnicodeElements('か\\u3099あ👍🏽e\\u0301').join('|') + '|' + toUnicodeElements(123).join('|');");

    assert_eq!(timing, r#"500.00000000000006|1.0416666666666667|240|1|-1|NaN|1|0||""|readText|0|function"#);
    assert_eq!(unicode, "か\u{3099}|あ|👍🏽|e\u{301}|1|2|3");
}

#[test]
fn passes_set_up_groups() {
    let mut phonemizer = load(&format!(
        "{INFO}let groups;\nexport function setUp(g) {{ groups = g; }}\n\
         export function process() {{ return {{ phonemes: [{{ phoneme: groups.map(g => g.map(n => n.lyric).join('+')).join(',') }}] }}; }}"
    ))
    .create();
    phonemizer.set_up(&[vec![note("a"), note("+")], vec![note("b")]], &PhonemizerContext::default()).unwrap();

    assert_eq!(phoneme(&mut phonemizer, "a"), "a++,b");
}

fn single_phoneme_groups(lyrics: &[&str], tones: &[&str], colors: &[&str]) -> Vec<Vec<Note>> {
    let mut groups: Vec<Vec<Note>> = Vec::new();
    for i in 0..lyrics.len() {
        let note = Note {
            lyric: lyrics[i].to_string(),
            phonetic_hint: None,
            tone: music_math::name_to_tone(tones[i]),
            position: 240 + 240 * i as i32,
            duration: 240,
            phoneme_attributes: vec![PhonemeAttributes {
                index: 0,
                consonant_stretch_ratio: Some(1.0),
                voice_color: Some(colors[i].to_string()),
                ..Default::default()
            }],
        };
        match groups.last_mut() {
            Some(group) if note.lyric.starts_with('+') => group.push(note),
            _ => groups.push(vec![note]),
        }
    }
    groups
}

/// `PhonemizerTestBase.RunPhonemizeTest`'s project: the singer's colors as the CLR options.
fn test_context(singer: &SingerRef) -> PhonemizerContext {
    let mut colors: Vec<String> = singer.subbanks().iter().map(|s| s.color.clone()).collect();
    colors.sort();
    colors.dedup();
    let options: Vec<&str> = colors.iter().map(String::as_str).collect();
    let exp_table = ExpressionTable {
        voice_color: Some(UExpressionDescriptor::options("voice color", abbr::CLR, false, &options)),
        ..Default::default()
    };
    PhonemizerContext { exp_table: std::sync::Arc::new(exp_table), ..Default::default() }
}

#[test]
fn ja_vcv_js_phonemizes_like_ja_vcv() {
    let dir = test_files_dir().join("ja_vcv_js");
    let factory = load_package(&dir).unwrap();
    assert_eq!(factory.tag, "JA VCV JS");
    assert_eq!(factory.id(), "js:ja_vcv_js/ja_vcv.js");
    let singer = load_singer("ja_vcv");
    let ctx = test_context(&singer);
    let cases: [(&[&str], &[&str], &[&str], &[&str]); 4] = [
        (&["あ", "+", "あ", "-"], &["C4", "C4", "C4", "C4"], &["", "", "Clear", ""], &["- あA3", "a あCA3", "-"]),
        (
            &["お", "にょ", "ひょ", "みょ", "びょ", "ぴょ", "りょ"],
            &["A3", "C4", "D4", "E4", "F4", "G3", "F3"],
            &["", "Clear", "", "", "Whisper", "", ""],
            &["- おA3", "o にょCA3", "o ひょD4", "o みょD4", "o びょWD4", "o ぴょA3", "o りょA3"],
        ),
        (&["- ず", "u と", "o R"], &["A3", "C4", "D4"], &["", "", ""], &["- ずA3", "u とA3", "o RD4"]),
        (
            &["\u{304c}", "\u{304b}\u{3099}", "\u{30f4}", "\u{30a6}\u{3099}"],
            &["A3", "C4", "D4", "E4"],
            &["", "", "", ""],
            &["- がA3", "a がA3", "a ヴD4", "u ヴD4"],
        ),
    ];
    for (lyrics, tones, colors, expected) in cases {
        let groups = single_phoneme_groups(lyrics, tones, colors);
        let mut phonemizer = factory.create();
        phonemizer.set_singer(Some(singer.clone())).unwrap();
        phonemizer.set_up(&groups, &ctx).unwrap();
        let mut aliases = Vec::new();
        for i in 0..groups.len() {
            let prev = (i > 0).then(|| &groups[i - 1][0]);
            let next = groups.get(i + 1).map(|g| &g[0]);
            let prevs: &[Note] = if i > 0 { &groups[i - 1] } else { &[] };
            let result = phonemizer.process(&groups[i], prev, next, prev, next, prevs, &ctx).unwrap();
            aliases.extend(result.phonemes.into_iter().map(|p| p.phoneme));
        }
        assert_eq!(aliases, expected, "lyrics {lyrics:?}");
    }
}

#[test]
fn registers_installed_packages() {
    let dependency_dir = test_dir();
    create_package_in(&dependency_dir, "registered_pkg").unwrap();
    write_package(&dependency_dir, "export function process( {");

    crate::factory::register_installed_in(&dependency_dir);

    let factory = openutau_core::api::find_factory("js:registered_pkg/main.js").expect("registered");
    assert_eq!(factory.tag, "REGISTERED PKG");
    assert_eq!(phoneme_of(factory.create()), "a");
}

fn phoneme_of(mut phonemizer: Box<dyn Phonemizer>) -> String {
    let result = phonemizer.process(&[note("a")], None, None, None, None, &[], &PhonemizerContext::default()).unwrap();
    result.phonemes[0].phoneme.clone()
}

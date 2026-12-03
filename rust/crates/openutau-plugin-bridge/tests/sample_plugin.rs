//! End-to-end tests against `rust/dotnet/SamplePlugin` through the real host.
//! They build both .NET projects and skip (pass with a message) when no .NET 10 SDK is available.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use openutau_core::api::{find_factory, Note, Phoneme, PhonemeExpression, Phonemizer, PhonemizerContext, PhonemizerFactory};
use openutau_core::ustx::{ExpressionTable, Singer, SingerRef, UExpressionDescriptor, USingerType, UTempo, UTimeSignature};
use openutau_core::util::TimeAxis;
use openutau_plugin_bridge::{discover_plugins, find_dotnet, register_plugins, BridgeConfig};

const SAMPLE_ID: &str = "OpenUtau.SamplePlugin.SampleDoublePhonemizer";

struct Fixture {
    config: BridgeConfig,
}

fn dotnet_with_sdk() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    let extra = home.map(|h| h.join(".dotnet10").join(if cfg!(windows) { "dotnet.exe" } else { "dotnet" }));
    find_dotnet()
        .into_iter()
        .chain(extra)
        .find(|dotnet| dotnet.is_file() && openutau_plugin_bridge::has_supported_runtime(dotnet) && has_sdk(dotnet))
}

fn has_sdk(dotnet: &Path) -> bool {
    std::fs::read_dir(dotnet.parent().unwrap().join("sdk"))
        .map(|entries| entries.flatten().any(|e| e.file_name().to_string_lossy().starts_with("10.")))
        .unwrap_or(false)
}

fn dotnet_build(dotnet: &Path, project: &Path) {
    let status = Command::new(dotnet)
        .args(["build", "-c", "Release", "-nologo", "-v", "q"])
        .arg(project)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .status()
        .expect("run dotnet build");
    assert!(status.success(), "dotnet build {} failed", project.display());
}

/// Builds the host and the sample plugin once and lays out a data folder with the plugin installed.
fn fixture() -> Option<&'static Fixture> {
    static FIXTURE: OnceLock<Option<Fixture>> = OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let Some(dotnet) = dotnet_with_sdk() else {
                eprintln!("skipped: no dotnet with a .NET 10 SDK found");
                return None;
            };
            let host_project = openutau_plugin_bridge::dev_host_project_dir();
            let sample_project = host_project.join("..").join("SamplePlugin");
            dotnet_build(&dotnet, &host_project.join("OpenUtau.PluginHost.csproj"));
            dotnet_build(&dotnet, &sample_project.join("SamplePlugin.csproj"));

            let data_dir = std::env::temp_dir().join(format!("openutau-bridge-test-{}", std::process::id()));
            let plugins_dir = data_dir.join("Plugins").join("Sample");
            std::fs::create_dir_all(&plugins_dir).unwrap();
            let built = sample_project.join("bin").join("Release").join("net10.0").join("SamplePlugin.dll");
            std::fs::copy(&built, plugins_dir.join("SamplePlugin.dll")).unwrap();
            assert!(!sample_project.join("bin/Release/net10.0/OpenUtau.Core.dll").exists(), "plugin must not ship Core");

            Some(Fixture {
                config: BridgeConfig {
                    plugins_dir: data_dir.join("Plugins"),
                    data_dir: Some(data_dir),
                    dotnet: Some(dotnet),
                    host_dll: None,
                    include_host_builtins: false,
                },
            })
        })
        .as_ref()
}

fn sample_factory(fixture: &Fixture) -> PhonemizerFactory {
    discover_plugins(&fixture.config)
        .expect("discover plugins")
        .into_iter()
        .find(|f| f.id == SAMPLE_ID)
        .expect("sample factory listed")
}

fn note(lyric: &str, position: i32, duration: i32) -> Note {
    Note { lyric: lyric.into(), tone: 60, position, duration, ..Default::default() }
}

fn phonemize(phonemizer: &mut dyn Phonemizer, lyric: &str, ctx: &PhonemizerContext) -> anyhow::Result<Vec<Phoneme>> {
    let notes = [note(lyric, 480, 480)];
    phonemizer.set_up(&[notes.to_vec()], ctx)?;
    Ok(phonemizer.process(&notes, None, None, None, None, &[], ctx)?.phonemes)
}

fn texts(phonemes: &[Phoneme]) -> Vec<&str> {
    phonemes.iter().map(|p| p.phoneme.as_str()).collect()
}

struct TestSinger {
    id: String,
    location: PathBuf,
}

impl Singer for TestSinger {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn name(&self) -> String {
        self.id.clone()
    }
    fn singer_type(&self) -> USingerType {
        USingerType::Classic
    }
    fn location(&self) -> String {
        self.location.to_string_lossy().into_owned()
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        true
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn utau_singer(fixture: &Fixture) -> SingerRef {
    static LOCATION: OnceLock<PathBuf> = OnceLock::new();
    let location = LOCATION.get_or_init(|| {
        let location = fixture.config.data_dir.as_ref().unwrap().join("Singers").join("Bridge Test Bank");
        std::fs::create_dir_all(&location).unwrap();
        std::fs::write(location.join("character.txt"), "name=Bridge Tester\r\nauthor=tests\r\n").unwrap();
        std::fs::write(location.join("oto.ini"), "a.wav=a,0,100,-200,50,0\r\n").unwrap();
        location
    });
    Arc::new(TestSinger { id: "Bridge Test Bank".into(), location: location.clone() })
}

#[test]
fn lists_the_sample_plugin_with_its_attribute() {
    let Some(fixture) = fixture() else { return };

    let factory = sample_factory(fixture);

    assert_eq!(factory.name, "Sample Double Phonemizer");
    assert_eq!(factory.tag, "TEST DOUBLE");
    assert_eq!(factory.author, "Bridge Tests");
    assert_eq!(factory.language, "EN");
}

#[test]
fn process_returns_the_lyric_twice_with_expressions() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();

    let phonemes = phonemize(phonemizer.as_mut(), "la", &PhonemizerContext::default()).unwrap();

    assert_eq!(
        phonemes,
        vec![
            Phoneme::new("la", 0),
            Phoneme {
                phoneme: "la".into(),
                position: 240,
                expressions: vec![PhonemeExpression { abbr: "vel".into(), value: 120.0 }],
                ..Default::default()
            },
        ]
    );
    assert!(!phonemizer.legacy_mapping());
}

#[test]
fn passes_neighbour_notes() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();
    let ctx = PhonemizerContext::default();
    let prev = note("ka", 0, 480);
    let notes = [note("prev", 480, 480)];

    let phonemes = phonemizer.process(&notes, Some(&prev), None, Some(&prev), None, std::slice::from_ref(&prev), &ctx).unwrap();

    assert_eq!(texts(&phonemes.phonemes), ["ka", "ka"]);
}

#[test]
fn set_singer_loads_the_voicebank_with_the_csharp_loader() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();

    phonemizer.set_singer(Some(utau_singer(fixture))).unwrap();
    let singer = phonemize(phonemizer.as_mut(), "singer", &PhonemizerContext::default()).unwrap();
    let track = phonemize(phonemizer.as_mut(), "track", &PhonemizerContext::default()).unwrap();

    assert_eq!(singer[0].phoneme, "Bridge Test Bank|Bridge Tester|Classic");
    assert_eq!(track[0].phoneme, "Bridge Test Bank|1");
}

#[test]
fn set_up_sends_tempo_and_expression_descriptors() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();
    let mut time_axis = TimeAxis::default();
    time_axis.build_segments(480, &[UTimeSignature::new(0, 3, 4)], &[UTempo::new(0, 150.0)]);
    let mut clr = UExpressionDescriptor::numerical("voice color", "clr", 0.0, 1.0, 0.0);
    clr.options = Some(vec!["soft".into(), "power".into()]);
    clr.custom_default_value_override = Some(1.0);
    let ctx = PhonemizerContext {
        time_axis,
        exp_table: Arc::new(ExpressionTable { voice_color: Some(clr), ..Default::default() }),
        ..Default::default()
    };

    let bpm = phonemize(phonemizer.as_mut(), "bpm", &ctx).unwrap();
    let clr = phonemize(phonemizer.as_mut(), "clr", &ctx).unwrap();

    assert_eq!(bpm[0].phoneme, "150");
    assert_eq!(clr[0].phoneme, "power");
}

#[test]
fn plugin_exception_is_an_error_and_the_host_keeps_serving() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();
    let ctx = PhonemizerContext::default();

    let error = phonemize(phonemizer.as_mut(), "throw", &ctx).unwrap_err();
    let after = phonemize(phonemizer.as_mut(), "la", &ctx).unwrap();

    assert_eq!(error.to_string(), "sample failure");
    assert_eq!(texts(&after), ["la", "la"]);
}

#[test]
fn host_crash_gives_an_error_phoneme_and_restarts_with_the_singer() {
    let Some(fixture) = fixture() else { return };
    let mut phonemizer = sample_factory(fixture).create();
    let ctx = PhonemizerContext::default();
    phonemizer.set_singer(Some(utau_singer(fixture))).unwrap();

    let notes = [note("crash", 0, 480)];
    let crashed = phonemizer.process(&notes, None, None, None, None, &[], &ctx).unwrap().phonemes;
    let after = phonemize(phonemizer.as_mut(), "singer", &ctx).unwrap();

    assert_eq!(crashed.len(), 1);
    assert_eq!(crashed[0].phoneme, "error");
    assert!(crashed[0].error.as_deref().unwrap().contains("host"), "{:?}", crashed[0].error);
    assert_eq!(after[0].phoneme, "Bridge Test Bank|Bridge Tester|Classic");
}

#[test]
fn register_plugins_adds_the_sample_factory() {
    let Some(fixture) = fixture() else { return };

    let count = register_plugins(&fixture.config);

    assert_eq!(count, 1);
    assert_eq!(find_factory(SAMPLE_ID).unwrap().name, "Sample Double Phonemizer");
}

#[test]
fn missing_dotnet_registers_nothing() {
    let plugins_dir = std::env::temp_dir().join(format!("openutau-bridge-nodotnet-{}", std::process::id()));
    std::fs::create_dir_all(&plugins_dir).unwrap();
    std::fs::write(plugins_dir.join("Some.Plugin.dll"), b"not really a dll").unwrap();
    let config = BridgeConfig {
        plugins_dir: plugins_dir.clone(),
        dotnet: Some(plugins_dir.join("no-dotnet.exe")),
        ..Default::default()
    };

    let count = register_plugins(&config);

    assert_eq!(count, 0);
    std::fs::remove_dir_all(plugins_dir).unwrap();
}

#[test]
fn empty_plugins_folder_needs_no_host() {
    let config = BridgeConfig { plugins_dir: std::env::temp_dir().join("openutau-bridge-no-such-dir"), ..Default::default() };

    let factories = discover_plugins(&config).unwrap();

    assert!(factories.is_empty());
}

//! Phrase-build tests ported from `PhraseSourceHashTest`, `XsyVariantTest`, `PhraseMergeTest`,
//! `SineFallbackTest` and the render half of `ExpressionGraphTest`.

use std::any::Any;
use std::sync::Arc;

use openutau_core::ustx::{
    PitchPoint, PitchPointShape, Singer, UCurve, UExpression, UExpressionDescriptor, UExpressionType, UNote, UOto, UPhoneme, UProject,
    USingerType, UTrack, UVoicePart,
};
use openutau_expression_graph::{graphs_to_value, UExpressionGraph, UGraphLink, UGraphNode};

use crate::phrase::RenderPhrase;
use crate::pipeline::PhraseSource;
use crate::renderer::{RenderContext, RenderResult, Renderer};
use crate::sine::SineRenderer;

struct FixtureSinger {
    oto_a: Arc<UOto>,
    oto2: Option<Arc<UOto>>,
}

impl Singer for FixtureSinger {
    fn id(&self) -> String {
        "hash-fixture-singer".into()
    }
    fn name(&self) -> String {
        "fixture".into()
    }
    fn singer_type(&self) -> USingerType {
        USingerType::Classic
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        true
    }
    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        (phoneme == "A").then(|| self.oto_a.clone())
    }
    fn try_get_mapped_oto(&self, _phoneme: &str, _tone: i32, _color: Option<&str>) -> Option<Arc<UOto>> {
        self.oto2.clone()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Lays phrases out over their phonemes; `supports_all` reads every expression.
struct FixtureRenderer {
    name: &'static str,
    supports_all: bool,
    padding_ms: f64,
}

const HASH_FIXTURE_RENDERER: &str = "OpenUtau.Core.Pipeline.PhraseSourceHashTest+FixtureRenderer";

impl Renderer for FixtureRenderer {
    fn name(&self) -> &str {
        self.name
    }
    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        self.supports_all || descriptor.abbr == openutau_core::ustx::abbr::MODP
    }
    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: phrase.leading_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: phrase.duration_ms + phrase.leading_ms,
        })
    }
    fn phrase_padding(&self, _singer: Option<&openutau_core::ustx::SingerRef>, _phonemes: &[&UPhoneme]) -> (f64, f64) {
        (self.padding_ms, self.padding_ms)
    }
    fn render(&self, _phrase: &RenderPhrase, _context: &RenderContext) -> anyhow::Result<RenderResult> {
        unimplemented!("fixtures only lay out")
    }
}

fn hash_renderer() -> Arc<dyn Renderer> {
    Arc::new(FixtureRenderer { name: HASH_FIXTURE_RENDERER, supports_all: false, padding_ms: 0.0 })
}

fn note(position: i32, duration: i32, tone: i32, lyric: &str) -> UNote {
    let mut note = UNote { position, duration, tone, lyric: lyric.into(), ..UNote::default() };
    note.pitch.data.clear();
    note.vibrato.set_length(0.0);
    note
}

fn curve(abbr: &str, xs: &[i32], ys: &[i32]) -> UCurve {
    UCurve { xs: xs.to_vec(), ys: ys.to_vec(), ..UCurve::new(abbr) }
}

/// Links the notes in order and gives each a phoneme "A" (with `heads_only`, only the notes
/// that do not extend another, like a phonemizer), then validates the phonemes.
fn finish_part(project: &UProject, track: &UTrack, part: &mut UVoicePart, heads_only: bool) {
    let count = part.notes.len();
    for i in 0..count {
        let position = part.position;
        let note = &mut part.notes[i];
        note.prev = i.checked_sub(1);
        note.next = (i + 1 < count).then_some(i + 1);
        if note.extended_duration == 0 {
            note.extended_duration = note.duration;
        }
        note.position_ms = project.time_axis.tick_pos_to_ms_pos((position + note.position) as f64);
        note.end_ms = project.time_axis.tick_pos_to_ms_pos((position + note.end()) as f64);
    }
    part.phonemes = (0..count)
        .filter(|&i| !heads_only || part.notes[i].extends.is_none())
        .map(|i| {
            let mut phoneme = UPhoneme::default();
            phoneme.raw_position = part.notes[i].position;
            phoneme.raw_phoneme = "A".into();
            phoneme.parent = Some(i);
            phoneme.index = 0;
            phoneme
        })
        .collect();
    part.validate_phonemes(&project.time_axis, track);
    assert!(part.phonemes.iter().all(|p| !p.error));
}

/// The C# `PhraseSourceHashTest.BuildFixture`: a spline pitch segment, vibrato with volume link,
/// a tuning offset, an extended ("+") note, a gap that splits a second phrase, and the pitd, dyn,
/// xsy and custom curves.
fn build_fixture(oto2: Option<Arc<UOto>>) -> (UProject, UVoicePart) {
    let mut project = UProject::default();
    let mut eng = UExpressionDescriptor::numerical("engine", "eng", 0.0, 100.0, 0.0);
    eng.options = Some(vec![String::new()]);
    project.register_expression(eng);
    for (name, abbr, default) in [
        ("volume", "vol", 100.0),
        ("velocity", "vel", 100.0),
        ("modulation", "mod", 0.0),
        ("direct", "dir", 0.0),
        ("shift", "shft", 0.0),
        ("attack", "atk", 100.0),
        ("decay", "dec", 100.0),
        ("modulation plus", "modp", 0.0),
    ] {
        project.register_expression(UExpressionDescriptor::numerical(name, abbr, 0.0, 100.0, default));
    }
    project.register_expression(UExpressionDescriptor::curve("pitch (curve)", "pitd", -5000.0, 5000.0, 0.0));
    project.register_expression(UExpressionDescriptor::curve("dynamics (curve)", "dyn", -60.0, 24.0, 0.0));
    project.register_expression(UExpressionDescriptor::curve("tension (curve)", "tenc", 0.0, 100.0, 50.0));
    project.register_expression(UExpressionDescriptor::curve("custom (curve)", "cstm", 0.0, 100.0, 0.0));
    project.register_expression(UExpressionDescriptor::curve("cross synthesis (curve)", "xsy", 0.0, 100.0, 0.0));

    let expressions = project.expressions.clone();
    let track = &mut project.tracks[0];
    track.singer_ref = Some(Arc::new(FixtureSinger { oto_a: Arc::new(UOto::dummy("A")), oto2 }));
    track.renderer_settings.resampler = None;
    track.renderer_settings.wavtool = None;
    track.rebuild_exp_table(&expressions);

    let mut part = UVoicePart { track_no: 0, position: 960, ..UVoicePart::default() };
    let mut note0 = note(0, 480, 60, "a");
    note0.tuning = 10;
    note0.pitch.data = vec![
        PitchPoint::new(0.0, 5.0, PitchPointShape::Sp),
        PitchPoint::new(240.0, -5.0, PitchPointShape::Sp),
        PitchPoint::new(400.0, 0.0, PitchPointShape::Io),
    ];
    note0.vibrato.set_length(60.0);
    note0.vibrato.set_period(180.0);
    note0.vibrato.set_depth(30.0);
    note0.vibrato.set_vol_link(40.0);
    note0.vibrato.set_in(10.0);
    note0.vibrato.set_out(10.0);
    note0.vibrato.set_shift(0.0);
    note0.vibrato.set_drift(0.0);
    note0.phoneme_expressions.push(UExpression::new(&project.expressions["vel"], Some(0), 80.0));
    let note1 = note(480, 480, 62, "u");
    let mut note2 = note(1200, 480, 64, "e");
    note2.extended_duration = 720;
    let mut note3 = note(1680, 240, 64, "+o");
    note3.extends = Some(2);
    part.notes = vec![note0, note1, note2, note3];
    part.curves = vec![
        curve("pitd", &[0, 480], &[-10, 20]),
        curve("dyn", &[0, 960, 1920], &[-6, 0, -12]),
        curve("tenc", &[240], &[30]),
        curve("cstm", &[720], &[7]),
        curve("xsy", &[0, 960], &[50, 100]),
    ];
    finish_part(&project, &project.tracks[0], &mut part, false);
    (project, part)
}

fn build(project: &UProject, part: &UVoicePart, renderer: Arc<dyn Renderer>) -> Vec<Arc<RenderPhrase>> {
    PhraseSource::from_part(project, &project.tracks[0], part, 0, Some(renderer)).map(|s| s.build_phrases()).unwrap_or_default()
}

fn hashes(phrases: &[Arc<RenderPhrase>]) -> String {
    let mut lines = Vec::new();
    for phrase in phrases {
        lines.push(format!("p {:016x} {:016x} {} {}", phrase.hash, phrase.pre_effect_hash, phrase.position, phrase.end));
        for phone in &phrase.phones {
            lines.push(format!("h {:016x} {} {}", phone.hash, phone.position, phone.end));
        }
    }
    lines.join("\n")
}

#[test]
fn snapshot_path_produces_the_golden_csharp_hashes() {
    let (project, part) = build_fixture(None);

    let phrases = build(&project, &part, hash_renderer());

    assert_eq!(phrases.len(), 2);
    assert_eq!(
        hashes(&phrases),
        "p 421f4de410612c9f dad0a5c0a538bf0d 960 1920\n\
         h 4b02f6dc1b7b8bc0 0 480\n\
         h 2c4217fa2a280880 480 960\n\
         p e396531782f1541c 28f9028f145623b8 2160 2880\n\
         h 0838e47bf75d4e71 0 480\n\
         h 5841af07ae5785eb 480 720"
    );
}

#[test]
fn xsy_variant_swaps_in_oto2_with_masked_hashes_and_shares_the_rest() {
    let oto2 = Arc::new(UOto::dummy("B"));
    let (mut project, part) = build_fixture(Some(oto2.clone()));
    let mut clry = UExpressionDescriptor::options("voice color 2", "clry", false, &["", "soft"]);
    clry.kind = UExpressionType::Options;
    project.register_expression(clry);
    let expressions = project.expressions.clone();
    project.tracks[0].rebuild_exp_table(&expressions);
    let phrase = build(&project, &part, hash_renderer()).remove(0);

    let variant = phrase.build_xsy_variant();

    assert_eq!(variant.hash, phrase.hash ^ 0x5858585858585858);
    for (original, swapped) in phrase.phones.iter().zip(&variant.phones) {
        match &original.oto2 {
            Some(oto2) => {
                assert!(Arc::ptr_eq(swapped.oto.as_ref().unwrap(), oto2));
                assert_eq!(swapped.hash, original.hash ^ 0x5858585858585858);
            }
            None => assert!(Arc::ptr_eq(original, swapped)),
        }
    }
    assert!(Arc::ptr_eq(&phrase.pitches, &variant.pitches));
    assert!(Arc::ptr_eq(&phrase.notes, &variant.notes));
    assert!(phrase.shares_cache_files_with(&variant));
}

fn padded_renderer(padding_ms: f64) -> Arc<dyn Renderer> {
    Arc::new(FixtureRenderer { name: "PAD", supports_all: true, padding_ms })
}

fn spaced_part(project: &UProject, count: i32, gap: i32) -> UVoicePart {
    let mut part = UVoicePart { track_no: 0, ..UVoicePart::default() };
    part.notes = (0..count).map(|i| note(i * (240 + gap), 240, 60, "a")).collect();
    finish_part(project, &project.tracks[0], &mut part, false);
    part
}

#[test]
fn contiguous_notes_make_one_phrase() {
    let (project, _) = build_fixture(None);
    let part = spaced_part(&project, 40, 0);

    assert_eq!(build(&project, &part, padded_renderer(0.0)).len(), 1);
}

#[test]
fn gaps_shorter_than_the_padding_merge_into_one_phrase() {
    let (project, _) = build_fixture(None);
    // 60 ticks at 120 bpm are 62.5 ms, under the 100 ms head plus 100 ms tail padding.
    let part = spaced_part(&project, 4, 60);

    assert_eq!(build(&project, &part, padded_renderer(100.0)).len(), 1);
}

#[test]
fn gaps_split_phrases_without_padding() {
    let (project, _) = build_fixture(None);
    let part = spaced_part(&project, 4, 60);

    assert_eq!(build(&project, &part, padded_renderer(0.0)).len(), 4);
}

#[test]
fn wide_gaps_split_phrases_despite_the_padding() {
    let (project, _) = build_fixture(None);
    let part = spaced_part(&project, 4, 480);

    assert_eq!(build(&project, &part, padded_renderer(100.0)).len(), 4);
}

fn sine_part(project: &UProject, lyrics: &[(&str, i32, i32, bool)]) -> UVoicePart {
    let mut part = UVoicePart { track_no: 0, ..UVoicePart::default() };
    part.notes = lyrics.iter().map(|&(lyric, position, duration, _)| note(position, duration, 60, lyric)).collect();
    for (i, &(_, _, _, extends)) in lyrics.iter().enumerate() {
        if extends {
            part.notes[i].extends = Some(i - 1);
        }
    }
    finish_part(project, &project.tracks[0], &mut part, true);
    part
}

#[test]
fn sine_fallback_makes_one_phrase_per_note_split_at_gaps() {
    let (project, _) = build_fixture(None);
    let part = sine_part(&project, &[("a", 0, 480, false), ("b", 480, 480, false), ("c", 1440, 480, false)]);

    let phrases = build(&project, &part, SineRenderer::instance());

    assert_eq!(phrases.iter().map(|p| (p.position, p.end)).collect::<Vec<_>>(), vec![(0, 480), (480, 960), (1440, 1920)]);
}

#[test]
fn sine_fallback_keeps_slurred_extensions_in_the_phrase_but_not_plain_ones() {
    let (project, _) = build_fixture(None);
    let part = sine_part(&project, &[("a", 0, 480, false), ("+*", 480, 240, true), ("+", 720, 240, true)]);

    let phrases = build(&project, &part, SineRenderer::instance());

    assert_eq!(phrases.iter().map(|p| (p.position, p.end)).collect::<Vec<_>>(), vec![(0, 720), (720, 960)]);
}

#[test]
fn sine_tone_reaches_full_amplitude_and_fades_out() {
    let (project, _) = build_fixture(None);
    let part = sine_part(&project, &[("a", 0, 480, false)]);
    let phrase = build(&project, &part, SineRenderer::instance()).remove(0);
    let result = SineRenderer.layout(&phrase).unwrap();

    let samples = SineRenderer.synthesize(&phrase, &result, 22050);

    let peak = samples[4410..8820].iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.25).abs() < 0.01, "peak {peak}");
    assert!(samples[22049].abs() < 0.001);
}

const GRAPH_RENDERER: &str = "TEST";

fn graph_node(id: i32, kind: &str, parameters: &[(&str, &str)]) -> UGraphNode {
    let mut node = UGraphNode::new(id, kind);
    for (key, value) in parameters {
        node.set(key, value);
    }
    node
}

fn graph_link(from: i32, to: i32, port: &str) -> UGraphLink {
    UGraphLink { from, from_port: None, to, to_port: Some(port.into()) }
}

fn graph(nodes: Vec<UGraphNode>, links: Vec<UGraphLink>) -> UExpressionGraph {
    UExpressionGraph {
        id: "g".into(),
        name: Some("G".into()),
        renderer: Some(GRAPH_RENDERER.into()),
        preferred_pitch_curve: None,
        nodes,
        links,
    }
}

/// The phrase fixture with a renderer reading every expression, a numeric flag, an options
/// flag, and per-phoneme values: volume 80 on the first phoneme, gender 20 on the second and the
/// "Y" option on the third and fourth.
fn graph_fixture(graph: Option<UExpressionGraph>) -> (UProject, UVoicePart) {
    let (mut project, mut part) = build_fixture(None);
    project.tracks[0].renderer_settings.renderer = Some(GRAPH_RENDERER.into());
    project.register_expression(UExpressionDescriptor::numerical_with_flag("gender", "gen", -100.0, 100.0, 0.0, "g"));
    project.register_expression(UExpressionDescriptor::options("growl", "grw", true, &["", "Y"]));
    project.register_expression(UExpressionDescriptor::masked_curve("pitch override", "pito", 2400.0, 10800.0, 6000.0));
    project.register_expression(UExpressionDescriptor::masked_curve("rendered pitch", "rpit", 2400.0, 10800.0, 6000.0));
    let expressions = project.expressions.clone();
    project.tracks[0].rebuild_exp_table(&expressions);
    part.notes[0].phoneme_expressions.retain(|e| e.abbr != "vol");
    part.notes[0].phoneme_expressions.push(UExpression::new(&expressions["vol"], Some(0), 80.0));
    part.notes[1].phoneme_expressions.push(UExpression::new(&expressions["gen"], Some(0), 20.0));
    part.notes[2].phoneme_expressions.push(UExpression::new(&expressions["grw"], Some(0), 1.0));
    part.validate_phonemes(&project.time_axis, &project.tracks[0]);
    if let Some(graph) = graph {
        project.expression_graphs = Some(graphs_to_value(&[graph]));
        project.default_expression_graphs = Some([(GRAPH_RENDERER.to_string(), "g".to_string())].into_iter().collect());
    }
    (project, part)
}

fn graph_phrases(project: &UProject, part: &UVoicePart) -> Vec<Arc<RenderPhrase>> {
    build(project, part, Arc::new(FixtureRenderer { name: GRAPH_RENDERER, supports_all: true, padding_ms: 0.0 }))
}

fn bits(values: &[f32]) -> String {
    values.iter().map(|v| v.to_bits().to_string()).collect::<Vec<_>>().join(",")
}

fn snapshot(phrases: &[Arc<RenderPhrase>]) -> String {
    let mut lines = Vec::new();
    for phrase in phrases {
        lines.push(format!("p {:016x} {:016x}", phrase.hash, phrase.pre_effect_hash));
        lines.push(bits(&phrase.pitches));
        for array in [&phrase.dynamics, &phrase.tension, &phrase.xsy] {
            lines.push(array.as_ref().map_or(String::new(), |a| bits(a)));
        }
        for (abbr, values) in phrase.curves.iter() {
            lines.push(format!("{abbr} {}", bits(values)));
        }
        for phone in &phrase.phones {
            let envelope: Vec<String> = phone.envelope.iter().map(|(x, y)| format!("{x},{y}")).collect();
            lines.push(format!(
                "h {:016x} {} {} {} {} {}",
                phone.hash,
                flags(phone),
                phone.volume,
                phone.velocity,
                phone.modulation,
                envelope.join(" ")
            ));
        }
    }
    lines.join("\n")
}

fn flags(phone: &crate::phrase::RenderPhone) -> String {
    phone.flags.iter().map(|(flag, value, _)| format!("{flag}{}", value.map_or(String::new(), |v| v.to_string()))).collect::<Vec<_>>().join(" ")
}

fn identity_graph(project: &UProject) -> UExpressionGraph {
    let mut nodes = Vec::new();
    let mut links = Vec::new();
    let mut add = |abbrs: Vec<String>, input: &str, output: &str| {
        for abbr in abbrs {
            let id = nodes.len() as i32 + 1;
            nodes.push(graph_node(id, input, &[("abbr", &abbr)]));
            nodes.push(graph_node(id + 1, output, &[("abbr", &abbr)]));
            links.push(graph_link(id, id + 1, "value"));
        }
    };
    let of_kind = |kind: UExpressionType| project.expressions.values().filter(|d| d.kind == kind).map(|d| d.abbr.clone()).collect();
    add(of_kind(UExpressionType::Curve), "curve_input", "curve_output");
    add(of_kind(UExpressionType::Numerical), "phoneme_input", "phoneme_output");
    graph(nodes, links)
}

#[test]
fn identity_graph_changes_nothing() {
    let (project, part) = graph_fixture(None);
    let without_graph = snapshot(&graph_phrases(&project, &part));
    let identity = identity_graph(&project);

    let (project, part) = graph_fixture(Some(identity));

    assert!(openutau_expression_graph::for_track(&project, &project.tracks[0]).is_some());
    assert_eq!(snapshot(&graph_phrases(&project, &part)), without_graph);
}

#[test]
fn driven_curves_reach_the_phrase() {
    let (project, part) = graph_fixture(None);
    let before = graph_phrases(&project, &part);
    // tenc = cstm * 3 + 10. The custom curve has a single point, 7 at tick 720, and is 0 elsewhere.
    let driving = graph(
        vec![
            graph_node(1, "curve_input", &[("abbr", "cstm")]),
            graph_node(2, "multiply", &[("b", "3")]),
            graph_node(3, "add", &[("b", "10")]),
            graph_node(4, "curve_output", &[("abbr", "tenc")]),
        ],
        vec![graph_link(1, 2, "a"), graph_link(2, 3, "a"), graph_link(3, 4, "value")],
    );

    let (project, part) = graph_fixture(Some(driving));
    let after = graph_phrases(&project, &part);

    assert!(after[0].tension.as_ref().unwrap().contains(&31.0));
    assert!(after[1].tension.as_ref().unwrap().iter().all(|&v| v == 10.0));
    assert!(before[0].driven_curves.is_none());
    assert_eq!(after[1].driven_curves.as_ref().unwrap()["tenc"], **after[1].tension.as_ref().unwrap());
    assert_ne!(before[0].hash, after[0].hash);
    assert_eq!(before[0].dynamics, after[0].dynamics);
    let cstm = |p: &RenderPhrase| p.curves.iter().find(|c| c.0 == "cstm").unwrap().1.clone();
    assert_eq!(cstm(&before[0]), cstm(&after[0]));
}

#[test]
fn driven_curves_stay_in_their_range() {
    let driving = graph(
        vec![graph_node(1, "constant", &[("value", "500")]), graph_node(2, "curve_output", &[("abbr", "tenc")])],
        vec![graph_link(1, 2, "value")],
    );

    let (project, part) = graph_fixture(Some(driving));

    assert!(graph_phrases(&project, &part)[0].tension.as_ref().unwrap().iter().all(|&v| v == 100.0));
}

#[test]
fn driven_phoneme_values_reach_the_phones() {
    // Volume = dyn + 100 at each phoneme's position; gender = 30 everywhere.
    let driving = graph(
        vec![
            graph_node(1, "curve_input", &[("abbr", "dyn")]),
            graph_node(2, "add", &[("b", "100")]),
            graph_node(3, "phoneme_output", &[("abbr", "vol")]),
            graph_node(4, "constant", &[("value", "30.7")]),
            graph_node(5, "phoneme_output", &[("abbr", "gen")]),
        ],
        vec![graph_link(1, 2, "a"), graph_link(2, 3, "value"), graph_link(4, 5, "value")],
    );
    let (project, part) = graph_fixture(Some(driving));

    let phones: Vec<_> = graph_phrases(&project, &part).iter().flat_map(|p| p.phones.clone()).collect();

    // The fixture's dyn at the phonemes (0, 480, 1200, 1680): -6, -3, -3 and -9.
    assert_eq!(phones.iter().map(|p| p.volume).collect::<Vec<_>>(), vec![94.0 * 0.01, 97.0 * 0.01, 97.0 * 0.01, 91.0 * 0.01]);
    assert_eq!(
        phones.iter().map(|p| p.driven_expressions.as_ref().unwrap()["vol"]).collect::<Vec<_>>(),
        vec![94.0, 97.0, 97.0, 91.0]
    );
    // The envelope levels follow: the fixture's attack and decay are both 100.
    assert_eq!(phones[0].envelope[1..4].iter().map(|p| p.1).collect::<Vec<_>>(), vec![94.0, 94.0, 0.0]);
    assert_eq!(phones.iter().map(|p| flags(p)).collect::<Vec<_>>(), vec!["g30 ", "g30 ", "g30 Y", "g30 Y"]);
}

#[test]
fn timing_expressions_cannot_be_driven() {
    let (project, part) = graph_fixture(None);
    let before = snapshot(&graph_phrases(&project, &part));
    let driving = graph(
        vec![
            graph_node(1, "constant", &[("value", "50")]),
            graph_node(2, "phoneme_output", &[("abbr", "vel")]),
            graph_node(3, "phoneme_output", &[("abbr", "shft")]),
            graph_node(4, "phoneme_output", &[("abbr", "grw")]),
        ],
        vec![graph_link(1, 2, "value"), graph_link(1, 3, "value"), graph_link(1, 4, "value")],
    );

    let (project, part) = graph_fixture(Some(driving));

    assert_eq!(snapshot(&graph_phrases(&project, &part)), before);
}

fn pitch_with(source: &str) -> Vec<f32> {
    let driving = graph(
        vec![graph_node(1, "pitch_input", &[("source", source)]), graph_node(2, "pitch_output", &[])],
        vec![graph_link(1, 2, "value")],
    );
    let (project, part) = graph_fixture(Some(driving));
    graph_phrases(&project, &part)[0].pitches.to_vec()
}

#[test]
fn pitch_sources_split_the_phrase_pitch() {
    let (project, part) = graph_fixture(None);
    let phrase = graph_phrases(&project, &part).remove(0);
    let start = phrase.position - part.position - phrase.leading;

    let bend = pitch_with("pitch_bend");
    let vibrato = pitch_with("vibrato");

    // The fixture has no MOD+, so bend + vibrato is the pitch before the deviation curve.
    for ((b, v), expected) in bend.iter().zip(&vibrato).zip(phrase.pitches_before_deviation.iter()) {
        assert!((b + v - expected).abs() <= 1e-3);
    }
    // Only the first note has vibrato, over its last 60%: ticks 192 to 480.
    for (i, &v) in vibrato.iter().enumerate() {
        let tick = start + i as i32 * 5;
        if !(190..480).contains(&tick) {
            assert_eq!(v, 0.0, "tick {tick}");
        }
    }
    assert!(vibrato.iter().any(|v| v.abs() > 10.0));
    assert!(pitch_with("mod_plus").iter().all(|&v| v == 0.0));
    // Each note's tone and tuning as a step: 60 + 10 cents until 480, then 62.
    let notes = pitch_with("notes");
    for (i, &v) in notes.iter().enumerate() {
        let expected = if start + i as i32 * 5 < 480 { 6010.0 } else { 6200.0 };
        assert_eq!(v, expected, "index {i}");
    }
}

#[test]
fn pitch_can_drive_curves() {
    // tenc = pitch above C4, in semitones.
    let driving = graph(
        vec![
            graph_node(1, "pitch_input", &[("source", "pitch_bend")]),
            graph_node(2, "map_range", &[("in_min", "6000"), ("in_max", "6100"), ("out_min", "0"), ("out_max", "1")]),
            graph_node(3, "curve_output", &[("abbr", "tenc")]),
        ],
        vec![graph_link(1, 2, "value"), graph_link(2, 3, "value")],
    );
    let (project, part) = graph_fixture(Some(driving));

    let phrase = graph_phrases(&project, &part).remove(0);

    let expected: Vec<f32> = pitch_with("pitch_bend").iter().map(|p| ((p - 6000.0) / 100.0).clamp(0.0, 100.0)).collect();
    assert_eq!(**phrase.tension.as_ref().unwrap(), expected);
}

/// A voicebank of one 220 Hz recording, ten harmonics deep so pitch shifts keep their energy.
struct WorldlineFixture {
    _dir: tempfile::TempDir,
    project: UProject,
    part: UVoicePart,
}

fn worldline_fixture(tone: i32) -> WorldlineFixture {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    let samples: Vec<f32> = (0..44100)
        .map(|i| {
            let phase = 2.0 * std::f64::consts::PI * 220.0 * i as f64 / 44100.0;
            (1..=10).map(|k| 0.25 * (k as f64 * phase).sin() / k as f64).sum::<f64>() as f32
        })
        .collect();
    openutau_audio::format::write_mono16_wav(&wav, &samples).unwrap();
    let oto = UOto { file: wav.to_string_lossy().into_owned(), offset: 100.0, consonant: 50.0, ..UOto::dummy("A") };
    let (mut project, _) = build_fixture(None);
    project.tracks[0].singer_ref = Some(Arc::new(FixtureSinger { oto_a: Arc::new(oto), oto2: None }));
    let mut part = UVoicePart { track_no: 0, ..UVoicePart::default() };
    part.notes = vec![note(0, 480, tone, "a")];
    finish_part(&project, &project.tracks[0], &mut part, false);
    WorldlineFixture { _dir: dir, project, part }
}

fn worldline_render(fixture: &WorldlineFixture, renderer: Arc<dyn Renderer>, version: i32) -> (Arc<RenderPhrase>, RenderResult) {
    let phrase = build(&fixture.project, &fixture.part, renderer.clone()).remove(0);
    let cache = openutau_core::util::path_manager::PathManager::inst().cache_path.join(format!("wdl-v{version}-{:016x}.wav", phrase.hash));
    let _ = std::fs::remove_file(cache);
    let progress = crate::renderer::Progress::new(1, Arc::new(crate::renderer::NoRenderEvents));
    let cancellation = crate::renderer::CancellationToken::new();
    let context = RenderContext {
        progress: &progress,
        track_no: 0,
        cancellation: &cancellation,
        is_pre_render: false,
        events: &crate::renderer::NoRenderEvents,
        phrase_events: None,
    };
    let result = renderer.render(&phrase, &context).unwrap();
    (phrase, result)
}

fn median_pitch(samples: &[f32]) -> f64 {
    let f0 = openutau_worldline::f0_contour(samples, 44100, 5.0, openutau_worldline::F0Method::Dio);
    let mut voiced: Vec<f64> = f0.into_iter().filter(|&f| f > 0.0).collect();
    assert!(voiced.len() > 10, "too few voiced frames: {}", voiced.len());
    voiced.sort_by(f64::total_cmp);
    voiced[voiced.len() / 2]
}

fn assert_rendered_note(samples: &[f32], expected_hz: f64, duration_ms: f64) {
    let duration_samples = duration_ms * 44.1;
    assert!(samples.len() as f64 >= duration_samples * 0.9 && (samples.len() as f64) < duration_samples + 4410.0, "{} samples", samples.len());
    assert!(samples.iter().all(|s| s.is_finite()), "non-finite samples");
    let pitch = median_pitch(&samples[2205..samples.len() - 2205]);
    assert!((pitch / expected_hz - 1.0).abs() < 0.01, "pitch {pitch} Hz, expected {expected_hz} Hz");
}

/// WorldlineR11Test.RendererIds.
#[test]
fn worldline_renderer_ids_resolve_to_their_versions_and_share_worldline_r_graphs() {
    use crate::renderers::{get_or_create, supported_renderers, WORLDLINE_R, WORLDLINE_R11, WORLDLINE_R2};

    for id in [WORLDLINE_R, WORLDLINE_R11, WORLDLINE_R2] {
        let renderer = get_or_create(id).unwrap();
        assert_eq!(renderer.name(), id);
        assert_eq!(renderer.expression_graph_slot(), WORLDLINE_R);
    }
    assert_eq!(get_or_create("WORLDLINE-X").unwrap().name(), WORLDLINE_R);
    assert!(supported_renderers(USingerType::Classic).contains(&WORLDLINE_R11));
}

/// WorldlineR11Test.DefaultRendererPreference.
#[test]
fn classic_singers_take_worldline_r11_as_the_default_renderer_preference() {
    use crate::renderers::{default_renderer, renderer_options, DIFFSINGER, WORLDLINE_R11};
    use openutau_core::util::preferences;

    assert!(renderer_options().contains(&WORLDLINE_R11));
    let previous = std::mem::replace(&mut preferences::get_mut().default_renderer, WORLDLINE_R11.to_string());
    let classic = default_renderer(USingerType::Classic);
    let diffsinger = default_renderer(USingerType::DiffSinger);
    preferences::get_mut().default_renderer = previous;

    assert_eq!(classic.as_deref(), Some(WORLDLINE_R11));
    assert_eq!(diffsinger.as_deref(), Some(DIFFSINGER));
}

#[test]
fn worldline_is_the_default_internal_resampler() {
    let resampler = crate::classic::ToolsManager::inst().get_resampler(None);

    assert_eq!(resampler.name(), "worldline");
    assert!(resampler.is_built_in() && resampler.uses_curves());
    assert!(resampler.manifest().is_some_and(|m| m.expressions.contains_key("ten")));
}

#[test]
fn worldline_resampler_renders_a_note_at_its_pitch() {
    use crate::classic::Resampler;
    let fixture = worldline_fixture(64);
    let phrase = Arc::new(build(&fixture.project, &fixture.part, hash_renderer()).remove(0));
    let item = crate::classic::ResamplerItem::new(&phrase, &phrase.phones[0]).unwrap();

    let samples = crate::classic::WorldlineResampler::new().do_resampler(&item).unwrap();

    assert_eq!(samples.len(), (item.dur_required * 44100.0 / 1000.0) as usize);
    assert_rendered_note(&samples, 329.6275569128699, item.dur_required);
}

#[test]
fn worldline_r_renders_a_phrase_at_its_pitch() {
    let fixture = worldline_fixture(64);
    let renderer = Arc::new(crate::classic::WorldlineRenderer::new(crate::classic::WorldlineVersion::R1));

    let (phrase, result) = worldline_render(&fixture, renderer, 10);

    assert_rendered_note(result.samples.as_ref().unwrap(), 329.6275569128699, phrase.duration_ms + phrase.leading_ms);
}

struct ScaledHarmonic;

impl crate::classic::HarmonicSeparator for ScaledHarmonic {
    fn sample_rate(&self) -> i32 {
        44100
    }

    fn harmonic(&self, _source_file: &str, samples: &[f32]) -> anyhow::Result<Vec<f32>> {
        Ok(samples.iter().map(|s| s * 0.9).collect())
    }
}

#[test]
fn worldline_r11_renders_a_phrase_at_its_pitch() {
    crate::classic::register_harmonic_separator(Arc::new(ScaledHarmonic));
    let fixture = worldline_fixture(62);
    let renderer = Arc::new(crate::classic::WorldlineRenderer::new(crate::classic::WorldlineVersion::R11));

    let (phrase, result) = worldline_render(&fixture, renderer, 11);

    assert_rendered_note(result.samples.as_ref().unwrap(), 293.6647679174076, phrase.duration_ms + phrase.leading_ms);
}

/// Checks the mel model's padding and plays a constant 1.
struct ConstantVocoder;

impl crate::classic::WorldlineR2Vocoder for ConstantVocoder {
    fn synthesize(&self, f0: &[f32], sp_env: &[f32], ap: &[f32], sp_size: usize) -> anyhow::Result<Vec<f32>> {
        anyhow::ensure!(f0.len() % 16 == 0 && f0[..4].iter().all(|&f| f == 0.0), "f0 padding");
        anyhow::ensure!(sp_env.len() == f0.len() * sp_size && ap.len() == sp_env.len() && ap[..sp_size].iter().all(|&a| a == 1.0), "feature padding");
        Ok(vec![1.0; f0.len() * 512])
    }
}

#[test]
fn worldline_r2_cuts_the_padding_and_eases_the_vocoder_output() {
    crate::classic::register_worldline_r2_vocoder(Arc::new(ConstantVocoder));
    let fixture = worldline_fixture(64);
    let renderer = Arc::new(crate::classic::WorldlineRenderer::new(crate::classic::WorldlineVersion::R2));

    let (_, result) = worldline_render(&fixture, renderer, 20);

    let samples = result.samples.unwrap();
    assert_eq!(samples.len() % 512, 0);
    assert_eq!(samples[0], 0.0);
    assert_eq!(samples[256], 0.5);
    assert_eq!(samples[samples.len() / 2], 1.0);
    assert_eq!(*samples.last().unwrap(), 1.0 / 512.0);
}

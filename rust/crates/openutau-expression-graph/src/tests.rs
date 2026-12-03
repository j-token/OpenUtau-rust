use std::collections::HashMap;

use indexmap::IndexMap;
use openutau_core::format::expression_graph_yaml::ExpressionGraphYaml;
use openutau_core::format::{ustx, yaml_writer};
use openutau_core::ustx::{abbr, UCurve, UExpressionDescriptor, UMaskedCurve, UProject};
use openutau_doc::{DocManager, UCommand};

use crate::types::*;
use crate::*;

const RENDERER: &str = "TEST";

fn node(id: i32, kind: &str, parameters: &[(&str, &str)]) -> UGraphNode {
    let mut node = UGraphNode::new(id, kind);
    for (key, value) in parameters {
        node.set(key, value);
    }
    node
}

fn link(from: i32, to: i32, port: &str) -> UGraphLink {
    UGraphLink { from, from_port: None, to, to_port: Some(port.to_string()) }
}

fn link_from(from: i32, from_port: &str, to: i32, port: &str) -> UGraphLink {
    UGraphLink { from, from_port: Some(from_port.to_string()), to, to_port: Some(port.to_string()) }
}

fn graph(nodes: Vec<UGraphNode>, links: Vec<UGraphLink>) -> UExpressionGraph {
    UExpressionGraph {
        id: "g".into(),
        name: Some("G".into()),
        renderer: Some(RENDERER.into()),
        nodes,
        links,
        ..Default::default()
    }
}

fn curve(abbr: &str, points: &[(i32, i32)], default_y: i32) -> CurveSource {
    let mut curve = UCurve::new(abbr);
    curve.xs = points.iter().map(|p| p.0).collect();
    curve.ys = points.iter().map(|p| p.1).collect();
    CurveSource { curve, default_y }
}

/// `PhraseSourceHashTest.BuildFixture` as the graph sees it, at 120 BPM: notes at 0-480, 480-960 and, after a
/// gap, 1200-1680 with an extension note at 1680-1920; one phoneme per note; two phrases. dyn is -6 at 0,
/// 0 at 960 and -12 at 1920; cstm has a single point, 7 at 720. Volume 80 on the first phoneme, gender 20 on
/// the second.
fn fixture(part_position: i32) -> GraphInputs {
    let project = UProject::default();
    let curves = vec![curve(abbr::DYN, &[(0, -6), (960, 0), (1920, -12)], 0), curve("cstm", &[(720, 7)], 0)];
    let curve_defaults: HashMap<String, i32> =
        [("pitd", 0), ("dyn", 0), ("tenc", 50), ("cstm", 0), ("xsy", 0)].map(|(a, y)| (a.to_string(), y)).into();
    let note = |index, position, duration, next, extends| NoteSource {
        index,
        position,
        duration,
        end: position + duration,
        next,
        extends,
    };
    let notes = vec![note(0, 0, 480, 1, -1), note(1, 480, 480, 2, -1), note(2, 1200, 480, 3, -1), note(3, 1680, 240, -1, 2)];
    let values: HashMap<String, Vec<f32>> =
        [("vol", vec![80.0, 100.0, 100.0, 100.0]), ("gen", vec![0.0, 20.0, 0.0, 0.0])].map(|(a, v)| (a.to_string(), v)).into();
    GraphInputs::new(project.time_axis.clone(), part_position, 480, curves, curve_defaults, notes)
        .with_phonemes(PhonemeAnchors::new(vec![0, 480, 1200, 1680], values))
        .with_phrases(vec![0, 1, 2, 3], vec![(0, 2), (2, 4)])
}

fn evaluate(graph: &UExpressionGraph, inputs: &GraphInputs, ticks: &[i32]) -> IndexMap<String, Vec<f32>> {
    let program = ExpressionGraphProgram::compile(graph).unwrap();
    program.evaluate(&GraphContext::new(inputs), ticks)
}

fn tenc(graph: &UExpressionGraph, inputs: &GraphInputs, ticks: &[i32]) -> Vec<f32> {
    evaluate(graph, inputs, ticks).shift_remove("tenc").unwrap()
}

fn compile_error(graph: &UExpressionGraph) -> String {
    ExpressionGraphProgram::compile(graph).unwrap_err()
}

fn seconds_between(inputs: &GraphInputs, from: i32, to: i32) -> f64 {
    (inputs.axis.tick_pos_to_ms_pos(to as f64) - inputs.axis.tick_pos_to_ms_pos(from as f64)) / 1000.0
}

fn assert_close(actual: &[f32], expected: &[f32], tolerance: f32) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() <= tolerance, "{actual:?} vs {expected:?}");
    }
}

fn project_with(graph: &UExpressionGraph) -> UProject {
    let mut project = UProject::default();
    project.tracks[0].renderer_settings.renderer = Some(RENDERER.into());
    project.expression_graphs = Some(graphs_to_value(std::slice::from_ref(graph)));
    project.default_expression_graphs = Some(IndexMap::from([(RENDERER.to_string(), graph.id.clone())]));
    project
}

#[test]
fn phrase_index_is_built_on_first_use_and_shared() {
    let inputs = fixture(960);
    let contexts: Vec<GraphContext> =
        inputs.phrase_groups().iter().map(|g| GraphContext::new(&inputs).for_phrase(g.0)).collect();
    assert!(!inputs.is_phrase_index_built());

    std::thread::scope(|scope| {
        for context in &contexts {
            scope.spawn(|| context.phrase_note_at(0, None));
        }
    });

    assert!(inputs.is_phrase_index_built());
    assert!(!fixture(960).is_phrase_index_built());
}

#[test]
fn cubic_slew_follows_moving_targets() {
    for slope in ["10", "-10"] {
        let graph = graph(
            vec![
                node(1, TIME, &[]),
                node(2, MULTIPLY, &[("b", slope)]),
                node(3, SLEW, &[("speed", "2"), ("easing", "cubic")]),
                node(4, CURVE_OUTPUT, &[("abbr", "tenc")]),
            ],
            vec![link(1, 2, "a"), link(2, 3, VALUE), link(3, 4, VALUE)],
        );
        let inputs = fixture(0);
        let run = |step: usize| {
            let ticks: Vec<i32> = (0..=960 / step).map(|i| (i * step) as i32).collect();
            let values = tenc(&graph, &inputs, &ticks);
            for i in 1..values.len() {
                let dt = seconds_between(&inputs, ticks[i - 1], ticks[i]);
                assert!(((values[i] - values[i - 1]).abs() as f64) <= 2.0 * dt + 0.000001);
            }
            values
        };

        let coarse = run(10);
        let fine = run(1);

        let seconds = seconds_between(&inputs, 0, 960);
        let last = fine.last().unwrap().abs() as f64;
        assert!(last >= seconds && last <= 2.0 * seconds + 0.00001);
        // Retargeting is sampled, so trajectories need not match exactly, but a tenfold denser grid must stay
        // within 10% of the maximum travel, not freeze.
        assert!(((coarse.last().unwrap() - fine.last().unwrap()).abs() as f64) <= 0.1 * 2.0 * seconds);
        assert_eq!(fine, run(1));
    }
}

#[test]
fn phrase_counter_resets_and_counts_extension_notes() {
    let graph = graph(
        vec![
            node(1, PHRASE_NOTES, &[]),
            node(2, CURVE_OUTPUT, &[("abbr", "tenc")]),
            node(3, CURVE_OUTPUT, &[("abbr", "cstm")]),
            node(4, PHONEME_OUTPUT, &[("abbr", "gen")]),
        ],
        vec![link(1, 2, VALUE), link_from(1, "count", 3, VALUE), link(1, 4, VALUE)],
    );
    let inputs = fixture(960);
    let program = ExpressionGraphProgram::compile(&graph).unwrap();
    let context = GraphContext::new(&inputs);

    let result = program.evaluate(&context, &[0, 480, 1000, 1200, 1680]);

    assert_eq!(result["tenc"], [0.0, 1.0, -1.0, 0.0, 1.0]);
    assert_eq!(result["cstm"], [2.0, 2.0, 0.0, 2.0, 2.0]);
    assert_eq!(program.evaluate_phonemes(&context)["gen"], [0.0, 1.0, 0.0, 1.0]);
    // The active render phrase keeps its count through leading/trailing padding.
    let active = GraphContext::new(&inputs).for_phrase(2);
    assert_eq!(active.phrase_note_at(1000, None), (-1, 2));
    assert_eq!(active.phrase_note_at(1200, None), (0, 2));
    // A phoneme before its note still uses the owning note's index.
    assert_eq!(active.phrase_note_at(1100, Some(2)), (0, 2));
    assert_eq!(active.phrase_note_at(1680, None), (1, 2));
}

#[test]
fn slew_speed_can_be_connected() {
    let mut graph = graph(
        vec![
            node(1, LFO, &[("rate", "1"), ("unit", "beat"), ("shape", "square")]),
            node(2, SLEW, &[("speed", "100")]),
            node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
            node(4, CONSTANT, &[("value", "0")]),
        ],
        vec![link(1, 2, VALUE), link(2, 3, VALUE), link(4, 2, "speed")],
    );
    let inputs = fixture(0);
    let ticks = [0, 240];

    assert_eq!(tenc(&graph, &inputs, &ticks), [1.0, 1.0]);
    graph.nodes[3].set("value", "10000");
    assert_eq!(tenc(&graph, &inputs, &ticks), [1.0, -1.0]);
}

#[test]
fn random_range_is_stable_and_bounded() {
    let mut graph = graph(
        vec![
            node(1, RANDOM_RANGE, &[("min", "10"), ("max", "-5"), ("seed", "42"), ("rate", "1"), ("unit", "beat")]),
            node(2, CURVE_OUTPUT, &[("abbr", "tenc")]),
        ],
        vec![link(1, 2, VALUE)],
    );
    let inputs = fixture(0);
    let ticks = [-480, 0, 1, 480, 960];

    let result = tenc(&graph, &inputs, &ticks);

    assert!(result.iter().all(|x| (-5.0..=10.0).contains(x)));
    assert_eq!(result[1], result[2]);
    assert_ne!(result[0], result[1]);
    assert_eq!(result, tenc(&graph, &inputs, &ticks));
    assert_eq!(result[3..], tenc(&graph, &inputs, &ticks[3..]));
    graph.nodes[0].set("seed", "43");
    assert_ne!(result[1], tenc(&graph, &inputs, &ticks)[1]);
    graph.nodes[0].set("rate", "0");
    let held = tenc(&graph, &inputs, &ticks);
    assert!(held.iter().all(|x| *x == held[0]));
    graph.nodes[0].set("min", "10");
    graph.nodes[0].set("max", "10");
    assert!(tenc(&graph, &inputs, &ticks).iter().all(|x| *x == 10.0));
}

#[test]
fn slew_respects_its_speed() {
    for easing in ["linear", "cubic"] {
        let mut graph = graph(
            vec![
                node(1, LFO, &[("rate", "0.25"), ("unit", "beat"), ("shape", "square")]),
                node(2, SLEW, &[("speed", "4"), ("easing", easing)]),
                node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
            ],
            vec![link(1, 2, VALUE), link(2, 3, VALUE)],
        );
        let inputs = fixture(0);
        let ticks: Vec<i32> = (0..401).map(|i| i * 10).collect();

        let result = tenc(&graph, &inputs, &ticks);

        for i in 1..ticks.len() {
            let dt = seconds_between(&inputs, ticks[i - 1], ticks[i]);
            assert!(((result[i] - result[i - 1]).abs() as f64) <= 4.0 * dt + 0.000001);
            assert!((-1.0..=1.0).contains(&result[i]));
        }
        assert!(result.contains(&-1.0));
        assert!(result.iter().any(|x| *x > -1.0 && *x < 1.0));
        assert_eq!(result, tenc(&graph, &inputs, &ticks));
        assert!(tenc(&graph, &inputs, &[]).is_empty());
        graph.nodes[1].set("speed", "0");
        assert!(tenc(&graph, &inputs, &ticks).iter().all(|x| *x == 1.0));
    }
}

#[test]
fn logic_uses_nonzero_as_true() {
    for (kind, a, b, expected) in [("and", "-2", "3", 1.0), ("and", "0", "3", 0.0), ("or", "0", "-3", 1.0), ("or", "0", "0", 0.0)] {
        let graph = graph(
            vec![node(1, kind, &[("a", a), ("b", b)]), node(2, CURVE_OUTPUT, &[("abbr", "tenc")])],
            vec![link(1, 2, VALUE)],
        );

        assert_eq!(tenc(&graph, &fixture(960), &[0, 10]), [expected, expected]);
    }
}

#[test]
fn compare_selects_branches() {
    let cases = [("less", 0.0), ("less_equal", 1.0), ("greater", 0.0), ("greater_equal", 1.0), ("equal", 1.0), ("not_equal", 0.0)];
    for (op, expected) in cases {
        let graph = graph(
            vec![
                node(1, COMPARE, &[("a", "2"), ("b", "2"), ("operator", op)]),
                node(2, IF_ELSE, &[("then", "60"), ("else", "-20")]),
                node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
                node(4, NOT, &[]),
                node(5, CURVE_OUTPUT, &[("abbr", "other")]),
            ],
            vec![link(1, 2, "condition"), link(2, 3, VALUE), link(1, 4, VALUE), link(4, 5, VALUE)],
        );

        let result = evaluate(&graph, &fixture(960), &[0]);

        assert_eq!(result["tenc"][0], if expected == 1.0 { 60.0 } else { -20.0 });
        assert_eq!(result["other"][0], 1.0 - expected);
    }
}

#[test]
fn lfo_shapes_follow_project_beats() {
    let cases = [
        ("sine", [0.0, 1.0, 0.0, -1.0]),
        ("triangle", [-1.0, 0.0, 1.0, 0.0]),
        ("square", [1.0, 1.0, -1.0, -1.0]),
        ("saw", [-1.0, -0.5, 0.0, 0.5]),
    ];
    for (shape, expected) in cases {
        let graph = graph(
            vec![
                node(1, LFO, &[("unit", "beat"), ("rate", "1"), ("shape", shape)]),
                node(2, CURVE_OUTPUT, &[("abbr", "tenc")]),
            ],
            vec![link(1, 2, VALUE)],
        );
        let inputs = fixture(0);
        let ticks = [0, 120, 240, 360];

        let result = tenc(&graph, &inputs, &ticks);

        assert_close(&result, &expected, 0.00001);
        assert_eq!(result[2..], tenc(&graph, &inputs, &ticks[2..]));
    }
}

#[test]
fn smoothing_uses_elapsed_time_and_has_no_shared_state() {
    let mut graph = graph(
        vec![
            node(1, LFO, &[("unit", "beat"), ("rate", "1"), ("shape", "square")]),
            node(2, SMOOTH, &[("attack_ms", "100"), ("release_ms", "200")]),
            node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
        ],
        vec![link(1, 2, VALUE), link(2, 3, VALUE)],
    );
    let inputs = fixture(0);
    let ticks = [0, 240, 480];

    let result = tenc(&graph, &inputs, &ticks);

    let dt = seconds_between(&inputs, 0, 240) * 1000.0;
    assert_eq!(result[0], 1.0);
    assert_close(&result[1..2], &[(-1.0 + 2.0 * (-dt / 200.0).exp()) as f32], 0.00001);
    assert_close(&result[2..3], &[(1.0 + (result[1] as f64 - 1.0) * (-dt / 100.0).exp()) as f32], 0.00001);
    assert_eq!(result, tenc(&graph, &inputs, &ticks));
    assert!(tenc(&graph, &inputs, &[]).is_empty());
    graph.nodes[1].set("attack_ms", "0");
    graph.nodes[1].set("release_ms", "0");
    assert_eq!(tenc(&graph, &inputs, &ticks), [1.0, -1.0, 1.0]);
}

#[test]
fn time_includes_part_position() {
    let graph = graph(
        vec![node(1, TIME, &[("unit", "beat")]), node(2, CURVE_OUTPUT, &[("abbr", "tenc")])],
        vec![link(1, 2, VALUE)],
    );

    assert_eq!(tenc(&graph, &fixture(480), &[0, 480]), [1.0, 2.0]);
}

#[test]
fn nodes_are_stored_as_flat_mappings() {
    let mut graph = graph(
        vec![
            node(1, CURVE_INPUT, &[("abbr", "pwr")]),
            node(2, MAP_RANGE, &[("in_min", "0"), ("in_max", "100"), ("out_min", "-20"), ("out_max", "20"), ("clamp", "true")]),
            node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
            // A node from a newer version, with a parameter that needs quoting.
            node(4, "future_node", &[("label", "a: b"), ("empty", "")]),
        ],
        vec![link(1, 2, VALUE), link(2, 3, VALUE)],
    );
    graph.nodes[0].x = 40.0;
    graph.nodes[0].y = 80.5;
    let to_yaml = |graph: &UExpressionGraph| {
        yaml_writer::to_string(&ExpressionGraphYaml(&serde_yaml::to_value(graph).unwrap())).unwrap()
    };

    let yaml = to_yaml(&graph);

    assert!(yaml.contains("{id: 1, type: curve_input, abbr: pwr, x: 40, y: 80.5}"), "{yaml}");
    assert!(yaml.contains("{id: 2, type: map_range, in_min: 0, in_max: 100, out_min: -20, out_max: 20, clamp: true, x: 0, y: 0}"));
    assert!(yaml.contains("{id: 4, type: future_node, label: \"a: b\", empty: \"\", x: 0, y: 0}"));
    assert!(yaml.contains("{from: 1, to: 2, to_port: value}"));
    let read: UExpressionGraph = serde_yaml::from_str(&yaml).unwrap();
    assert_eq!(yaml, to_yaml(&read));
    assert_eq!(read.nodes[3].get_string("label"), Some("a: b"));
    assert_eq!(read.nodes[3].get_string("empty"), Some(""));
    assert_eq!(read.nodes[0].y, 80.5);
}

#[test]
fn projects_keep_their_graphs() {
    let mut project = project_with(&graph(vec![node(1, CONSTANT, &[("value", "1")])], vec![]));
    project.tracks[0].expression_graph = Some("g".into());

    let yaml = ustx::to_yaml(&mut project).unwrap();
    let read = ustx::from_yaml(&yaml, "test.ustx").unwrap();

    let graphs = project_graphs(&read);
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].id, "g");
    assert_eq!(read.default_expression_graphs.as_ref().unwrap()[RENDERER], "g");
    assert_eq!(read.tracks[0].expression_graph.as_deref(), Some("g"));
    // A project without graphs doesn't mention them.
    assert!(!ustx::to_yaml(&mut UProject::default()).unwrap().contains("expression_graph"));
}

#[test]
fn saved_graphs_match_the_original_text() {
    let graphs = "expression_graphs:
- id: g
  name: G
  renderer: CLASSIC
  preferred_pitch_curve: pito
  nodes:
  - {id: 1, type: curve_input, abbr: dyn, x: 20, y: 40.5}
  - {id: 2, type: lfo, shape: sine, rate: 5, unit: hz, phase: 0, amplitude: 1E-05, offset: -0.25, x: 0, y: 0}
  - {id: 3, type: future_node, label: \"a: b\", seed: 007, x: -1.5, y: 0}
  - {id: 4, type: curve_output, abbr: tenc, x: 0, y: 0}
  links:
  - {from: 1, to: 4, to_port: value}
  - {from: 2, from_port: out, to: 3, to_port: value}
default_expression_graphs:
  CLASSIC: g
";
    let text = format!("name: p\nustx_version: \"0.10\"\n{graphs}");
    let mut project = ustx::from_yaml(&text, "p.ustx").unwrap();

    let saved = ustx::to_yaml(&mut project).unwrap();
    let mut state_saved = project.clone();
    ExpressionGraphState::capture(&project).apply_to(&mut state_saved);
    let resaved = ustx::to_yaml(&mut state_saved).unwrap();

    assert!(saved.contains(graphs), "{saved}");
    assert!(resaved.contains(graphs), "{resaved}");
}

#[test]
fn broken_graphs_do_not_compile() {
    let input = node(1, CURVE_INPUT, &[("abbr", "dyn")]);

    assert!(compile_error(&graph(vec![input.clone(), node(2, "future_node", &[])], vec![])).contains("unknown type"));
    assert!(compile_error(&graph(vec![input.clone(), node(2, ABS, &[])], vec![link(1, 2, "x")])).contains("no input"));
    assert!(compile_error(&graph(vec![input.clone()], vec![link(1, 9, VALUE)])).contains("missing node"));
    let two_links = graph(
        vec![input.clone(), node(2, CONSTANT, &[]), node(3, ABS, &[])],
        vec![link(1, 3, VALUE), link(2, 3, VALUE)],
    );
    assert!(compile_error(&two_links).contains("two links"));
    let two_outputs = graph(
        vec![input, node(2, CURVE_OUTPUT, &[("abbr", "tenc")]), node(3, CURVE_OUTPUT, &[("abbr", "tenc")])],
        vec![link(1, 2, VALUE), link(1, 3, VALUE)],
    );
    assert!(compile_error(&two_outputs).contains("Two outputs"));
    let cycle = graph(vec![node(1, ADD, &[]), node(2, ABS, &[])], vec![link(1, 2, VALUE), link(2, 1, "a")]);
    assert!(compile_error(&cycle).contains("cycle"));
}

#[test]
fn refuses_links_that_close_a_cycle() {
    let graph = graph(
        vec![node(1, ABS, &[]), node(2, ABS, &[]), node(3, ABS, &[])],
        vec![link(1, 2, VALUE), link(2, 3, VALUE)],
    );

    assert!(would_create_cycle(&graph, 3, 1));
    assert!(would_create_cycle(&graph, 2, 2));
    assert!(!would_create_cycle(&graph, 1, 3));
}

#[test]
fn pastes_copied_nodes_with_the_links_among_them() {
    let mut graph = graph(
        vec![node(1, ABS, &[]), node(2, ABS, &[]), node(3, ABS, &[])],
        vec![link(1, 2, VALUE), link(2, 3, VALUE)],
    );
    graph.nodes[1].x = 100.0;

    let copied = copy_nodes(&graph, &[2, 3]);
    // The link from node 1 stays behind: it isn't among the copied nodes.
    assert_eq!(copied.links.len(), 1);
    assert_eq!((copied.links[0].from, copied.links[0].to), (2, 3));

    assert_eq!(paste_nodes(&mut graph, &copied, 20.0, 30.0), [4, 5]);
    let pasted = graph.nodes.iter().find(|n| n.id == 4).unwrap();
    assert_eq!((pasted.x, pasted.y), (120.0, 30.0));
    assert!(graph.links.iter().any(|l| l.from == 4 && l.to == 5));
    assert_eq!(graph.links.len(), 3);
    // Pasting again doesn't reuse ids, and leaves the copy untouched.
    assert_eq!(paste_nodes(&mut graph, &copied, 0.0, 0.0), [6, 7]);
    assert_eq!(copied.nodes.iter().map(|n| n.id).collect::<Vec<_>>(), [2, 3]);
}

#[test]
fn maps_a_curve_to_another() {
    // tenc = dyn mapped from [-12, 0] dB to [0, 100], clamped.
    let graph = graph(
        vec![
            node(1, CURVE_INPUT, &[("abbr", "dyn")]),
            node(2, MAP_RANGE, &[("in_min", "-12"), ("in_max", "0"), ("out_min", "0"), ("out_max", "100"), ("clamp", "true")]),
            node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
        ],
        vec![link(1, 2, VALUE), link(2, 3, VALUE)],
    );

    let outputs = evaluate(&graph, &fixture(960), &[0, 480, 960, 1920, 3000]);

    assert_eq!(outputs.keys().collect::<Vec<_>>(), ["tenc"]);
    assert_eq!(outputs["tenc"], [50.0, 75.0, 100.0, 0.0, 100.0]);
}

#[test]
fn mix_blends_by_the_factor() {
    // 10 to 20 by dyn mapped to a factor: -12 dB gives 0, -6 dB gives 1 and 0 dB gives 2, held at 1.
    let graph = graph(
        vec![
            node(1, CURVE_INPUT, &[("abbr", "dyn")]),
            node(2, MAP_RANGE, &[("in_min", "-12"), ("in_max", "-6")]),
            node(3, MIX, &[("a", "10"), ("b", "20")]),
            node(4, CURVE_OUTPUT, &[("abbr", "tenc")]),
            node(5, MIX, &[("a", "10"), ("b", "20")]),
            node(6, CURVE_OUTPUT, &[("abbr", "genc")]),
        ],
        vec![link(1, 2, VALUE), link(2, 3, "factor"), link(3, 4, VALUE), link(5, 6, VALUE)],
    );

    let outputs = evaluate(&graph, &fixture(960), &[0, 960, 1920]);

    assert_eq!(outputs["tenc"], [20.0, 20.0, 10.0]);
    // Unlinked, the factor is halfway.
    assert_eq!(outputs["genc"], [15.0, 15.0, 15.0]);
}

#[test]
fn unconnected_ports_take_their_parameter() {
    let graph = graph(
        vec![
            node(1, CONSTANT, &[("value", "10")]),
            node(2, MULTIPLY, &[("b", "0.5")]),
            node(3, CURVE_OUTPUT, &[("abbr", "tenc")]),
            // Not connected to anything: not evaluated, doesn't drive gender.
            node(4, CURVE_OUTPUT, &[("abbr", "genc")]),
        ],
        vec![link(1, 2, "a"), link(2, 3, VALUE)],
    );

    let outputs = evaluate(&graph, &fixture(960), &[0, 5]);

    assert_eq!(outputs["tenc"], [5.0, 5.0]);
    assert!(!outputs.contains_key("genc"));
}

#[test]
fn time_nodes() {
    // Part at 960, 120 BPM. A 1 Hz sine is at its peak a quarter second (240 ticks) after a whole second.
    let graph = graph(
        vec![
            node(1, LFO, &[("rate", "1")]),
            node(2, CURVE_OUTPUT, &[("abbr", "a")]),
            node(3, LFO, &[("rate", "0.25"), ("unit", "beat"), ("amplitude", "2")]),
            node(4, CURVE_OUTPUT, &[("abbr", "b")]),
            node(5, NOTE_POSITION, &[]),
            node(6, CURVE_OUTPUT, &[("abbr", "c")]),
            node(7, NOTE_ENVELOPE, &[("attack_ms", "100"), ("release_ms", "50")]),
            node(8, CURVE_OUTPUT, &[("abbr", "d")]),
        ],
        vec![link(1, 2, VALUE), link(3, 4, VALUE), link(5, 6, VALUE), link(7, 8, VALUE)],
    );

    let outputs = evaluate(&graph, &fixture(960), &[0, 240, 360, 1100]);

    let tau = 2.0 * std::f64::consts::PI;
    // Absolute ticks 960, 1200, 1320, 2060: 1, 1.25, 1.375 and 2.1458 s.
    assert_close(&outputs["a"], &[0.0, 1.0, (tau * 1.375).sin() as f32, (tau * 2.14583333).sin() as f32], 1e-4);
    // A quarter cycle per beat: beats 2, 2.5, 2.75 at the first three ticks.
    assert_close(&outputs["b"][..3], &[0.0, 2.0 * (tau * 0.625).sin() as f32, 2.0 * (tau * 0.6875).sin() as f32], 1e-4);
    assert_eq!(outputs["c"], [0.0, 0.5, 0.75, 0.0]);
    // 240 ticks is 250 ms into a 500 ms note, past the attack and before the release.
    assert_eq!(outputs["d"], [0.0, 1.0, 1.0, 0.0]);
}

#[test]
fn tracks_use_their_renderers_default_or_their_override() {
    let g = graph(vec![node(1, CONSTANT, &[])], vec![]);
    let mut other = graph(vec![node(1, CONSTANT, &[])], vec![]);
    other.id = "other".into();
    let mut project = project_with(&g);
    project.expression_graphs = Some(graphs_to_value(&[g.clone(), other.clone()]));
    let effective_id = |project: &UProject| effective_graph(project, &project.tracks[0]).map(|g| g.id);

    assert_eq!(effective_id(&project).as_deref(), Some("g"));
    project.tracks[0].expression_graph = Some("other".into());
    assert_eq!(effective_id(&project).as_deref(), Some("other"));
    // Made for another renderer: not used.
    other.renderer = Some("OTHER".into());
    project.expression_graphs = Some(graphs_to_value(&[g, other]));
    assert_eq!(effective_id(&project), None);
    project.tracks[0].expression_graph = None;
    project.tracks[0].renderer_settings.renderer = Some("OTHER".into());
    assert_eq!(effective_id(&project), None);
}

#[test]
fn worldline_variants_use_worldline_r_graphs() {
    let mut g = graph(vec![node(1, CONSTANT, &[])], vec![]);
    g.renderer = Some("WORLDLINE-R".into());
    let mut project = project_with(&g);
    project.default_expression_graphs = Some(IndexMap::from([("WORLDLINE-R".to_string(), "g".to_string())]));

    for renderer in ["WORLDLINE-R", "WORLDLINE-R1.1", "WORLDLINE-R2"] {
        project.tracks[0].renderer_settings.renderer = Some(renderer.into());
        assert_eq!(effective_graph(&project, &project.tracks[0]).map(|g| g.id).as_deref(), Some("g"));
    }
    project.tracks[0].renderer_settings.renderer = Some("CLASSIC".into());
    assert!(effective_graph(&project, &project.tracks[0]).is_none());
    assert_eq!(expression_graph_slot("DIFFSINGER"), "DIFFSINGER");
}

#[test]
fn phoneme_values_drive_curves() {
    let graph = graph(
        vec![
            node(1, PHONEME_INPUT, &[("abbr", "vol")]),
            node(2, CURVE_OUTPUT, &[("abbr", "a")]),
            node(3, PHONEME_INPUT, &[("abbr", "vol"), ("interpolation", "linear")]),
            node(4, CURVE_OUTPUT, &[("abbr", "b")]),
            // Options expressions read as nothing.
            node(5, PHONEME_INPUT, &[("abbr", "grw")]),
            node(6, CURVE_OUTPUT, &[("abbr", "c")]),
        ],
        vec![link(1, 2, VALUE), link(3, 4, VALUE), link(5, 6, VALUE)],
    );

    let outputs = evaluate(&graph, &fixture(960), &[-100, 0, 240, 480, 840, 2000]);

    assert_eq!(outputs["a"], [80.0, 80.0, 80.0, 100.0, 100.0, 100.0]);
    assert_eq!(outputs["b"], [80.0, 80.0, 90.0, 100.0, 100.0, 100.0]);
    assert!(outputs["c"].iter().all(|v| *v == 0.0));
}

#[test]
fn interpolates_between_anchors() {
    let values = HashMap::from([("x".to_string(), vec![0.0, 50.0, 60.0, 100.0, 100.0])]);
    let anchors = PhonemeAnchors::new(vec![0, 100, 100, 300, 400], values);

    // Each phoneme's own value, even where two share a position.
    assert_eq!(anchors.at(Some("x"), 1), 50.0);
    assert_eq!(anchors.at(Some("x"), 2), 60.0);
    for mode in [AnchorInterpolation::Step, AnchorInterpolation::Linear, AnchorInterpolation::Cubic] {
        // Through the anchors (the last of a shared position), flat beyond the ends.
        let sampled: Vec<f32> = [-50, 0, 100, 300, 400, 500].iter().map(|&t| anchors.sample(Some("x"), t, mode)).collect();
        assert_eq!(sampled, [0.0, 0.0, 60.0, 100.0, 100.0, 100.0]);
    }
    assert_eq!(anchors.sample(Some("x"), 50, AnchorInterpolation::Step), 0.0);
    assert_eq!(anchors.sample(Some("x"), 50, AnchorInterpolation::Linear), 30.0);
    assert_eq!(anchors.sample(Some("x"), 200, AnchorInterpolation::Linear), 80.0);
    // Cubic stays between its neighbours and never goes back down.
    let cubic: Vec<f32> = (0..401).map(|t| anchors.sample(Some("x"), t, AnchorInterpolation::Cubic)).collect();
    assert!(cubic.iter().all(|v| (0.0..=100.0).contains(v)));
    assert!(cubic.windows(2).all(|p| p[1] >= p[0] - 1e-4));
    assert_eq!(anchors.sample(Some("y"), 50, AnchorInterpolation::Linear), 0.0);
}

#[test]
fn phrase_pitch_is_linear_between_grid_points_and_held_beyond() {
    let pitch = PhrasePitch::new(-10, 5, vec![6000.0, 6010.0, 6030.0], vec![], vec![], vec![]);

    let sampled: Vec<f32> = [-20, -10, -8, -5, -3, 2].iter().map(|&t| pitch.sample(PitchSource::PitchBend, t)).collect();

    assert_eq!(sampled, [6000.0, 6000.0, 6004.0, 6010.0, 6018.0, 6030.0]);
    assert_eq!(pitch.sample(PitchSource::Vibrato, 0), 0.0);
}

#[test]
fn per_phoneme_outputs_cannot_read_pitch() {
    let reads_pitch = graph(
        vec![node(1, PITCH_INPUT, &[]), node(2, PHONEME_OUTPUT, &[("abbr", "vol")])],
        vec![link(1, 2, VALUE)],
    );
    assert!(compile_error(&reads_pitch).contains("can't read pitch"));

    let unknown_source = graph(vec![node(1, PITCH_INPUT, &[("source", "nowhere")])], vec![]);
    assert!(compile_error(&unknown_source).contains("unknown pitch source"));
}

#[test]
fn masked_curve_node_falls_back_and_masks() {
    // Pitch = the override where drawn, else the notes; and the mask into the custom curve.
    let graph = graph(
        vec![
            node(1, PITCH_INPUT, &[("source", "notes")]),
            node(2, MASKED_CURVE_INPUT, &[("abbr", "pito")]),
            node(3, PITCH_OUTPUT, &[]),
            node(4, CURVE_OUTPUT, &[("abbr", "cstm")]),
        ],
        vec![link(1, 2, "fallback"), link_from(2, VALUE, 3, VALUE), link_from(2, "mask", 4, VALUE)],
    );
    let mut pito = UMaskedCurve::new("pito");
    pito.set(0, 5000.0, 20, 5100.0);
    let inputs = fixture(960).with_masked_curves(HashMap::from([("pito".to_string(), pito.runs)]));
    let notes = PhrasePitch::new(-20, 5, vec![], vec![], vec![], vec![6010.0; 10]);
    let context = GraphContext::new(&inputs).with_pitch(&notes);
    let program = ExpressionGraphProgram::compile(&graph).unwrap();
    let ticks = [-10, 0, 5, 20, 25];

    let pitch = program.evaluate_pitch(&context, &ticks).unwrap();
    let mask = program.evaluate(&context, &ticks).shift_remove("cstm").unwrap();

    assert_eq!(pitch, [6010.0, 5000.0, 5025.0, 5100.0, 6010.0]);
    assert_eq!(mask, [0.0, 1.0, 1.0, 1.0, 0.0]);
}

#[test]
fn links_name_the_output_they_leave() {
    let nodes = vec![node(1, MASKED_CURVE_INPUT, &[("abbr", "pito")]), node(2, CURVE_OUTPUT, &[("abbr", "tenc")])];

    assert!(compile_error(&graph(nodes.clone(), vec![link_from(1, "nowhere", 2, VALUE)])).contains("no output"));
    // An unnamed port is the first output.
    assert!(ExpressionGraphProgram::compile(&graph(nodes.clone(), vec![link(1, 2, VALUE)])).is_ok());

    let mut g = graph(nodes, vec![]);
    assert!(try_link(&mut g, 1, 2, VALUE, Some("mask")));
    assert_eq!(g.links[0].from_port.as_deref(), Some("mask"));
    assert!(!try_link(&mut g, 1, 2, VALUE, Some("nowhere")));
    // A node with one output needs no name for it.
    let mut g = graph(vec![node(1, CONSTANT, &[]), node(2, CURVE_OUTPUT, &[("abbr", "tenc")])], vec![]);
    assert!(try_link(&mut g, 1, 2, VALUE, None));
    assert_eq!(g.links[0].from_port, None);
}

#[test]
fn graphs_can_prefer_the_pitch_override() {
    let mut g = graph(vec![node(1, CONSTANT, &[])], vec![]);
    assert!(!prefers_pitch_override(&project_with(&g), &project_with(&g).tracks[0]));

    g.preferred_pitch_curve = Some("pito".into());
    let project = project_with(&g);
    assert!(prefers_pitch_override(&project, &project.tracks[0]));
    let yaml = yaml_writer::to_string(&ExpressionGraphYaml(&serde_yaml::to_value(&g).unwrap())).unwrap();
    assert!(yaml.contains("preferred_pitch_curve: pito"));

    // A graph that doesn't run prefers nothing.
    g.nodes.push(node(1, ABS, &[]));
    let project = project_with(&g);
    assert!(!prefers_pitch_override(&project, &project.tracks[0]));
}

#[test]
fn default_graphs_add_up_todays_pitch_until_overridden() {
    let graph = create_default("g", "G", RENDERER, false);
    assert_eq!(graph.preferred_pitch_curve.as_deref(), Some("pito"));
    let curves = vec![curve(abbr::PITD, &[(0, 10), (100, 10)], 0)];
    let defaults = HashMap::from([(abbr::PITD.to_string(), 0)]);
    let mut pito = UMaskedCurve::new("pito");
    pito.set(50, 5000.0, 50, 5000.0);
    let inputs = GraphInputs::new(UProject::default().time_axis, 0, 480, curves, defaults, vec![])
        .with_masked_curves(HashMap::from([("pito".to_string(), pito.runs)]));
    let pitch = PhrasePitch::new(0, 5, vec![6000.0; 21], vec![3.0; 21], vec![1.0; 21], vec![6000.0; 21]);
    let program = ExpressionGraphProgram::compile(&graph).unwrap();

    let pitches = program.evaluate_pitch(&GraphContext::new(&inputs).with_pitch(&pitch), &[0, 50, 100]).unwrap();

    assert_eq!(pitches, [6014.0, 5000.0, 6014.0]);
}

#[test]
fn default_graphs_for_pitch_renderers_use_the_rendered_pitch() {
    let graph = create_default("g", "G", RENDERER, true);
    let curves = vec![curve(abbr::PITD, &[(0, 10), (100, 10)], 0)];
    let defaults = HashMap::from([(abbr::PITD.to_string(), 0)]);
    let mut rpit = UMaskedCurve::new("rpit");
    rpit.set(0, 6500.0, 20, 6500.0);
    let inputs = GraphInputs::new(UProject::default().time_axis, 0, 480, curves, defaults, vec![])
        .with_masked_curves(HashMap::from([("rpit".to_string(), rpit.runs)]));
    let pitch = PhrasePitch::new(0, 5, vec![], vec![], vec![], vec![6200.0; 21]);
    let program = ExpressionGraphProgram::compile(&graph).unwrap();

    let pitches = program.evaluate_pitch(&GraphContext::new(&inputs).with_pitch(&pitch), &[0, 50]).unwrap();

    assert_eq!(pitches, [6510.0, 6210.0]);
}

#[test]
fn library_edits_are_undoable() {
    let mut project = project_with(&graph(vec![node(1, CONSTANT, &[])], vec![]));
    project.tracks[0].expression_graph = Some("g".into());
    let mut draft = Draft::new(&project);
    draft.find("g").unwrap().nodes[0].x = 50.0;
    // Moving nodes changes no render.
    assert!(SetExpressionGraphsCommand::new(&project, draft.to_state()).is_layout_only());

    draft.remove("g");
    let mut remove = SetExpressionGraphsCommand::new(&project, draft.to_state());
    assert!(!remove.is_layout_only());
    remove.execute(&mut project);
    assert!(project.expression_graphs.is_none());
    assert!(project.default_expression_graphs.is_none());
    assert!(project.tracks[0].expression_graph.is_none());
    remove.unexecute(&mut project);
    let graphs = project_graphs(&project);
    assert_eq!(graphs.len(), 1);
    assert_eq!(graphs[0].id, "g");
    assert_eq!(project.default_expression_graphs.as_ref().unwrap()[RENDERER], "g");
    assert_eq!(project.tracks[0].expression_graph.as_deref(), Some("g"));
    assert_eq!(graphs[0].nodes[0].x, 0.0);

    let mut ids = Draft::new(&project);
    ids.graphs.push(UExpressionGraph { id: "my_graph".into(), ..Default::default() });
    assert_eq!(ids.new_id("My graph!"), "my_graph_2");
}

#[test]
fn edits_run_as_one_undo_step() {
    let mut doc = DocManager::new();
    *doc.project_mut() = project_with(&graph(vec![node(1, CONSTANT, &[])], vec![]));

    apply_edit(&mut doc, |draft| draft.remove("g"));
    assert!(doc.project().expression_graphs.is_none());
    doc.undo();

    assert_eq!(project_graphs(doc.project())[0].id, "g");
}

const CUSTOM: &str = "brx";

fn breath() -> UExpressionDescriptor {
    UExpressionDescriptor::numerical("breathiness", CUSTOM, 0.0, 100.0, 0.0)
}

// Reads the custom curve and drives DYN.
fn file_graph() -> UExpressionGraph {
    let mut graph = UExpressionGraph {
        id: "mine".into(),
        name: Some("Mine".into()),
        renderer: Some("CLASSIC".into()),
        ..Default::default()
    };
    add_node(&mut graph, CURVE_INPUT, 0.0, 0.0).set("abbr", CUSTOM);
    add_node(&mut graph, CURVE_OUTPUT, 200.0, 0.0).set("abbr", abbr::DYN);
    try_link(&mut graph, 1, 2, VALUE, None);
    graph
}

fn source_project() -> UProject {
    let mut project = ustx::create();
    project.register_expression(breath());
    project.expression_graphs = Some(graphs_to_value(&[file_graph()]));
    project
}

fn temp_path() -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("ou-expression-graph-{}-{n}.ougraph", std::process::id()))
}

#[test]
fn exports_the_expressions_the_graph_uses() {
    let file = ExpressionGraphFile::create(&source_project(), &file_graph());

    assert_eq!(file.expressions.iter().map(|e| e.abbr.as_str()).collect::<Vec<_>>(), [CUSTOM, abbr::DYN]);
    assert_eq!(file.expressions[0].max, 100.0);
}

#[test]
fn round_trips_through_a_file() {
    let path = temp_path();

    ExpressionGraphFile::create(&source_project(), &file_graph()).save(&path).unwrap();
    let loaded = ExpressionGraphFile::load(&path);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();

    let loaded = loaded.unwrap();
    let graph = loaded.graph.unwrap();
    assert_eq!(graph.id, "mine");
    assert_eq!(graph.nodes[0].get_string("abbr"), Some(CUSTOM));
    assert_eq!(graph.links.len(), 1);
    assert_eq!(loaded.expressions.iter().map(|e| e.abbr.as_str()).collect::<Vec<_>>(), [CUSTOM, abbr::DYN]);
    assert_eq!(text.contains("\r\n"), cfg!(windows));
    assert!(text.replace("\r\n", "\n").starts_with(
        "format: openutau_expression_graph\nversion: 1\ngraph:\n  id: mine\n  name: Mine\n  renderer: CLASSIC\n  nodes:\n  - {id: 1, type: curve_input, abbr: brx, x: 0, y: 0}\n  - {id: 2, type: curve_output, abbr: dyn, x: 200, y: 0}\n  links:\n  - {from: 1, to: 2, to_port: value}\nexpressions:\n- name: breathiness\n"
    ), "{text}");
}

#[test]
fn refuses_other_files() {
    let path = temp_path();

    std::fs::write(&path, "name: New Project\nustx_version: 0.9\n").unwrap();
    let project = ExpressionGraphFile::load(&path);
    std::fs::write(&path, "{ not: [valid").unwrap();
    let broken = ExpressionGraphFile::load(&path);
    std::fs::write(&path, "format: openutau_expression_graph\nversion: 2\ngraph: {id: g}\n").unwrap();
    let newer = ExpressionGraphFile::load(&path);
    std::fs::remove_file(&path).unwrap();

    assert!(matches!(project, Err(GraphFileError::Invalid { .. })));
    assert!(matches!(broken, Err(GraphFileError::Invalid { .. })));
    assert!(matches!(newer, Err(GraphFileError::Newer { version: 2, .. })));
}

#[test]
fn import_adds_missing_expressions_and_keeps_the_projects_own() {
    let file = ExpressionGraphFile::create(&source_project(), &file_graph());
    let mut doc = DocManager::new();
    let mut target = ustx::create();
    // The target defines DYN differently and already has a graph with the same id as its Classic default.
    target.expressions.get_mut(abbr::DYN).unwrap().max = 50.0;
    target.expression_graphs = Some(graphs_to_value(&[file_graph()]));
    target.default_expression_graphs = Some(IndexMap::from([("CLASSIC".to_string(), "mine".to_string())]));
    *doc.project_mut() = target;

    let result = file.import_into(&mut doc);

    let project = doc.project();
    assert_eq!(result.added_expressions, [CUSTOM]);
    assert_eq!(result.conflicting_expressions, [abbr::DYN]);
    assert_eq!(project.expressions[CUSTOM].max, 100.0);
    assert_eq!(project.expressions[abbr::DYN].max, 50.0);
    assert_ne!(result.graph_id, "mine");
    let ids: Vec<String> = project_graphs(project).into_iter().map(|g| g.id).collect();
    assert_eq!(ids, ["mine".to_string(), result.graph_id.clone()]);
    // The existing default stays.
    assert_eq!(project.default_expression_graphs.as_ref().unwrap()["CLASSIC"], "mine");
    // Both edits undo as one step.
    doc.undo();
    assert!(!doc.project().expressions.contains_key(CUSTOM));
    assert_eq!(project_graphs(doc.project()).len(), 1);
}

#[test]
fn import_becomes_the_default_when_the_renderer_has_none() {
    let file = ExpressionGraphFile::create(&source_project(), &file_graph());
    let mut doc = DocManager::new();
    let mut target = ustx::create();
    target.register_expression(breath());
    *doc.project_mut() = target;

    let result = file.import_into(&mut doc);

    assert!(result.added_expressions.is_empty());
    assert!(result.conflicting_expressions.is_empty());
    assert_eq!(result.graph_id, "mine");
    assert_eq!(doc.project().default_expression_graphs.as_ref().unwrap()["CLASSIC"], "mine");
}

#[test]
fn templates_keep_graphs_and_defaults() {
    let mut project = source_project();
    project.default_expression_graphs = Some(IndexMap::from([("CLASSIC".to_string(), "mine".to_string())]));
    project.tracks[0].expression_graph = Some("mine".into());

    let template = project.clone_as_template();

    assert_eq!(project_graphs(&template).into_iter().map(|g| g.id).collect::<Vec<_>>(), ["mine"]);
    assert_eq!(template.default_expression_graphs.as_ref().unwrap()["CLASSIC"], "mine");
    assert!(template.expressions.contains_key(CUSTOM));
    // The template's track is new, so it has no override.
    assert!(template.tracks[0].expression_graph.is_none());
}

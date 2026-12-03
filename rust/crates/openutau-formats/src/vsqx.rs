//! `Format/VSQx.cs`: VOCALOID 3 and 4 projects.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{
    abbr, MissingSinger, UCurve, UExpression, UExpressionDescriptor, UPart, UProject, UTempo, UTimeSignature, UTrack, UVoicePart,
    CURVE_INTERVAL,
};
use roxmltree::Node;

use openutau_classic::text::{decode, parse_double, parse_int};

pub const VSQ3_NAMESPACE: &str = "http://www.yamaha.co.jp/vocaloid/schema/vsq3/";
pub const VSQ4_NAMESPACE: &str = "http://www.yamaha.co.jp/vocaloid/schema/vsq4/";

/// Element lookup in the file's schema version, whose element names differ.
struct Names {
    is_v3: bool,
    ns: &'static str,
}

impl Names {
    fn pick(&self, v3: &'static str, v4: &'static str) -> &'static str {
        if self.is_v3 {
            v3
        } else {
            v4
        }
    }

    fn children<'a, 'input>(&self, node: Node<'a, 'input>, name: &'static str) -> impl Iterator<Item = Node<'a, 'input>> {
        let ns = self.ns;
        node.children().filter(move |c| c.is_element() && c.tag_name().name() == name && c.tag_name().namespace() == Some(ns))
    }

    fn child<'a, 'input>(&self, node: Node<'a, 'input>, name: &'static str) -> Result<Node<'a, 'input>> {
        self.children(node, name).next().ok_or_else(|| anyhow!("Missing element {name}"))
    }

    fn text(&self, node: Node, name: &'static str) -> Result<String> {
        Ok(inner_text(self.child(node, name)?))
    }

    fn int(&self, node: Node, name: &'static str) -> Result<i32> {
        let text = self.text(node, name)?;
        parse_int(&text).ok_or_else(|| anyhow!("Invalid {name}: {text}"))
    }
}

fn inner_text(node: Node) -> String {
    node.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect()
}

/// `XmlNode[name]`: the first child element with that name, in any namespace.
fn indexed_int(node: Node, name: &str) -> Result<i32> {
    let child = node
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
        .ok_or_else(|| anyhow!("Missing element {name}"))?;
    let text = inner_text(child);
    parse_int(&text).ok_or_else(|| anyhow!("Invalid {name}: {text}"))
}

fn curve_index(project: &UProject, part: &mut UVoicePart, abbr: &str) -> Option<usize> {
    if let Some(index) = part.curves.iter().position(|c| c.abbr == abbr) {
        return Some(index);
    }
    project.expressions.get(abbr)?;
    part.curves.push(UCurve::new(abbr));
    Some(part.curves.len() - 1)
}

fn set_curve(project: &UProject, part: &mut UVoicePart, abbr: &str, x: i32, y: i32, last_x: i32, last_y: i32) {
    let default_value = project.expressions.get(abbr).map(|d| d.default_value as i32).unwrap_or(0);
    if let Some(index) = curve_index(project, part, abbr) {
        part.curves[index].set(x, y, last_x, last_y, default_value);
    }
}

pub fn load(file: &Path) -> Result<UProject> {
    let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
    let text = decode(&bytes, encoding_rs::UTF_8);
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(&text, options)?;
    let root = document.root_element();
    let names = match (root.tag_name().name(), root.tag_name().namespace()) {
        ("vsq3", Some(VSQ3_NAMESPACE)) => Names { is_v3: true, ns: VSQ3_NAMESPACE },
        ("vsq4", Some(VSQ4_NAMESPACE)) => Names { is_v3: false, ns: VSQ4_NAMESPACE },
        _ => bail!("Unrecognizable VSQx file format."),
    };
    let n = &names;

    let mut project = UProject::default();
    add_default_expressions(&mut project);
    project.register_expression(UExpressionDescriptor::numerical("opening", "ope", 0.0, 100.0, 100.0));

    let master = n.child(root, "masterTrack")?;
    project.time_signatures.clear();
    for node in n.children(master, "timeSig") {
        project.time_signatures.push(UTimeSignature::new(
            indexed_int(node, n.pick("posMes", "m"))?,
            indexed_int(node, n.pick("nume", "nu"))?,
            indexed_int(node, n.pick("denomi", "de"))?,
        ));
    }
    project.time_signatures.sort_by_key(|t| t.bar_position);
    project.time_signatures.first_mut().ok_or_else(|| anyhow!("No time signature"))?.bar_position = 0;

    project.tempos.clear();
    for node in n.children(master, "tempo") {
        let position = indexed_int(node, n.pick("posTick", "t"))?;
        let bpm_name = n.pick("bpm", "v");
        let bpm_node = node.children().find(|c| c.is_element() && c.tag_name().name() == bpm_name).ok_or_else(|| anyhow!("Missing {bpm_name}"))?;
        let bpm = parse_double(&inner_text(bpm_node)).ok_or_else(|| anyhow!("Invalid tempo"))? / 100.0;
        project.tempos.push(UTempo::new(position, bpm));
    }
    project.tempos.sort_by_key(|t| t.position);
    project.tempos.first_mut().ok_or_else(|| anyhow!("No tempo"))?.position = 0;

    let resolution = n.int(master, "resolution")?;
    if resolution != project.resolution() {
        log::error!("Unexpected resolution {resolution}");
    }
    project.file_path = file.to_string_lossy().into_owned();
    project.name = n.text(master, "seqName")?;
    project.comment = n.text(master, "comment")?;

    let pre_measure = n.int(master, "preMeasure")?;
    let first_sig = project.time_signatures[0];
    let part_pos_tick_shift = -pre_measure * project.resolution() * first_sig.beat_per_bar * 4 / first_sig.beat_unit;

    for track_node in n.children(root, "vsTrack") {
        let mut track = UTrack::new_for(&project.tracks);
        track.set_singer(Some(MissingSinger::create("")));
        // The track keeps the file's number, which later renumbering does not apply to its parts.
        let track_no = usize::try_from(n.int(track_node, n.pick("vsTrackNo", "tNo"))?).context("Invalid track number")?;
        track.track_no = track_no;
        project.tracks.push(track);

        for part_node in n.children(track_node, n.pick("musicalPart", "vsPart")) {
            let mut part = UVoicePart {
                name: n.text(part_node, n.pick("partName", "name"))?,
                comment: n.text(part_node, "comment")?,
                position: n.int(part_node, n.pick("posTick", "t"))? + part_pos_tick_shift,
                duration: n.int(part_node, "playTime")?,
                track_no,
                ..Default::default()
            };
            read_controls(&project, &mut part, part_node, n)?;
            read_notes(&project, &mut part, part_node, n)?;
            project.parts.push(UPart::Voice(part));
        }
    }

    crate::after_load(&mut project);
    crate::validate(&mut project);
    Ok(project)
}

fn read_controls(project: &UProject, part: &mut UVoicePart, part_node: Node, n: &Names) -> Result<()> {
    let mut pit_list = Vec::new();
    let mut pbs_list = Vec::new();
    let mut last: Option<(i32, i32)> = None;
    for control in n.children(part_node, n.pick("mCtrl", "cc")) {
        let t = n.int(control, n.pick("posTick", "t"))?;
        let value_node = n.child(control, n.pick("attr", "v"))?;
        // D: DYN in [0, 128), default 64. S: PBS in [0, 24], default 2.
        // P: PIT in [-8192, 8192), default 0; full scale bends by PBS semitones.
        let kind = value_node.attribute("id").ok_or_else(|| anyhow!("Missing control id"))?;
        let text = inner_text(value_node);
        let v = parse_int(&text).ok_or_else(|| anyhow!("Invalid control value {text}"))?;
        match kind {
            "DYN" | "D" => {
                let centered = v - 64;
                let dyn_value = if centered < 0 { centered as f64 / 64.0 * 240.0 } else { centered as f64 / 63.0 * 120.0 } as i32;
                let (last_t, last_v) = last.unwrap_or((t, 0));
                set_curve(project, part, abbr::DYN, t, dyn_value, last_t, last_v);
                last = Some((t, dyn_value));
            }
            "PBS" | "S" => pbs_list.push((t, v)),
            "PIT" | "P" => pit_list.push((t, v)),
            _ => {}
        }
    }
    if let Some((last_t, last_v)) = last {
        set_curve(project, part, abbr::DYN, part.duration, last_v, last_t, 0);
    }

    const PBS_DEFAULT: i32 = 2;
    pbs_list.sort_by_key(|p| p.0);
    pit_list.sort_by_key(|p| p.0);
    let mut last: Option<(i32, i32)> = None;
    for &(t, raw) in &pit_list {
        let v = if raw < 0 { raw as f32 / 8192.0 } else { raw as f32 / 8191.0 };
        let semitone = pbs_list.iter().rev().find(|p| p.0 <= t).map(|p| p.1).unwrap_or(PBS_DEFAULT);
        let mut pit = ((v * semitone as f32 * 100.0) as f64).round_ties_even() as i32;
        if pit.abs() > 1200 {
            pit = pit.signum() * 1200;
        }
        match last {
            Some((last_t, last_v)) if t > 0 => {
                // Holds the previous value until just before this point, like VSQx does.
                set_curve(project, part, abbr::PITD, t - CURVE_INTERVAL, last_v, last_t, 0);
                set_curve(project, part, abbr::PITD, t, pit, t - CURVE_INTERVAL, 0);
            }
            _ => {
                let last_t = last.map(|l| l.0).unwrap_or(t);
                set_curve(project, part, abbr::PITD, t, pit, last_t, 0);
            }
        }
        last = Some((t, pit));
    }
    if let Some((last_t, last_v)) = last {
        set_curve(project, part, abbr::PITD, part.duration, last_v, last_t, 0);
    }
    Ok(())
}

fn read_notes(project: &UProject, part: &mut UVoicePart, part_node: Node, n: &Names) -> Result<()> {
    for note_node in n.children(part_node, "note") {
        let mut note = project.create_note();
        note.position = n.int(note_node, n.pick("posTick", "t"))?;
        note.duration = n.int(note_node, n.pick("durTick", "dur"))?;
        note.tone = n.int(note_node, n.pick("noteNum", "n"))?;
        note.lyric = n.text(note_node, n.pick("lyric", "y"))?;
        if note.lyric == "-" {
            note.lyric = "+~".into();
        }
        let velocity = n.int(note_node, n.pick("velocity", "v"))?;
        note.phoneme_expressions.push(UExpression { index: Some(0), abbr: abbr::VEL.into(), value: (velocity * 100 / 64) as f32 });
        if let Ok(style) = n.child(note_node, n.pick("noteStyle", "nStyle")) {
            for attr in n.children(style, n.pick("attr", "v")) {
                let text = inner_text(attr);
                let value = || parse_int(&text).ok_or_else(|| anyhow!("Invalid note style value {text}"));
                match attr.attribute("id") {
                    Some("accent") => {
                        note.phoneme_expressions.push(UExpression { index: Some(0), abbr: abbr::ATK.into(), value: (value()? * 2) as f32 });
                    }
                    // VOCALOID 4 decays by 50 by default, which OpenUtau treats as no decay;
                    // its 100 roughly matches OpenUtau's 50.
                    Some("decay") => {
                        note.phoneme_expressions.push(UExpression { index: Some(0), abbr: abbr::DEC.into(), value: (value()? - 50).max(0) as f32 });
                    }
                    _ => {}
                }
            }
        }
        part.insert_note(note);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VSQ4: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<vsq4 xmlns="http://www.yamaha.co.jp/vocaloid/schema/vsq4/">
  <masterTrack>
    <seqName><![CDATA[Song]]></seqName>
    <comment><![CDATA[c]]></comment>
    <resolution>480</resolution>
    <preMeasure>1</preMeasure>
    <timeSig><m>0</m><nu>4</nu><de>4</de></timeSig>
    <tempo><t>0</t><v>12000</v></tempo>
    <tempo><t>1920</t><v>9000</v></tempo>
  </masterTrack>
  <vsTrack>
    <tNo>0</tNo>
    <name><![CDATA[Track]]></name>
    <vsPart>
      <t>1920</t>
      <playTime>1920</playTime>
      <name><![CDATA[Part]]></name>
      <comment><![CDATA[]]></comment>
      <cc><t>0</t><v id="D">127</v></cc>
      <cc><t>0</t><v id="P">8191</v></cc>
      <note><t>0</t><dur>480</dur><n>60</n><v>64</v><y><![CDATA[la]]></y><p><![CDATA[l a]]></p>
        <nStyle><v id="accent">50</v><v id="decay">80</v></nStyle></note>
      <note><t>480</t><dur>480</dur><n>62</n><v>32</v><y><![CDATA[-]]></y><p><![CDATA[a]]></p></note>
    </vsPart>
  </vsTrack>
</vsq4>"#;

    #[test]
    fn vsq4_notes_tempos_and_curves_are_imported() {
        let path = std::env::temp_dir().join(format!("openutau-formats-{}.vsqx", std::process::id()));
        std::fs::write(&path, VSQ4).unwrap();

        let result = load(&path);
        std::fs::remove_file(&path).unwrap();
        let project = result.unwrap();

        assert_eq!(project.name, "Song");
        assert_eq!(project.tempos, vec![UTempo::new(0, 120.0), UTempo::new(1920, 90.0)]);
        let part = project.parts[0].as_voice().unwrap();
        assert_eq!(part.position, 0);
        assert_eq!(part.track_no, 0);
        let lyrics: Vec<&str> = part.notes.iter().map(|n| n.lyric.as_str()).collect();
        assert_eq!(lyrics, vec!["la", "+~"]);
        let exps: Vec<(&str, f32)> = part.notes[0].phoneme_expressions.iter().map(|e| (e.abbr.as_str(), e.value)).collect();
        assert_eq!(exps, vec![(abbr::VEL, 100.0), (abbr::ATK, 100.0), (abbr::DEC, 30.0)]);
        assert_eq!(part.notes[1].phoneme_expressions[0].value, 50.0);
        assert_eq!(part.curve(abbr::DYN).unwrap().sample(0, 0), 120);
        assert_eq!(part.curve(abbr::PITD).unwrap().sample(0, 0), 200);
        assert_eq!(project.tracks.len(), 2);
    }
}

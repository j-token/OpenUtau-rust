use std::collections::BTreeSet;
use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::{abbr, MissingSinger, SingerRef, UCurve, UExpressionDescriptor, UMixFx};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct URenderSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resampler: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wavtool: Option<String>,
}

/// Expression descriptors as seen by one track: the project's, overridden by the
/// track's own and by the singer-derived voice color options.
#[derive(Clone, Debug, Default)]
pub struct ExpressionTable {
    pub project: IndexMap<String, UExpressionDescriptor>,
    pub track: Vec<UExpressionDescriptor>,
    pub voice_color: Option<UExpressionDescriptor>,
    pub voice_color2: Option<UExpressionDescriptor>,
}

impl ExpressionTable {
    pub fn get(&self, abbr: &str) -> Option<&UExpressionDescriptor> {
        if abbr == abbr::CLR {
            if let Some(d) = &self.voice_color {
                return Some(d);
            }
        } else if abbr == abbr::CLRY {
            if let Some(d) = &self.voice_color2 {
                return Some(d);
            }
        }
        self.track.iter().find(|d| d.abbr == abbr).or_else(|| self.project.get(abbr))
    }

    /// The project's expressions with the track's own replacing theirs, as resampler flags are ordered.
    pub fn descriptors_in_flag_order(&self) -> impl Iterator<Item = &UExpressionDescriptor> {
        self.project
            .values()
            .filter(|d| !self.track.iter().any(|t| t.abbr == d.abbr))
            .chain(self.track.iter())
    }

    pub fn all_abbrs(&self) -> Vec<String> {
        self.project.keys().cloned().collect()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UTrack {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub singer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phonemizer: Option<String>,
    pub renderer_settings: URenderSettings,
    pub track_name: String,
    pub track_color: String,
    pub mute: bool,
    pub solo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mix_fx: Option<UMixFx>,
    pub volume: f64,
    pub pan: f64,
    pub track_expressions: Vec<UExpressionDescriptor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression_graph: Option<String>,
    pub voice_color_names: Vec<String>,

    #[serde(skip)]
    pub singer_ref: Option<SingerRef>,
    /// Id of the phonemizer factory in use.
    #[serde(skip)]
    pub phonemizer_id: String,
    #[serde(skip)]
    pub phonemizer_tag: String,
    #[serde(skip)]
    pub track_no: usize,
    #[serde(skip)]
    pub muted: bool,
    #[serde(skip)]
    pub voice_color_exp: Option<UExpressionDescriptor>,
    #[serde(skip)]
    pub voice_color2_exp: Option<UExpressionDescriptor>,
    #[serde(skip)]
    pub exp_table: Arc<ExpressionTable>,
    /// Whether `URenderSettings.Validate` has given the track its runtime renderer. A new
    /// project is loaded without validation, so its tracks show no renderer until then.
    #[serde(skip)]
    pub render_settings_validated: bool,
}

impl std::fmt::Debug for UTrack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UTrack").field("track_name", &self.track_name).field("singer", &self.singer).finish()
    }
}

pub const DEFAULT_PHONEMIZER_ID: &str = "OpenUtau.Core.DefaultPhonemizer";

impl Default for UTrack {
    fn default() -> Self {
        UTrack {
            singer: None,
            phonemizer: None,
            renderer_settings: URenderSettings::default(),
            track_name: "New Track".into(),
            track_color: "Blue".into(),
            mute: false,
            solo: false,
            mix_fx: None,
            volume: 0.0,
            pan: 0.0,
            track_expressions: Vec::new(),
            expression_graph: None,
            voice_color_names: vec![String::new()],
            singer_ref: None,
            phonemizer_id: DEFAULT_PHONEMIZER_ID.into(),
            phonemizer_tag: String::new(),
            track_no: 0,
            muted: false,
            voice_color_exp: None,
            voice_color2_exp: None,
            exp_table: Arc::new(ExpressionTable::default()),
            render_settings_validated: false,
        }
    }
}

impl UTrack {
    pub fn named(track_name: &str) -> Self {
        UTrack { track_name: track_name.into(), ..Default::default() }
    }

    /// A new track named after the highest "TrackN" so far.
    pub fn new_for(tracks: &[UTrack]) -> Self {
        let mut track_count = tracks
            .iter()
            .map(|t| t.track_name.replace("Track", "").parse::<i32>().unwrap_or(0))
            .max()
            .unwrap_or(0);
        if tracks.len() as i32 > track_count {
            track_count = tracks.len() as i32;
        }
        UTrack::named(&format!("Track{}", track_count + 1))
    }

    pub fn singer_found(&self) -> bool {
        self.singer_ref.as_ref().is_some_and(|s| s.found())
    }

    pub fn singer_loaded(&self) -> bool {
        self.singer_ref.as_ref().is_some_and(|s| s.found() && s.loaded())
    }

    pub fn set_singer(&mut self, singer: Option<SingerRef>) {
        if !super::singer::same_singer(self.singer_ref.as_ref(), singer.as_ref()) {
            self.voice_color_exp = None;
            self.voice_color2_exp = None;
        }
        self.singer_ref = singer;
    }

    pub fn try_get_exp_descriptor<'a>(
        &'a self,
        project_expressions: &'a IndexMap<String, UExpressionDescriptor>,
        abbr: &str,
    ) -> Option<&'a UExpressionDescriptor> {
        if abbr == abbr::CLR {
            if let Some(d) = &self.voice_color_exp {
                return Some(d);
            }
        } else if abbr == abbr::CLRY {
            if let Some(d) = &self.voice_color2_exp {
                return Some(d);
            }
        }
        self.track_expressions.iter().find(|d| d.abbr == abbr).or_else(|| project_expressions.get(abbr))
    }

    pub fn rebuild_exp_table(&mut self, project_expressions: &IndexMap<String, UExpressionDescriptor>) {
        self.exp_table = Arc::new(ExpressionTable {
            project: project_expressions.clone(),
            track: self.track_expressions.clone(),
            voice_color: self.voice_color_exp.clone(),
            voice_color2: self.voice_color2_exp.clone(),
        });
    }

    /// Whether a part curve looks like a vocal mode imported from another editor.
    pub fn is_imported_vocal_mode_curve(&self, curve: &UCurve, renderer_supports: impl Fn(&UExpressionDescriptor) -> bool) -> bool {
        let Some(descriptor) = self.exp_table.get(&curve.abbr) else {
            return false;
        };
        let lower = curve.abbr.to_lowercase();
        if curve.abbr.len() > 2 && lower.starts_with("cl") && curve.abbr[2..].chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        if renderer_supports(descriptor) {
            return false;
        }
        ![
            abbr::DYN,
            abbr::PITD,
            abbr::TENC,
            abbr::BREC,
            abbr::GENC,
            abbr::VOIC,
            abbr::SHFC,
            abbr::CLR,
            abbr::CLRY,
            abbr::XSY,
            abbr::GRWC,
            "opec",
        ]
        .contains(&curve.abbr.as_str())
    }

    /// Builds voice color options from the singer's subbanks, as `UTrack.Validate` does.
    pub fn update_voice_colors(&mut self, project_expressions: &IndexMap<String, UExpressionDescriptor>) {
        let colors: Option<Vec<String>> = self.singer_ref.as_ref().filter(|s| s.found() && s.loaded()).map(|s| {
            let set: BTreeSet<String> = s.subbanks().iter().map(|sb| sb.color.clone()).collect();
            set.into_iter().collect()
        });
        let make = |base: &UExpressionDescriptor, colors: &[String]| {
            let mut d = base.clone();
            d.options = Some(colors.to_vec());
            d.max = colors.len() as f32 - 1.0;
            let clamped = d.custom_default_value().clamp(d.min, d.max);
            d.set_custom_default_value(clamped);
            d
        };
        if let Some(colors) = colors.filter(|c| !c.is_empty()) {
            if self.voice_color_exp.is_none() {
                if let Some(base) = project_expressions.get(abbr::CLR) {
                    self.voice_color_exp = Some(make(base, &colors));
                }
            }
            if self.voice_color2_exp.is_none() {
                if let Some(base) = project_expressions.get(abbr::CLRY) {
                    self.voice_color2_exp = Some(make(base, &colors));
                }
            }
        }
    }

    /// Returns `(discrepancy, old_colors, new_colors)`.
    pub fn validate_voice_color(&mut self) -> (bool, Vec<String>, Vec<String>) {
        let old_colors = self.voice_color_names.clone();
        let mut new_colors = Vec::new();
        let mut discrepancy = false;
        if let Some(exp) = self.voice_color_exp.as_ref().filter(|_| self.singer_found()) {
            let options = exp.option_list().to_vec();
            if !options.is_empty() {
                new_colors = options.clone();
                if self.voice_color_names.len() > 1 && self.voice_color_names != options {
                    discrepancy = true;
                }
                self.voice_color_names = options;
            }
        }
        (discrepancy, old_colors, new_colors)
    }

    pub fn on_singer_refreshed(&mut self, still_installed: impl Fn(&str) -> bool) {
        if let Some(singer) = &self.singer_ref {
            if singer.loaded() && !still_installed(&singer.id()) {
                self.singer_ref = Some(MissingSinger::create(&singer.name()));
            }
        }
        self.voice_color_exp = None;
        self.voice_color2_exp = None;
    }

    pub fn before_save(&mut self) {
        self.singer = self.singer_ref.as_ref().map(|s| s.id());
        self.phonemizer = Some(self.phonemizer_id.clone());
        self.voice_color_names = match &self.voice_color_exp {
            Some(exp) if self.singer_found() && !exp.option_list().is_empty() => exp.option_list().to_vec(),
            _ => vec![String::new()],
        };
    }
}

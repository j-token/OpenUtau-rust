pub mod curve;
pub mod expression;
pub mod masked_curve;
pub mod mix_fx;
pub mod note;
pub mod part;
pub mod phoneme;
pub mod project;
pub mod singer;
pub mod track;

pub use curve::{CurveSelection, UCurve, CURVE_INTERVAL};
pub use expression::{UExpression, UExpressionDescriptor, UExpressionType};
pub use masked_curve::{UMaskedCurve, UMaskedRun};
pub use mix_fx::UMixFx;
pub use note::{NoteId, PitchPoint, PitchPointShape, UNote, UPitch, UVibrato};
pub use part::{PartId, PhonemizerPhoneme, PhonemizerResponse, UPart, UVoicePart, UWavePart};
pub use phoneme::{UEnvelope, UPhoneme, UPhonemeOverride};
pub use project::{default_exp_selectors as default_exp_selectors_vec, set_render_settings_validator, validate_render_settings, NoHooks, UProject, UTempo, UTimeSignature, ValidateHooks, ValidateOptions, RESOLUTION};
pub use singer::{localized_name, MissingSinger, OtoFrq, Singer, SingerRef, TextEncoding, UOto, USingerType, USubbank};
pub use track::{ExpressionTable, URenderSettings, UTrack};

/// Expression abbreviations defined by the ustx format.
pub mod abbr {
    pub const DYN: &str = "dyn";
    pub const PITD: &str = "pitd";
    pub const CLR: &str = "clr";
    pub const ENG: &str = "eng";
    pub const VEL: &str = "vel";
    pub const VOL: &str = "vol";
    pub const ATK: &str = "atk";
    pub const DEC: &str = "dec";
    pub const GEN: &str = "gen";
    pub const GENC: &str = "genc";
    pub const BRE: &str = "bre";
    pub const BREC: &str = "brec";
    pub const LPF: &str = "lpf";
    pub const NORM: &str = "norm";
    pub const MOD: &str = "mod";
    pub const MODP: &str = "mod+";
    pub const ALT: &str = "alt";
    pub const DIR: &str = "dir";
    pub const SHFT: &str = "shft";
    pub const SHFC: &str = "shfc";
    pub const TENC: &str = "tenc";
    pub const VOIC: &str = "voic";
    pub const CLRY: &str = "clry";
    pub const XSY: &str = "xsy";
    pub const GRWC: &str = "grwc";
    pub const RPIT: &str = "rpit";
    pub const PITO: &str = "pito";

    pub const REQUIRED: [&str; 8] = [DYN, PITD, CLR, ENG, VEL, VOL, ATK, DEC];
}

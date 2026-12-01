//! `KoreanCVPhonemizer`, configured by `kocv.yaml` in the plugin folder or the singer folder.

use std::path::Path;
use std::sync::Arc;

use openutau_core::api::{Note, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, USingerType};
use serde_yaml::Value;

use super::korean_cbnn::{FIRST_CONSONANTS, LAST_CONSONANTS};
use crate::base::korean::{
    base_korean_process, contains_key, end_sound_after, find_in_oto, find_in_oto_or_none, lookup,
    null_reference_error, result1, result2_at, result3_at, separate, variate, BaseKorean, KoreanInput,
    KoreanPhonemizer, KoreanProcess, Neighbours, Syllable, HARD_BATCHIMS,
};
use crate::util::to_upper_invariant;
use crate::yaml_util;

const KOCV_TEMPLATE: &[u8] = include_bytes!("../../../../../OpenUtau.Plugin.Builtin/Data/kocv.template.yaml");
const SETTING_FILE: &str = "kocv.yaml";

const MIDDLE_VOWELS: [(&str, [&str; 3]); 22] = [
    ("ㅏ", ["a", "", "a"]),
    ("ㅐ", ["e", "", "e"]),
    ("ㅑ", ["ya", "y", "a"]),
    ("ㅒ", ["ye", "y", "e"]),
    ("ㅓ", ["eo", "", "eo"]),
    ("ㅔ", ["e", "", "e"]),
    ("ㅕ", ["yeo", "y", "eo"]),
    ("ㅖ", ["ye", "y", "e"]),
    ("ㅗ", ["o", "", "o"]),
    ("ㅘ", ["wa", "w", "a"]),
    ("ㅙ", ["we", "w", "e"]),
    ("ㅚ", ["we", "w", "e"]),
    ("ㅛ", ["yo", "y", "o"]),
    ("ㅜ", ["u", "", "u"]),
    ("ㅝ", ["weo", "w", "eo"]),
    ("ㅞ", ["we", "w", "e"]),
    ("ㅟ", ["wi", "w", "i"]),
    ("ㅠ", ["yu", "y", "u"]),
    ("ㅡ", ["eu", "", "eu"]),
    ("ㅢ", ["eui", "eu", "i"]),
    ("ㅣ", ["i", "", "i"]),
    ("null", ["", "", ""]),
];

#[derive(Clone, Default)]
struct Settings {
    use_rentan: bool,
    eui_fallback: Option<String>,
    use_ax_batchim_phoneme: bool,
    use_ax_batchim_phoneme_only: bool,
    use_capital_batchim: bool,
    use_capital_batchim_only: bool,
    attach_empty_phoneme_after_batchims: bool,
    use_batchim_c: bool,
    use_batchim_c_only: bool,
}

#[derive(Clone)]
struct BatchimConnection {
    if_prev_batchim_is: Option<String>,
    if_current_consonant: Option<String>,
    use_current_consonant_phoneme_as: Option<String>,
}

/// `KoreanCVSetting`; members YamlDotNet leaves null stay `None` and fail where C# dereferences them.
#[derive(Clone)]
struct KoreanCvSetting {
    settings: Option<Settings>,
    batchim_connections: Option<Vec<BatchimConnection>>,
}

/// A YamlDotNet `bool` member: absent is false, anything but a boolean fails the whole document.
fn yaml_bool(value: &Value, key: &str) -> anyhow::Result<bool> {
    match yaml_util::get(value, key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(other) => match yaml_util::scalar(other).as_deref() {
            Some("true" | "True" | "TRUE") => Ok(true),
            Some("false" | "False" | "FALSE") => Ok(false),
            _ => anyhow::bail!("'{key}' is not a boolean"),
        },
    }
}

/// `Yaml.DefaultDeserializer.Deserialize<KoreanCVSetting>`: `None` for an empty document.
fn parse_setting(text: &str) -> anyhow::Result<Option<KoreanCvSetting>> {
    let root = yaml_util::parse(text)?;
    if root.is_null() {
        return Ok(None);
    }
    let settings = match yaml_util::get(&root, "settings") {
        None | Some(Value::Null) => None,
        Some(s) => Some(Settings {
            use_rentan: yaml_bool(s, "use_rentan")?,
            eui_fallback: yaml_util::get_str(s, "eui_fallback"),
            use_ax_batchim_phoneme: yaml_bool(s, "use_ax_batchim_phoneme")?,
            use_ax_batchim_phoneme_only: yaml_bool(s, "use_ax_batchim_phoneme_only")?,
            use_capital_batchim: yaml_bool(s, "use_capital_batchim")?,
            use_capital_batchim_only: yaml_bool(s, "use_capital_batchim_only")?,
            attach_empty_phoneme_after_batchims: yaml_bool(s, "attach_empty_phoneme_after_batchims")?,
            use_batchim_c: yaml_bool(s, "use_batchim_c")?,
            use_batchim_c_only: yaml_bool(s, "use_batchim_c_only")?,
        }),
    };
    let batchim_connections = match yaml_util::get(&root, "batchim_connections") {
        None | Some(Value::Null) => None,
        Some(connections) => Some(
            connections
                .as_sequence()
                .ok_or_else(|| anyhow::anyhow!("'batchim_connections' is not a list"))?
                .iter()
                .map(|c| BatchimConnection {
                    if_prev_batchim_is: yaml_util::get_str(c, "if_prev_batchim_is"),
                    if_current_consonant: yaml_util::get_str(c, "if_current_consonant"),
                    use_current_consonant_phoneme_as: yaml_util::get_str(c, "use_current_consonant_phoneme_as"),
                })
                .collect(),
        ),
    };
    Ok(Some(KoreanCvSetting { settings, batchim_connections }))
}

fn read_setting(path: &Path) -> anyhow::Result<Option<KoreanCvSetting>> {
    parse_setting(&String::from_utf8_lossy(&std::fs::read(path)?))
}

fn write_template(plugin_dir: &Path, path: &Path) {
    if let Err(e) = std::fs::create_dir_all(plugin_dir).and_then(|_| std::fs::write(path, KOCV_TEMPLATE)) {
        log::error!("[KO CV] Failed to write {}: {e}", path.display());
    }
}

#[derive(Default)]
pub struct KoreanCv {
    singer: Option<SingerRef>,
    setting: Option<KoreanCvSetting>,
    /// `SetSinger` loads the settings in C#; the plugin folder is only known once a context arrives.
    needs_setting_load: bool,
}

pub type KoreanCvPhonemizer = KoreanPhonemizer<KoreanCv>;

impl KoreanCv {
    fn load_setting_if_needed(&mut self, ctx: &PhonemizerContext) {
        if !std::mem::take(&mut self.needs_setting_load) {
            return;
        }
        let plugin_dir = &ctx.plugin_dir;
        if !plugin_dir.as_os_str().is_empty() {
            let path = plugin_dir.join(SETTING_FILE);
            // A freshly written template is not read until the next load, as in C#.
            if !path.exists() {
                write_template(plugin_dir, &path);
            } else {
                match read_setting(&path) {
                    Ok(setting) => self.setting = setting,
                    Err(e) => {
                        log::error!("[KO CV] Failed to load {}: {e:#}. Regenerating kocv.yaml in Plugin Directory...", path.display());
                        write_template(plugin_dir, &path);
                    }
                }
            }
        }

        let Some(singer) = self.singer.clone().filter(|s| s.found() && s.loaded()) else {
            return;
        };
        let location = Path::new(&singer.location()).to_path_buf();
        let file = location.join(SETTING_FILE);
        if file.exists() {
            match read_setting(&file) {
                Ok(setting) => self.setting = setting,
                Err(e) => log::error!("[KO CV] Failed to load {}: {e:#}. Use Default Settings in Plugin Directory.", file.display()),
            }
        }
        let legacy_file = location.join("ko-CV.ini");
        if legacy_file.exists() {
            if let Err(e) = std::fs::remove_file(&legacy_file) {
                log::error!(
                    "[KO CV] Failed to delete {}: {e}. ko-CV.ini is not used anymore, please remove it from your singer path manually.",
                    legacy_file.display()
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn convert_for_cv(
    setting: Option<&KoreanCvSetting>,
    singer: &SingerRef,
    notes: &[Note],
    prev_lyric: Syllable,
    this_lyric: Syllable,
    next_lyric: Syllable,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
    let note = &notes[0];
    let find = |phoneme: &str| find_in_oto(singer, phoneme, note, ctx);
    let exists = |phoneme: &str| find_in_oto_or_none(singer, phoneme, note, ctx).is_some();
    let Some(setting) = setting else {
        return Ok(result1(find(&note.lyric)));
    };

    let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
    let needs_front_cv = prev_lyric[0] == "null"
        || prev_lyric[1] == "null"
        || (prev_lyric[2] != "null" && HARD_BATCHIMS.contains(&prev_lyric[2]) && prev_lyric[2] != "ㅁ");
    let is_relaxed_vc = next_lyric[0] == "null" || next_lyric[1] == "null";

    let first_consonant = lookup(&FIRST_CONSONANTS, this_lyric[0])?;
    let this_vowel = lookup(&MIDDLE_VOWELS, this_lyric[1])?;
    let (mut vowel_head, mut vowel_tail) = (this_vowel[1], this_vowel[2]);
    // `use_shi_phoneme` compares a vowel jamo with ㅅ, so it never applies; reading it still needs settings.
    let settings = setting.settings.as_ref().ok_or_else(null_reference_error)?;

    let mut cv = format!("{first_consonant}{vowel_head}{vowel_tail}");
    if !exists(&cv) {
        if this_lyric[1] == "ㅢ" {
            let fallback = settings.eui_fallback.as_deref().ok_or_else(|| anyhow::anyhow!("Value cannot be null. (Parameter 'key')"))?;
            let vowel = if contains_key(&MIDDLE_VOWELS, fallback) { lookup(&MIDDLE_VOWELS, fallback)? } else { lookup(&MIDDLE_VOWELS, "ㅔ")? };
            vowel_head = vowel[1];
            vowel_tail = vowel[2];
        }
        cv = format!("{first_consonant}{vowel_head}{vowel_tail}");
    }
    let connections = setting.batchim_connections.as_ref().ok_or_else(null_reference_error)?;
    let matching_connection = connections.iter().find(|c| {
        c.if_prev_batchim_is.as_deref() == Some(prev_lyric[2]) && c.if_current_consonant.as_deref() == Some(this_lyric[0])
    });
    if let Some(connection) = matching_connection {
        let connected_cv =
            format!("{}{vowel_head}{vowel_tail}", connection.use_current_consonant_phoneme_as.as_deref().unwrap_or(""));
        if exists(&connected_cv) {
            cv = connected_cv;
        }
    }

    let front_cv = if settings.use_rentan {
        [format!("- {cv}"), format!("-{cv}")].into_iter().find(|c| exists(c)).unwrap_or_else(|| cv.clone())
    } else {
        cv.clone()
    };
    let first = if needs_front_cv { find(&front_cv) } else { find(&cv) };

    if this_lyric[2] == " " {
        return Ok(result1(first));
    }

    // Priority, for example: "a n", "an", "a N" or "aN", "n" or "N".
    let last = lookup(&LAST_CONSONANTS, this_lyric[2])?[0];
    let last_upper = to_upper_invariant(last);
    let prefer_if_exists = |current: String, candidate: String| if exists(&candidate) { candidate } else { current };
    let mut batchim = format!("{vowel_tail} {last}");
    if settings.use_ax_batchim_phoneme {
        if settings.use_ax_batchim_phoneme_only {
            batchim = prefer_if_exists(batchim, format!("{vowel_tail}{last}"));
        }
        if !exists(&batchim) {
            batchim = prefer_if_exists(batchim, format!("{vowel_tail}{last}"));
        }
    }
    if settings.use_capital_batchim {
        let candidate = if settings.use_capital_batchim_only {
            format!("{vowel_tail} {last_upper}")
        } else {
            format!("{vowel_tail}{last_upper}")
        };
        batchim = prefer_if_exists(batchim, candidate);
    }
    if settings.use_batchim_c && settings.use_batchim_c_only {
        if !settings.use_capital_batchim {
            batchim = prefer_if_exists(batchim, last.to_string());
        } else if settings.use_capital_batchim_only || exists(last) {
            batchim = prefer_if_exists(batchim, last_upper.clone());
        }
    }
    let batchim = find(&batchim);

    if is_relaxed_vc {
        return Ok(result2_at(first, batchim, total_duration, 120, 8));
    }
    let half = (total_duration / 2).max(120);
    let is_sonorant_batchim = this_lyric[2] == "ㅁ" || !HARD_BATCHIMS.contains(&this_lyric[2]);
    if !is_sonorant_batchim {
        return Ok(result2_at(first, batchim, total_duration, half, 3));
    }
    if settings.attach_empty_phoneme_after_batchims {
        return Ok(result3_at([first, batchim, String::new()], total_duration, half, 3, 5));
    }
    let divider = if needs_front_cv { 2 } else { 3 };
    Ok(result2_at(first, batchim, total_duration, half, divider))
}

impl BaseKorean for KoreanCv {
    fn singer(&self) -> &Option<SingerRef> {
        &self.singer
    }

    fn convert_phonemes(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        neighbours: Neighbours,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let [prev_lyric, this_lyric, next_lyric] =
            variate(neighbours.prev.flatten(), &notes[0].lyric, neighbours.next.flatten())?;
        convert_for_cv(self.setting.as_ref(), singer, notes, prev_lyric, this_lyric, next_lyric, ctx)
    }

    fn generate_end_sound(
        &mut self,
        singer: &SingerRef,
        notes: &[Note],
        prev_neighbour: Option<&Note>,
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let Some(prev_neighbour) = prev_neighbour else {
            return Ok(result1(find_in_oto(singer, &note.lyric, note, ctx)));
        };
        let prev_lyric = separate(&prev_neighbour.lyric)?;
        let sound = if prev_lyric[2] == " " { prev_lyric[1] } else { prev_lyric[2] };

        let prev_vowel = if prev_lyric[1] == "ㅢ" {
            let eui_exists = find_in_oto_or_none(singer, "eui", note, ctx).is_some();
            if eui_exists {
                lookup(&MIDDLE_VOWELS, "ㅢ")?[2]
            } else {
                let settings = self.setting.as_ref().and_then(|s| s.settings.as_ref()).ok_or_else(null_reference_error)?;
                let fallback = settings.eui_fallback.as_deref().ok_or_else(|| anyhow::anyhow!("Value cannot be null. (Parameter 'key')"))?;
                let key = if contains_key(&MIDDLE_VOWELS, fallback) { fallback } else { "ㅔ" };
                lookup(&MIDDLE_VOWELS, key)?[2]
            }
        } else if contains_key(&MIDDLE_VOWELS, sound) {
            lookup(&MIDDLE_VOWELS, sound)?[2]
        } else {
            lookup(&LAST_CONSONANTS, sound)?[0]
        };
        Ok(end_sound_after(singer, note, prev_vowel, ctx))
    }
}

impl KoreanProcess for KoreanCv {
    const ROMANIZES_LYRICS: bool = false;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        let same = match (&self.singer, &singer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.singer = singer;
        self.needs_setting_load = self.singer.as_ref().is_some_and(|s| s.singer_type() == USingerType::Classic);
    }

    fn set_up(&mut self, ctx: &PhonemizerContext) {
        self.load_setting_if_needed(ctx);
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        self.load_setting_if_needed(ctx);
        base_korean_process(self, input, ctx)
    }
}

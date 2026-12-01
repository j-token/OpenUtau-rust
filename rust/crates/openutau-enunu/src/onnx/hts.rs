//! HTS full-context labels of notes and phonemes, as utaupy.hts writes them
//! (<https://github.com/oatsu-gh/utaupy/blob/master/utaupy/hts.py>).
//!
//! HTS labels write b instead of #, and "xx" means null.

const KEYS_IN_OCTAVE: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];

const NAME_IN_OCTAVE: [(&str, i32); 17] = [
    ("C", 0),
    ("C#", 1),
    ("Db", 1),
    ("D", 2),
    ("D#", 3),
    ("Eb", 3),
    ("E", 4),
    ("F", 5),
    ("F#", 6),
    ("Gb", 6),
    ("G", 7),
    ("G#", 8),
    ("Ab", 8),
    ("A", 9),
    ("A#", 10),
    ("Bb", 10),
    ("B", 11),
];

const P_FORMAT: &str = "{0}@{1}^{2}-{3}+{4}={5}_{6}%{7}^{8}_{9}~{10}-{11}!{12}[{13}${14}]{15}";
const A_FORMAT: &str = "/A:{0}-{1}-{2}@{3}~{4}";
const B_FORMAT: &str = "/B:{0}_{1}_{2}@{3}|{4}";
const C_FORMAT: &str = "/C:{0}+{1}+{2}@{3}&{4}";
const D_FORMAT: &str = "/D:{0}!{1}#{2}${3}%{4}|{5}&{6};{7}-{8}";
const E_FORMAT: &str = "/E:{0}]{1}^{2}={3}~{4}!{5}@{6}#{7}+{8}]{9}${10}|{11}[{12}&{13}]{14}={15}^{16}~{17}#{18}_{19};{20}${21}&{22}%{23}[{24}|{25}]{26}-{27}^{28}+{29}~{30}={31}@{32}${33}!{34}%{35}#{36}|{37}|{38}-{39}&{40}&{41}+{42}[{43};{44}]{45};{46}~{47}~{48}^{49}^{50}@{51}[{52}#{53}={54}!{55}~{56}+{57}!{58}^{59}";
const F_FORMAT: &str = "/F:{0}#{1}#{2}-{3}${4}${5}+{6}%{7};{8}";
const TAIL: &str = "/G:xx_xx/H:xx_xx/I:xx_xx/J:xx~xx@1";

/// .NET `String.Format` with numbered items only.
fn format_indexed(template: &str, values: &[String]) -> String {
    let mut result = String::with_capacity(template.len() * 2);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let end = start + rest[start..].find('}').expect("templates close every item");
        let index: usize = rest[start + 1..end].parse().expect("templates number every item");
        result.push_str(&values[index]);
        rest = &rest[end + 1..];
    }
    result.push_str(rest);
    result
}

fn xx(count: usize) -> Vec<String> {
    vec!["xx".to_string(); count]
}

pub fn tone_name(note_num: i32) -> String {
    if note_num < 0 {
        return String::new();
    }
    format!("{}{}", KEYS_IN_OCTAVE[(note_num % 12) as usize], note_num / 12 - 1)
}

/// The tone of a name like "C4" or "Db3", -1 if it is not one.
pub fn name_to_tone(name: &str) -> i32 {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 2 {
        return -1;
    }
    let key_length = if chars[1] == '#' || chars[1] == 'b' { 2 } else { 1 };
    let key: String = chars[..key_length].iter().collect();
    let octave: String = chars[key_length..].iter().collect();
    let Ok(octave) = octave.parse::<i32>() else {
        return -1;
    };
    let Some(&(_, in_octave)) = NAME_IN_OCTAVE.iter().find(|(k, _)| *k == key) else {
        return -1;
    };
    12 * (octave + 1) + in_octave
}

/// "p" for positive or zero and "m" for negative.
pub fn write_int(value: i32) -> String {
    format!("{}{}", if value >= 0 { "p" } else { "m" }, value.unsigned_abs())
}

#[derive(Clone, Debug)]
pub struct HtsNote {
    pub start_ms: i32,
    pub end_ms: i32,
    pub position_ticks: i32,
    pub duration_ticks: i32,
    /// Index of this note in the sentence.
    pub index: i32,
    pub index_backwards: i32,
    pub sentence_dur_ms: i32,
    pub tone: i32,
    pub symbols: Vec<String>,
    pub prev: Option<usize>,
    pub next: Option<usize>,
}

impl HtsNote {
    pub fn new(symbols: Vec<String>, tone: i32, start_ms: i32, end_ms: i32, position_ticks: i32, duration_ticks: i32) -> Self {
        HtsNote {
            start_ms,
            end_ms,
            position_ticks,
            duration_ticks,
            index: 0,
            index_backwards: 0,
            sentence_dur_ms: 0,
            tone,
            symbols,
            prev: None,
            next: None,
        }
    }

    fn duration_ms(&self) -> i32 {
        self.end_ms - self.start_ms
    }

    fn start_ms_backwards(&self) -> i32 {
        self.sentence_dur_ms - self.start_ms
    }

    fn b(&self) -> Vec<String> {
        vec![self.symbols.len().to_string(), "1".into(), "1".into(), "xx".into(), "xx".into()]
    }

    fn e(&self, notes: &[HtsNote]) -> Vec<String> {
        let mut result = xx(60);
        result[0] = tone_name(self.tone);
        result[5] = "1".into();
        result[6] = ((self.duration_ms() + 5) / 10).to_string();
        result[7] = ((self.duration_ticks + 10) / 20).to_string();
        result[17] = if self.index <= 0 { "xx".into() } else { self.index.to_string() };
        result[18] = if self.index_backwards <= 0 { "xx".into() } else { self.index_backwards.to_string() };
        result[19] = ((self.start_ms + 50) / 100).to_string();
        result[20] = ((self.start_ms_backwards() + 50) / 100).to_string();
        let neighbour_tone = |neighbour: Option<usize>| neighbour.map(|n| notes[n].tone).filter(|&tone| tone > 0);
        if self.tone > 0 {
            result[56] = neighbour_tone(self.prev).map_or("p0".into(), |tone| write_int(tone - self.tone));
            result[57] = neighbour_tone(self.next).map_or("p0".into(), |tone| write_int(tone - self.tone));
        } else {
            result[56] = "p0".into();
            result[57] = "p0".into();
        }
        result
    }

    fn neighbour_b(notes: &[HtsNote], neighbour: Option<usize>) -> Vec<String> {
        neighbour.map_or_else(|| xx(5), |n| notes[n].b())
    }

    fn neighbour_e(notes: &[HtsNote], neighbour: Option<usize>) -> Vec<String> {
        neighbour.map_or_else(|| xx(60), |n| notes[n].e(notes))
    }
}

#[derive(Clone, Debug)]
pub struct HtsPhoneme {
    pub symbol: String,
    /// Index of the parent note.
    pub note: usize,
    /// v: vowel, c: consonant, p: pause, s: silence, b: break.
    pub kind: String,
    /// Number of phonemes before this one in the note, plus 1.
    pub position: i32,
    /// Number of phonemes after this one in the note, plus 1.
    pub position_backward: i32,
    /// Distances to the vowels of the note; -1 means null.
    pub distance_from_previous_vowel: i32,
    pub distance_to_next_vowel: i32,
}

impl HtsPhoneme {
    pub fn new(symbol: &str, note: usize) -> Self {
        HtsPhoneme {
            symbol: symbol.into(),
            note,
            kind: "xx".into(),
            position: 1,
            position_backward: 1,
            distance_from_previous_vowel: -1,
            distance_to_next_vowel: -1,
        }
    }
}

/// The label line of `phonemes[i]`. Phonemes link to the ones beside them in the list, notes to
/// their `prev` and `next`.
pub fn dump(phonemes: &[HtsPhoneme], i: usize, notes: &[HtsNote]) -> String {
    let phoneme = &phonemes[i];
    let note = &notes[phoneme.note];
    let symbol_at = |offset: isize| -> String {
        i.checked_add_signed(offset).and_then(|j| phonemes.get(j)).map_or("xx".into(), |p| p.symbol.clone())
    };
    let mut p = xx(16);
    p[0] = phoneme.kind.clone();
    p[1] = symbol_at(-2);
    p[2] = symbol_at(-1);
    p[3] = phoneme.symbol.clone();
    p[4] = symbol_at(1);
    p[5] = symbol_at(2);
    p[11] = phoneme.position.to_string();
    p[12] = phoneme.position_backward.to_string();
    p[13] = if phoneme.distance_from_previous_vowel < 0 { "xx".into() } else { phoneme.distance_from_previous_vowel.to_string() };
    p[14] = if phoneme.distance_to_next_vowel < 0 { "xx".into() } else { phoneme.distance_to_next_vowel.to_string() };
    // C# multiplies in int, so times past about 21 s wrap around.
    let start = note.start_ms.wrapping_mul(100000);
    let end = note.end_ms.wrapping_mul(100000);
    [
        format!("{start} {end} "),
        format_indexed(P_FORMAT, &p),
        format_indexed(A_FORMAT, &HtsNote::neighbour_b(notes, note.prev)),
        format_indexed(B_FORMAT, &note.b()),
        format_indexed(C_FORMAT, &HtsNote::neighbour_b(notes, note.next)),
        format_indexed(D_FORMAT, &HtsNote::neighbour_e(notes, note.prev)),
        format_indexed(E_FORMAT, &note.e(notes)),
        format_indexed(F_FORMAT, &HtsNote::neighbour_e(notes, note.next)),
        TAIL.to_string(),
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_names_use_flats_and_octave_minus_one() {
        assert_eq!(tone_name(60), "C4");
        assert_eq!(tone_name(61), "Db4");
        assert_eq!(tone_name(0), "C-1");
        assert_eq!(tone_name(-1), "");
    }

    #[test]
    fn names_parse_with_sharps_and_flats() {
        assert_eq!(name_to_tone("C4"), 60);
        assert_eq!(name_to_tone("C#4"), 61);
        assert_eq!(name_to_tone("Bb3"), 58);
        assert_eq!(name_to_tone("H4"), -1);
        assert_eq!(name_to_tone("C"), -1);
        assert_eq!(name_to_tone("p12"), -1);
    }

    #[test]
    fn ints_are_written_with_sign_letters() {
        assert_eq!(write_int(3), "p3");
        assert_eq!(write_int(0), "p0");
        assert_eq!(write_int(-2), "m2");
    }

    fn two_notes() -> (Vec<HtsNote>, Vec<HtsPhoneme>) {
        let mut notes = vec![
            HtsNote::new(vec!["sil".into()], 0, 0, 500, -480, 480),
            HtsNote::new(vec!["k".into(), "a".into()], 62, 500, 1000, 0, 480),
        ];
        notes[0].next = Some(1);
        notes[1].prev = Some(0);
        notes[1].index = 1;
        notes[1].index_backwards = 1;
        notes[1].sentence_dur_ms = 1000;
        let mut phonemes = vec![HtsPhoneme::new("sil", 0), HtsPhoneme::new("k", 1), HtsPhoneme::new("a", 1)];
        phonemes[1].kind = "c".into();
        phonemes[1].position_backward = 2;
        phonemes[1].distance_to_next_vowel = 1;
        phonemes[2].kind = "v".into();
        phonemes[2].position = 2;
        (notes, phonemes)
    }

    #[test]
    fn phoneme_line_lists_neighbours_and_note_contexts() {
        let (notes, phonemes) = two_notes();

        let line = dump(&phonemes, 1, &notes);

        assert_eq!(
            line,
            "50000000 100000000 c@xx^sil-k+a=xx_xx%xx^xx_xx~xx-1!2[xx$1]xx\
             /A:1-1-1@xx~xx/B:2_1_1@xx|xx/C:xx+xx+xx@xx&xx\
             /D:C-1!xx#xx$xx%xx|1&50;24-xx\
             /E:D4]xx^xx=xx~xx!1@50#24+xx]xx$xx|xx[xx&xx]xx=xx^xx~1#1_5;5$xx&xx%xx[xx|xx]xx-xx^xx+xx~xx=xx@xx$xx!xx%xx#xx|xx|xx-xx&xx&xx+xx[xx;xx]xx;xx~xx~xx^xx^xx@xx[xx#xx=xx!xx~p0+p0!xx^xx\
             /F:xx#xx#xx-xx$xx$xx+xx%xx;xx/G:xx_xx/H:xx_xx/I:xx_xx/J:xx~xx@1"
        );
    }

    #[test]
    fn times_past_21_seconds_wrap_like_csharp_int() {
        let mut notes = vec![HtsNote::new(vec!["a".into()], 60, 30000, 30500, 0, 480)];
        notes[0].sentence_dur_ms = 30500;
        let phonemes = vec![HtsPhoneme::new("a", 0)];

        let line = dump(&phonemes, 0, &notes);

        assert!(line.starts_with("-1294967296 -1244967296 "), "{line}");
    }
}

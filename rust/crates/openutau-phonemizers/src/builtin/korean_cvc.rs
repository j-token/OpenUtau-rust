//! `KoreanCVCPhonemizer`, which applies its own index based pronunciation rules on top of the lyrics
//! `RomanizeNotes` rewrote in `SetUp`, and also takes romanized lyrics.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{to_unicode_elements, Note, Phoneme, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, UOto};

use crate::base::korean::{index_error, render_phonetic_hint, require_singer, KoreanInput, KoreanPhonemizer, KoreanProcess};
use crate::base::{attr_at, mapped_oto};

const NA_PLAIN_VOWELS: [&str; 21] =
    ["a", "e", "a", "e", "eo", "e", "eo", "e", "o", "a", "e", "e", "o", "u", "eo", "e", "i", "u", "eu", "i", "i"];
const NA_CONSONANTS: [&str; 19] =
    ["g", "gg", "n", "d", "dd", "r", "m", "b", "bb", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
const NA_VOWELS: [&str; 21] = [
    "a", "e", "ya", "ye", "eo", "e", "yeo", "ye", "o", "wa", "we", "we", "yo", "u", "weo", "we", "wi", "yu", "eu", "eui", "i",
];
const NA_FINALS: [&str; 28] = [
    "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k",
    "t", "p", "t",
];

/// The C# range includes 힠..힣, unlike `KoreanPhonemizerUtil`.
const HANGEUL_START: u16 = 0xAC00;
const HANGEUL_END: u16 = 0xD7A3;
const RIEUL: u16 = 'ㄹ' as u16;

const CONSONANT_RIEUL: usize = 5;
const CONSONANT_IEUNG: usize = 11;
const CONSONANT_HIEUT: usize = 18;
const VOWEL_I: usize = 20;

const PLAIN_VOWELS: [&str; 8] = ["eu", "eo", "a", "i", "u", "e", "o", "er"];
const PLAIN_DIPHTHONGS: [&str; 10] = ["ya", "yeo", "yo", "yu", "ye", "wa", "weo", "wi", "we", "eui"];

const VOWELS: [&str; 15] = [
    "eu=geu,neu,deu,reu,leu,meu,beu,seu,eu,jeu,cheu,keu,teu,peu,heu,ggeu,ddeu,bbeu,sseu,jjeu,feu,veu,zeu,theu,rreu",
    "eo=geo,neo,deo,reo,leo,meo,beo,seo,eo,jeo,cheo,keo,teo,peo,heo,ggeo,ddeo,bbeo,sseo,jjeo,feo,veo,zeo,theo,rreo,gyeo,nyeo,dyeo,ryeo,lyeo,myeo,byeo,syeo,yeo,jyeo,chyeo,kyeo,tyeo,pyeo,hyeo,ggyeo,ddyeo,bbyeo,ssyeo,jjyeo,fyeo,vyeo,zyeo,thyeo,gweo,nweo,dweo,rweo,lweo,mweo,bweo,sweo,weo,jweo,chweo,kweo,tweo,pweo,hweo,ggweo,ddweo,bbweo,ssweo,jjweo,fweo,vweo,zweo,thweo",
    "a=ga,na,da,ra,la,ma,ba,sa,a,ja,cha,ka,ta,pa,ha,gga,dda,bba,ssa,jja,fa,va,za,tha,rra,gya,nya,dya,rya,lya,mya,bya,sya,ya,jya,chya,kya,tya,pya,hya,ggya,ddya,bbya,ssya,jjya,fya,vya,zya,thya,gwa,nwa,dwa,rwa,lwa,mwa,bwa,swa,wa,jwa,chwa,kwa,twa,pwa,hwa,ggwa,ddwa,bbwa,sswa,jjwa,fwa,vwa,zwa,thwa",
    "e=ge,ne,de,re,le,me,be,se,e,je,che,ke,te,pe,he,gge,dde,bbe,sse,jje,fe,ve,ze,the,rre,gye,nye,dye,rye,lye,mye,bye,sye,ye,jye,chye,kye,tye,pye,hye,ggye,ddye,bbye,ssye,jjye,fye,vye,zye,thye,gwe,nwe,dwe,rwe,lwe,mwe,bwe,swe,we,jwe,chwe,kwe,twe,pwe,hwe,ggwe,ddwe,bbwe,sswe,jjwe,fwe,vwe,zwe,thwe",
    "i=gi,ni,di,ri,li,mi,bi,si,i,ji,chi,ki,ti,pi,hi,ggi,ddi,bbi,ssi,jji,fi,vi,zi,thi,rri,gwi,nwi,dwi,rwi,lwi,mwi,bwi,swi,wi,jwi,chwi,kwi,twi,pwi,hwi,ggwi,ddwi,bbwi,sswi,jjwi,fwi,vwi,zwi,thwi",
    "o=go,no,do,ro,lo,mo,bo,so,o,jo,cho,ko,to,po,ho,ggo,ddo,bbo,sso,jjo,fo,vo,zo,tho,rro,gyo,nyo,dyo,ryo,lyo,myo,byo,syo,yo,jyo,chyo,kyo,tyo,pyo,hyo,ggyo,ddyo,bbyo,ssyo,jjyo,fyo,vyo,zyo,thyo",
    "u=gu,nu,du,ru,lu,mu,bu,su,u,ju,chu,ku,tu,pu,hu,ggu,ddu,bbu,ssu,jju,fu,vu,zu,thu,rru,gyu,nyu,dyu,ryu,lyu,myu,byu,syu,yu,jyu,chyu,kyu,tyu,pyu,hyu,ggyu,ddyu,bbyu,ssyu,jjyu,fyu,vyu,zyu,thyu",
    "ng=ang,ing,ung,eng,ong,eung,eong",
    "n=an,in,un,en,on,eun,eon",
    "m=am,im,um,em,om,eum,eom",
    "l=al,il,ul,el,ol,eul,eol",
    "p=ap,ip,up,ep,op,eup,eop",
    "t=at,it,ut,et,ot,eut,eot",
    "k=ak,ik,uk,ek,ok,euk,eok",
    "er=er",
];

const CONSONANTS: [&str; 22] = [
    "gg=gg,gga,ggi,ggu,gge,ggo,ggeu,ggeo,ggya,ggyu,ggye,ggyo,ggyeo,ggwa,ggwi,ggwe,ggweo",
    "dd=dd,dda,ddi,ddu,dde,ddo,ddeu,ddeo,ddya,ddyu,ddye,ddyo,ddyeo,ddwa,ddwi,ddwe,ddweo",
    "bb=bb,bba,bbi,bbu,bbe,bbo,bbeu,bbeo,bbya,bbyu,bbye,bbyo,bbyeo,bbwa,bbwi,bbwe,bbweo",
    "ss=ss,ssa,ssi,ssu,sse,sso,sseu,sseo,ssya,ssyu,ssye,ssyo,ssyeo,sswa,sswi,sswe,ssweo",
    "f=f,fa,fi,fu,fe,fo,feu,feo,fya,fyu,fye,fyo,fyeo,fwa,fwi,fwe,fweo",
    "v=v,va,vi,vu,ve,vo,veu,veo,vya,vyu,vye,vyo,vyeo,vwa,vwi,vwe,vweo",
    "z=z,za,zi,zu,ze,zo,zeu,zeo,zya,zyu,zye,zyo,zyeo,zwa,zwi,zwe,zweo",
    "th=th,tha,thi,thu,the,tho,theu,theo,thya,thyu,thye,thyo,thyeo,thwa,thwi,thwe,thweo",
    "rr=rr,rra,rri,rru,rre,rro,rreu,rreo",
    "g=g,ga,gi,gu,ge,go,geu,geo,gya,gyu,gye,gyo,gyeo,gwa,gwi,gwe,gweo",
    "n=n,na,ni,nu,ne,no,neu,neo,nya,nyu,nye,nyo,nyeo,nwa,nwi,nwe,nweo",
    "d=d,da,di,du,de,do,deu,deo,dya,dyu,dye,dyo,dyeo,dwa,dwi,dwe,dweo",
    "r=r,ra,ri,ru,re,ro,reu,reo,rya,ryu,rye,ryo,ryeo,rwa,rwi,rwe,rweo",
    "m=m,ma,mi,mu,me,mo,meu,meo,mya,myu,mye,myo,myeo,mwa,mwi,mwe,mweo",
    "b=b,ba,bi,bu,be,bo,beu,beo,bya,byu,bye,byo,byeo,bwa,bwi,bwe,bweo",
    "s=s,sa,si,su,se,so,seu,seo,sya,syu,sye,syo,syeo,swa,swi,swe,sweo",
    "j=j,ja,ji,ju,je,jo,jeu,jeo,jya,jyu,jye,jyo,jyeo,jwa,jwi,jwe,jweo",
    "ch=ch,cha,chi,chu,che,cho,cheu,cheo,chya,chyu,chye,chyo,chyeo,chwa,chwi,chwe,chweo",
    "k=k,ka,ki,ku,ke,ko,keu,keo,kya,kyu,kye,kyo,kyeo,kwa,kwi,kwe,kweo",
    "t=t,ta,ti,tu,te,to,teu,teo,tya,tyu,tye,tyo,tyeo,twa,twi,twe,tweo",
    "p=p,pa,pi,pu,pe,po,peu,peo,pya,pyu,pye,pyo,pyeo,pwa,pwi,pwe,pweo",
    "h=h,ha,hi,hu,he,ho,heu,heo,hya,hyu,hye,hyo,hyeo,hwa,hwi,hwe,hweo",
];

const ALPHA_CONSONANTS: [&str; 22] =
    ["gg", "dd", "bb", "ss", "f", "v", "z", "th", "rr", "g", "n", "d", "r", "m", "b", "s", "j", "ch", "k", "t", "p", "h"];

fn reverse_lookup(lines: &[&'static str]) -> HashMap<&'static str, &'static str> {
    lines
        .iter()
        .flat_map(|line| {
            let (target, sources) = line.split_once('=').expect("static table");
            sources.split(',').map(move |source| (source, target))
        })
        .collect()
}

static VOWEL_LOOKUP: Lazy<HashMap<&str, &str>> = Lazy::new(|| reverse_lookup(&VOWELS));
static CONSONANT_LOOKUP: Lazy<HashMap<&str, &str>> = Lazy::new(|| reverse_lookup(&CONSONANTS));

/// The romanized consonant of `lyric`: everything left after removing vowel letters.
fn get_consonant(lyric: &str) -> String {
    lyric.replace(['a', 'i', 'u', 'e', 'o', 'w', 'y'], " ").trim().to_string()
}

fn first_element(lyric: &str) -> String {
    to_unicode_elements(lyric).into_iter().next().unwrap_or_default()
}

fn last_element(lyric: &str) -> String {
    to_unicode_elements(lyric).pop().unwrap_or_default()
}

/// The vowel the previous lyric ends with, when it is a romanized syllable.
fn romanized_vowel_before(prev_lyric: &str) -> Option<&'static str> {
    let vowel = *VOWEL_LOOKUP.get(last_element(prev_lyric).as_str())?;
    Some(match () {
        _ if prev_lyric.ends_with("eo") => "eo",
        _ if prev_lyric.ends_with("eu") => "eu",
        _ if prev_lyric.ends_with("er") => "er",
        _ => vowel,
    })
}

#[derive(Clone, Copy, Default)]
struct Jamo {
    consonant: usize,
    vowel: usize,
    last: usize,
}

/// Whether the lyric starts with a standalone ㄹ, and the syllable after it (or the first one).
fn read_first_syllable(lyric: &str) -> anyhow::Result<(bool, Option<Jamo>)> {
    let mut units = lyric.encode_utf16();
    let mut first = units.next().ok_or_else(index_error)?;
    let starts_with_rieul = first == RIEUL;
    if starts_with_rieul {
        first = units.next().ok_or_else(index_error)?;
    }
    let jamo = (HANGEUL_START..=HANGEUL_END).contains(&first).then(|| {
        let index = (first - HANGEUL_START) as usize;
        Jamo { consonant: index / (21 * 28), vowel: index % (21 * 28) / 28, last: index % 28 }
    });
    Ok((starts_with_rieul, jamo))
}

fn starts_with_rieul(lyric: &str) -> bool {
    lyric.encode_utf16().next() == Some(RIEUL)
}

/// The initial consonant a final consonant moves to before ㅇ; `None` for ㅇ itself.
const LIAISON_INITIAL: [Option<usize>; 28] = [
    None,
    Some(0),
    Some(1),
    Some(10),
    Some(2),
    Some(12),
    Some(18),
    Some(3),
    Some(5),
    Some(0),
    Some(6),
    Some(7),
    Some(9),
    Some(16),
    Some(17),
    Some(18),
    Some(6),
    Some(7),
    Some(9),
    Some(9),
    Some(10),
    None,
    Some(12),
    Some(14),
    Some(15),
    Some(16),
    Some(17),
    Some(18),
];

fn vc_length_for(next_consonant: &str, total_duration: i32) -> Option<i32> {
    match next_consonant {
        "r" | "h" => Some(30),
        "s" => Some(total_duration / 3),
        "k" | "t" | "p" | "ch" | "gg" | "dd" | "bb" | "ss" | "jj" => Some(total_duration / 2),
        _ => None,
    }
}

#[derive(Default)]
pub struct KoreanCvc {
    singer: Option<SingerRef>,
}

pub type KoreanCvcPhonemizer = KoreanPhonemizer<KoreanCvc>;

struct Lookup<'a> {
    singer: &'a SingerRef,
    ctx: &'a PhonemizerContext,
}

impl Lookup<'_> {
    /// `TryGetMappedOto` with the note's index 0 tone shift and voice color.
    fn oto(&self, alias: &str, note: &Note) -> Option<std::sync::Arc<UOto>> {
        let attr = attr_at(note, 0);
        let tone = note.tone + attr.tone_shift.unwrap_or_else(|| self.ctx.parent_tone_shift());
        let color = attr.voice_color.unwrap_or_else(|| self.ctx.parent_voice_color());
        mapped_oto(self.singer, alias, tone, &color)
    }

    fn alias(&self, alias: &str, note: &Note) -> Option<String> {
        self.oto(alias, note).map(|oto| oto.alias.clone())
    }

    fn first_hit(&self, tests: &[&str], note: &Note) -> Option<String> {
        tests.iter().find_map(|test| self.alias(test, note))
    }

    fn preutter_ticks(&self, note: &Note) -> Option<i32> {
        self.oto(&note.lyric, note).map(|oto| self.ctx.ms_to_tick(oto.preutter))
    }
}

fn two_phonemes(first: String, second: String, second_position: i32) -> PhonemizerResult {
    PhonemizerResult { phonemes: vec![Phoneme::new(first, 0), Phoneme::new(second, second_position)] }
}

fn process_cvc(
    singer: &SingerRef,
    notes: &[Note],
    prev_neighbour: Option<&Note>,
    next_neighbour: Option<&Note>,
    ctx: &PhonemizerContext,
) -> anyhow::Result<PhonemizerResult> {
    let note = &notes[0];
    let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
    if let Some(result) = render_phonetic_hint(singer, note, total_duration, ctx) {
        return Ok(result);
    }
    let lookup = Lookup { singer, ctx };

    let (mut uses_l_initial, current) = read_first_syllable(&note.lyric)?;
    let prev = prev_neighbour.map(|n| read_first_syllable(&n.lyric)).transpose()?.and_then(|(_, jamo)| jamo);
    let next = next_neighbour.map(|n| read_first_syllable(&n.lyric)).transpose()?.and_then(|(_, jamo)| jamo);
    let prev_exists = prev_neighbour.is_some();
    let next_exists = next_neighbour.is_some();
    let prev_hangeul = prev.is_some();
    let next_hangeul = next.is_some();
    let p = prev.unwrap_or_default();
    let n = next.unwrap_or_default();

    let prev_final = if prev_hangeul { NA_FINALS[p.last] } else { "" };
    let prev_plain_vowel = if prev_hangeul { NA_PLAIN_VOWELS[p.vowel] } else { "" };
    let mut next_consonant = if next_hangeul { NA_CONSONANTS[n.consonant] } else { "" };

    if let Some(c) = current {
        let mut consonant = NA_CONSONANTS[c.consonant];
        let vowel = NA_VOWELS[c.vowel];
        let plain_vowel = NA_PLAIN_VOWELS[c.vowel];
        let mut last = NA_FINALS[c.last];
        let prev_has_final = prev_hangeul && prev_final != "";

        let liaison_consonant = (prev_has_final && c.consonant == CONSONANT_IEUNG)
            .then(|| LIAISON_INITIAL[p.last].map_or("", |i| NA_CONSONANTS[i]));
        let mut moved_final = None;
        if next_hangeul && last != "" && next_consonant == "" {
            match c.last {
                3 => (last, moved_final) = ("k", Some("")),
                5 | 6 => (last, moved_final) = ("n", Some("")),
                9..=15 => (last, moved_final) = ("l", Some("")),
                18 => (last, moved_final) = ("p", Some("")),
                21 => {}
                f => {
                    moved_final = LIAISON_INITIAL[f].map(|i| NA_CONSONANTS[i]);
                    last = "";
                }
            }
        }
        if let Some(liaison) = liaison_consonant {
            consonant = liaison;
        }
        if let Some(moved) = moved_final {
            next_consonant = moved;
        }

        if prev_has_final {
            if matches!(p.last, 27 | 6 | 15) {
                consonant = match c.consonant {
                    0 => "k",
                    3 => "t",
                    12 => "ch",
                    9 => "ss",
                    _ => consonant,
                };
            }
            if c.consonant == CONSONANT_HIEUT {
                consonant = match p.last {
                    1 => "k",
                    7 => "t",
                    17 => "p",
                    22 => "ch",
                    _ => consonant,
                };
            }
        }
        if next_hangeul && last != "" {
            let aspirated = match n.consonant {
                0 => Some("k"),
                3 => Some("t"),
                12 => Some("ch"),
                9 => Some("ss"),
                _ => None,
            };
            if let Some(aspirated) = aspirated {
                match c.last {
                    27 => (last, next_consonant) = ("", aspirated),
                    6 => (last, next_consonant) = ("n", aspirated),
                    15 => (last, next_consonant) = ("l", aspirated),
                    _ => {}
                }
            }
            if n.consonant == 2 && c.last == 27 {
                last = "n";
            }
            if n.consonant == CONSONANT_HIEUT {
                match c.last {
                    1 => (last, next_consonant) = ("", "k"),
                    7 => (last, next_consonant) = ("", "t"),
                    17 => (last, next_consonant) = ("", "p"),
                    22 => (last, next_consonant) = ("", "ch"),
                    _ => {}
                }
            }
        }

        if next_hangeul && c.last == 9 && n.consonant == 0 {
            last = "l";
        }

        if prev_has_final {
            if matches!(prev_final, "k" | "t" | "p") {
                consonant = match c.consonant {
                    0 => "gg",
                    3 => "dd",
                    7 => "bb",
                    9 => "ss",
                    12 => "jj",
                    _ => consonant,
                };
            }
            if p.last == 8 {
                consonant = match c.consonant {
                    3 => "dd",
                    9 => "ss",
                    12 => "jj",
                    _ => consonant,
                };
            }
            if matches!(p.last, 11 | 13) {
                consonant = match c.consonant {
                    0 => "gg",
                    3 => "dd",
                    9 => "ss",
                    12 => "jj",
                    _ => consonant,
                };
            }
        }

        if prev_has_final && c.vowel == VOWEL_I {
            consonant = match (p.last, c.consonant) {
                (7, CONSONANT_IEUNG) => "j",
                (25, CONSONANT_IEUNG) | (13, CONSONANT_IEUNG) | (7, CONSONANT_HIEUT) => "ch",
                _ => consonant,
            };
        }
        let is_palatalized =
            matches!((c.last, n.consonant), (7, CONSONANT_IEUNG) | (25, CONSONANT_IEUNG) | (13, CONSONANT_IEUNG) | (7, CONSONANT_HIEUT));
        if next_hangeul && last != "" && n.vowel == VOWEL_I && is_palatalized {
            last = "";
        }

        if prev_has_final && c.consonant == CONSONANT_RIEUL && matches!(prev_final, "m" | "ng" | "k" | "t" | "p") {
            consonant = "n";
        }
        if next_hangeul && last != "" {
            let nasal_last = |last: &'static str| match last {
                "k" => "ng",
                "t" => "n",
                "p" => "m",
                other => other,
            };
            if matches!(next_consonant, "n" | "m") {
                last = nasal_last(last);
            }
            if n.consonant == CONSONANT_RIEUL {
                last = nasal_last(last);
            }
        }

        if prev_has_final && matches!(p.last, 8 | 13 | 15) && consonant == "n" {
            consonant = "r";
        }
        if next_hangeul && last == "n" && next_consonant == "r" {
            last = "l";
        }

        if prev_has_final {
            uses_l_initial = true;
        }

        let mut cv = format!("{consonant}{vowel}");
        let mut vc = String::new();
        if next_exists && last.is_empty() && next_hangeul {
            vc = match next_consonant {
                "gg" => format!("{plain_vowel}k"),
                "dd" | "jj" => format!("{plain_vowel}t"),
                "bb" => format!("{plain_vowel}p"),
                _ => format!("{plain_vowel} {next_consonant}"),
            };
        }
        let fc = if last.is_empty() { String::new() } else { format!("{plain_vowel}{last}") };
        if uses_l_initial {
            cv = cv.replace('r', "l");
        }

        if !prev_exists {
            let front = format!("- {cv}");
            let l_cv = format!("l{vowel}");
            let tests: Vec<&str> = if consonant == "r" {
                vec![&front, &l_cv, &cv, &note.lyric]
            } else {
                vec![&front, &cv, &note.lyric]
            };
            if let Some(alias) = lookup.first_hit(&tests, note) {
                cv = alias;
            }
        }
        if prev_exists && consonant.is_empty() && prev_final.is_empty() {
            if let Some(alias) = lookup.first_hit(&[&format!("{prev_plain_vowel} {cv}"), &cv, &note.lyric], note) {
                cv = alias;
            }
        }
        if prev_exists && consonant.is_empty() && prev_final == "ng" {
            if let Some(alias) = lookup.first_hit(&[&format!("ng{cv}"), &cv, &note.lyric], note) {
                cv = alias;
            }
        }
        if let Some(prev_neighbour) = prev_neighbour.filter(|_| !prev_hangeul && consonant.is_empty()) {
            if let Some(vowel_before) = romanized_vowel_before(&prev_neighbour.lyric) {
                if let Some(alias) = lookup.first_hit(&[&format!("{vowel_before} {cv}"), &cv, &note.lyric], note) {
                    cv = alias;
                }
            }
        }

        if let Some(next_neighbour) = next_neighbour {
            let next_lyric = next_neighbour.lyric.as_str();
            let starts_with_any = |prefixes: &[&str]| prefixes.iter().any(|p| next_lyric.starts_with(p));
            let next_romanized_consonant = if let Some(con) = CONSONANT_LOOKUP.get(first_element(next_lyric).as_str()) {
                let romanized = get_consonant(next_lyric);
                match () {
                    _ if next_lyric.starts_with("gg") => "k".to_string(),
                    _ if next_lyric.starts_with("dd") || next_lyric.starts_with("jj") => "t".to_string(),
                    _ if next_lyric.starts_with("bb") => "p".to_string(),
                    _ if !ALPHA_CONSONANTS.contains(&romanized.as_str()) => con.to_string(),
                    _ => romanized,
                }
            } else if next_hangeul {
                next_consonant.to_string()
            } else if next_lyric.starts_with("ch") {
                "ch".to_string()
            } else if next_lyric.starts_with('l') {
                "l".to_string()
            } else {
                String::new()
            };
            if !next_hangeul {
                vc = if starts_with_any(&["gg", "dd", "bb", "jj", "l"]) {
                    format!("{plain_vowel}{next_romanized_consonant}")
                } else {
                    format!("{plain_vowel} {next_romanized_consonant}")
                };
            }
        }

        if !fc.is_empty() {
            let fc_length = if matches!(last, "k" | "p" | "t") { total_duration / 2 } else { total_duration / 3 };
            if let (Some(cv), Some(fc)) = (lookup.alias(&cv, note), lookup.alias(&fc, note)) {
                return Ok(two_phonemes(cv, fc, total_duration - fc_length));
            }
        }

        if last.is_empty() {
            if next_neighbour.is_some_and(|n| starts_with_rieul(&n.lyric)) {
                vc = format!("{plain_vowel}l");
            }
            if !vc.is_empty() && !next_consonant.is_empty() {
                let vc_length = vc_length_for(next_consonant, total_duration).unwrap_or(60).min(total_duration / 2);
                if let (Some(cv), Some(vc)) = (lookup.alias(&cv, note), lookup.alias(&vc, note)) {
                    return Ok(two_phonemes(cv, vc, total_duration - vc_length));
                }
            } else if !vc.is_empty() {
                let next_neighbour = next_neighbour.expect("a VC is only built before a next note");
                let vc_length = lookup.preutter_ticks(next_neighbour).unwrap_or(60).min(total_duration / 2);
                if let (Some(cv), Some(vc)) = (lookup.alias(&cv, note), lookup.alias(&vc, note)) {
                    return Ok(two_phonemes(cv, vc, total_duration - vc_length));
                }
            }
            if let Some(cv) = lookup.alias(&cv, note) {
                return Ok(PhonemizerResult::simple(cv));
            }
        }
    }

    let is_end_breath_lyric = "R".contains(note.lyric.as_str());
    if prev_hangeul {
        let end_breath = match () {
            _ if is_end_breath_lyric && prev_final.is_empty() => format!("{prev_plain_vowel} R"),
            _ if is_end_breath_lyric => format!("{prev_final} R"),
            _ => "R".to_string(),
        };
        if let Some(alias) = lookup.alias(&end_breath, note) {
            return Ok(PhonemizerResult::simple(alias));
        }
    }

    let lyric = note.lyric.as_str();
    let mut current_lyric = lyric.to_string();
    let replace_with_hit = |current_lyric: &mut String, tests: &[&str]| {
        if let Some(alias) = lookup.first_hit(tests, note) {
            *current_lyric = alias;
        }
    };
    match prev_neighbour {
        None => replace_with_hit(&mut current_lyric, &[&format!("- {lyric}"), lyric]),
        Some(prev_neighbour) if PLAIN_VOWELS.contains(&lyric) || PLAIN_DIPHTHONGS.contains(&lyric) => {
            if let Some(vowel_before) = romanized_vowel_before(&prev_neighbour.lyric) {
                replace_with_hit(&mut current_lyric, &[&format!("{vowel_before} {lyric}"), lyric]);
            } else if prev_hangeul && prev_final.is_empty() {
                replace_with_hit(&mut current_lyric, &[&format!("{prev_plain_vowel} {lyric}"), lyric]);
            } else if prev_hangeul && prev_final == "ng" {
                replace_with_hit(&mut current_lyric, &[&format!("ng{lyric}"), lyric]);
            } else {
                replace_with_hit(&mut current_lyric, &[lyric]);
            }
        }
        Some(prev_neighbour) if is_end_breath_lyric => {
            let prev_lyric = prev_neighbour.lyric.as_str();
            let end_breath = match romanized_vowel_before(prev_lyric) {
                Some(vowel_before) => format!("{vowel_before} R"),
                None if prev_lyric.ends_with("ng") => "ng R".to_string(),
                None => format!("{} R", last_element(prev_lyric)),
            };
            replace_with_hit(&mut current_lyric, &[&end_breath, lyric]);
        }
        Some(_) => replace_with_hit(&mut current_lyric, &[lyric]),
    }

    let Some(next_neighbour) = next_neighbour else {
        return Ok(PhonemizerResult::simple(current_lyric));
    };
    let next_lyric = next_neighbour.lyric.as_str();
    let next_first = first_element(next_lyric);
    if PLAIN_VOWELS.contains(&next_first.as_str()) {
        return Ok(PhonemizerResult::simple(current_lyric));
    }

    let mut vowel = String::new();
    if let Some(vow) = VOWEL_LOOKUP.get(last_element(lyric).as_str()) {
        vowel = vow.to_string();
        if current_lyric.contains('e') && !current_lyric.contains("eui") {
            vowel = format!("e{vowel}").replace("ee", "e");
        }
    }

    let consonant = if let Some(con) = CONSONANT_LOOKUP.get(next_first.as_str()) {
        let romanized = if next_lyric.starts_with("jj") { "t".to_string() } else { get_consonant(next_lyric) };
        if ALPHA_CONSONANTS.contains(&romanized.as_str()) { romanized } else { con.to_string() }
    } else if next_lyric.starts_with("gg") {
        "k".to_string()
    } else if next_lyric.starts_with("dd") {
        "t".to_string()
    } else if next_lyric.starts_with("bb") {
        "p".to_string()
    } else if next_lyric.starts_with('l') {
        "l".to_string()
    } else if next_hangeul {
        match next_consonant {
            "gg" => "k",
            "dd" | "jj" => "t",
            "bb" => "p",
            _ if starts_with_rieul(next_lyric) => "l",
            other => other,
        }
        .to_string()
    } else if next_lyric.starts_with("ch") {
        "ch".to_string()
    } else {
        String::new()
    };
    if consonant.is_empty() {
        return Ok(PhonemizerResult::simple(current_lyric));
    }

    let joins_without_space = matches!(next_consonant, "gg" | "dd" | "bb" | "jj")
        || starts_with_rieul(next_lyric)
        || ["gg", "dd", "bb", "jj", "l"].iter().any(|p| next_lyric.starts_with(p));
    let vc_phoneme =
        if joins_without_space { format!("{vowel}{consonant}") } else { format!("{vowel} {consonant}") };
    let Some(vc_phoneme) = lookup.first_hit(&[&vc_phoneme, ""], note) else {
        return Ok(PhonemizerResult::simple(current_lyric));
    };

    let vc_length = lookup
        .preutter_ticks(next_neighbour)
        .or_else(|| vc_length_for(next_consonant, total_duration))
        .unwrap_or(60)
        .min(total_duration / 2);
    Ok(two_phonemes(current_lyric, vc_phoneme, total_duration - vc_length))
}

impl KoreanProcess for KoreanCvc {
    const ROMANIZES_LYRICS: bool = true;

    fn set_singer(&mut self, singer: Option<SingerRef>) {
        self.singer = singer;
    }

    fn process(&mut self, input: &mut KoreanInput, ctx: &PhonemizerContext) -> anyhow::Result<PhonemizerResult> {
        let singer = require_singer(&self.singer)?;
        process_cvc(singer, &input.notes, input.prev_neighbour.as_deref(), input.next_neighbour.as_deref(), ctx)
    }
}

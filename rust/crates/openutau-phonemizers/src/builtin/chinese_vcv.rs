//! `ChineseVCVPhonemizer`: VCV aliases from toneless pinyin, using the previous syllable's final.

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::{SingerRef, UOto};

use crate::base::attr_at;
use crate::base::chinese::{romanize, RomanizingPhonemizer};
use crate::util::nfc;

/// `final=pinyin,pinyin,...`
const TAIL_MAP: [&str; 24] = [
    "a=a,ba,pa,ma,fa,da,ta,na,la,ga,ka,ha,zha,cha,sha,za,ca,sa,ya,lia,jia,qia,xia,wa,gua,kua,hua,zhua,shua,dia",
    "ang=ang,bang,pang,mang,fang,dang,tang,nang,lang,gang,kang,hang,zhang,chang,shang,rang,zang,cang,sang,yang,liang,jiang,qiang,xiang,wang,guang,kuang,huang,zhuang,chuang,shuang,niang",
    "ao=ao,bao,pao,mao,dao,tao,nao,lao,gao,kao,hao,zhao,chao,shao,rao,zao,cao,sao,yao,biao,piao,miao,diao,tiao,niao,liao,jiao,qiao,xiao",
    "ai=ai,bai,pai,mai,dai,tai,nai,lai,gai,kai,hai,zhai,chai,shai,zai,cai,sai,wai,guai,kuai,huai,zhuai,chuai,shuai",
    "an=an,ban,pan,man,fan,dan,tan,nan,lan,gan,kan,han,zhan,chan,shan,ran,zan,can,san,wan,duan,tuan,nuan,luan,guan,kuan,huan,zhuan,chuan,shuan,ruan,zuan,cuan,suan",
    "o=o,bo,po,mo,fo,wo,duo,tuo,nuo,luo,guo,kuo,huo,zhuo,chuo,shuo,ruo,zuo,cuo,suo",
    "ong=ong,dong,tong,nong,long,gong,kong,hong,zhong,chong,rong,zong,cong,song,yong,jiong,qiong,xiong",
    "ou=ou,pou,mou,fou,dou,tou,lou,gou,kou,hou,zhou,chou,shou,rou,zou,cou,sou,you,miu,diu,niu,liu,jiu,qiu,xiu",
    "e=e,me,de,te,ne,le,ge,ke,he,zhe,che,she,re,ze,ce,se",
    "en=en,ben,pen,men,fen,nen,gen,ken,hen,zhen,chen,shen,ren,zen,cen,sen,wen,dun,tun,lun,gun,kun,hun,zhun,chun,shun,run,zun,cun,sun",
    "eng=eng,beng,peng,meng,feng,deng,teng,neng,leng,geng,keng,heng,weng,zheng,cheng,sheng,reng,zeng,ceng,seng",
    "ei=ei,bei,pei,mei,fei,dei,tei,nei,lei,gei,kei,hei,zhei,shei,zei,wei,dui,tui,gui,kui,hui,zhui,chui,shui,rui,zui,cui,sui",
    "ie=ye,bie,pie,mie,die,tie,nie,lie,jie,qie,xie",
    "ue=yue,nue,lue,jue,que,xue",
    "u=u,bu,pu,mu,fu,du,tu,nu,lu,gu,ku,hu,zhu,chu,shu,ru,zu,cu,su,wu",
    "v=yu,nv,lv,ju,qu,xu",
    "vn=yun,jun,qun,xun",
    "i=i,bi,pi,mi,di,ti,ni,li,ji,qi,xi,yi",
    "in=yin,bin,pin,min,nin,lin,jin,qin,xin",
    "ing=ying,bing,ping,ming,ding,ting,ning,ling,jing,qing,xing",
    "ir=zhi,chi,shi,ri",
    "iz=zi,ci,si",
    "er=er",
    "ian=yan,bian,pian,mian,dian,tian,nian,lian,jian,qian,xian,yuan,juan,quan,xuan",
];

static TAIL_LOOKUP: Lazy<HashMap<&'static str, &'static str>> = Lazy::new(|| {
    TAIL_MAP
        .iter()
        .filter_map(|line| line.split_once('='))
        .flat_map(|(tail, pinyins)| pinyins.split(',').map(move |pinyin| (pinyin, tail)))
        .collect()
});

/// `ExtractPurePinyin`: drops a leading "-" and keeps the last word of a VCV-style lyric.
fn extract_pure_pinyin(lyric: &str) -> String {
    if lyric.trim().is_empty() {
        return String::new();
    }
    let mut result = lyric.trim();
    if let Some(rest) = result.strip_prefix('-') {
        result = rest.trim();
    }
    if result.contains(' ') {
        result = result.split(' ').next_back().unwrap_or("").trim();
    }
    result.to_string()
}

fn non_empty(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|t| !t.is_empty())
}

#[derive(Default)]
pub struct ChineseVcv {
    singer: Option<SingerRef>,
}

impl ChineseVcv {
    /// The first hit among the candidates, preferring one whose voice color matches. Unlike most
    /// phonemizers this one ignores the track's default color, shift and alternate.
    fn check_oto_until_hit<S: AsRef<str>>(&self, inputs: &[S], note: &Note, index: i32) -> Option<Arc<UOto>> {
        let singer = self.singer.as_ref()?;
        let attr = attr_at(note, index);
        let color = attr.voice_color.unwrap_or_default();
        let tone = note.tone + attr.tone_shift.unwrap_or(0);
        let mut results = Vec::new();
        for input in inputs {
            let input = input.as_ref();
            if let Some(alt) = attr.alternate {
                results.extend(singer.try_get_mapped_oto(&format!("{input}{alt}"), tone, Some(color.as_str())));
            }
            results.extend(singer.try_get_mapped_oto(input, tone, Some(color.as_str())));
        }
        results.iter().find(|oto| oto.is_color_match(&color)).or(results.first()).cloned()
    }

    /// `MakeResultWithTailR`: the last note of a phrase gets its final's "R" ending when the bank has one.
    fn with_tail_r(&self, main: String, note: &Note, pure: &str, total_duration: i32, has_next: bool) -> PhonemizerResult {
        if has_next {
            return PhonemizerResult::simple(main);
        }
        let Some(tail) = TAIL_LOOKUP.get(pure) else {
            return PhonemizerResult::simple(main);
        };
        match self.check_oto_until_hit(&[format!("{tail} R")], note, 1) {
            Some(tail_oto) => PhonemizerResult {
                phonemes: vec![
                    Phoneme::new(main, 0),
                    Phoneme::new(tail_oto.alias.clone(), total_duration - (total_duration / 6).min(60)),
                ],
            },
            None => PhonemizerResult::simple(main),
        }
    }
}

impl Phonemizer for ChineseVcv {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prevs: &[Note],
        _ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let current_lyric = nfc(&note.lyric);
        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();

        if let Some(hint) = non_empty(&note.phonetic_hint) {
            let hint = nfc(hint);
            return Ok(match self.check_oto_until_hit(&[&hint], note, 0) {
                Some(oto) => PhonemizerResult::simple(oto.alias.clone()),
                None => PhonemizerResult::simple(hint),
            });
        }

        let current_pure = extract_pure_pinyin(&current_lyric);
        if current_pure == "+" {
            return Ok(PhonemizerResult::simple("+"));
        }

        let mut candidates = Vec::new();
        if let Some(prev) = prev_neighbour {
            let prev_lyric = nfc(non_empty(&prev.phonetic_hint).unwrap_or(&prev.lyric));
            if let Some(tail) = TAIL_LOOKUP.get(extract_pure_pinyin(&prev_lyric).as_str()) {
                candidates.push(format!("{tail} {current_pure}"));
                candidates.push(format!("* {current_pure}"));
            }
        }
        candidates.push(format!("- {current_pure}"));
        candidates.push(current_pure.clone());

        let main = match self.check_oto_until_hit(&candidates, note, 0) {
            Some(oto) => oto.alias.clone(),
            None => current_pure.clone(),
        };
        Ok(self.with_tail_r(main, note, &current_pure, total_duration, next_neighbour.is_some()))
    }
}

pub type ChineseVcvPhonemizer = RomanizingPhonemizer<ChineseVcv>;

pub fn chinese_vcv_phonemizer() -> ChineseVcvPhonemizer {
    RomanizingPhonemizer::new(ChineseVcv::default(), romanize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{run_groups_on, single_phoneme_notes, TestSinger};

    #[test]
    fn vcv_uses_previous_final_and_ends_with_tail_r() {
        let singer = TestSinger::temp("zh_vcv", &["- ni", "i hao", "ao R"]);
        let groups = single_phoneme_notes(&["你", "hao"], &["C4"; 2], &[""; 2]);

        let aliases = run_groups_on(&mut chinese_vcv_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["- ni", "i hao", "ao R"]);
    }

    #[test]
    fn missing_aliases_fall_back_to_the_pure_pinyin() {
        let singer = TestSinger::temp("zh_vcv_missing", &["* ma"]);
        let groups = single_phoneme_notes(&["- ba", "ma", "+"], &["C4"; 3], &[""; 3]);

        let aliases = run_groups_on(&mut chinese_vcv_phonemizer(), singer, &groups);

        assert_eq!(aliases, ["ba", "* ma"]);
    }

    #[test]
    fn tail_lookup_maps_every_pinyin_once() {
        let pinyin_count: usize = TAIL_MAP.iter().map(|line| line.split(',').count()).sum();

        assert_eq!(TAIL_LOOKUP.len(), pinyin_count);
        assert_eq!(TAIL_LOOKUP["yuan"], "ian");
    }

    #[test]
    fn extract_pure_pinyin_drops_prefix_and_keeps_last_word() {
        assert_eq!(extract_pure_pinyin("-tian"), "tian");
        assert_eq!(extract_pure_pinyin("ian bu"), "bu");
        assert_eq!(extract_pure_pinyin(" - a "), "a");
        assert_eq!(extract_pure_pinyin("  "), "");
    }
}

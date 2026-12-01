//! Spanish syllable-based phonemizers by Lotte V: `SpanishMakkusanPhonemizer` (Makkusan's Italian
//! reclist) and `SpanishSyllableBasedPhonemizer` (CVVC and VCV banks).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use openutau_core::api::PhonemeAttributes;

use super::syllable_helpers::{joined, replacement_map, replacement_pairs, singer_yaml_dictionary, split_list};
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};
use crate::g2p::{spanish_g2p, G2pFallbacks, G2pRef};

fn replace_unless_suppressed(candidate: &mut String, suppressed: &HashSet<String>, from: &str, to: &str) {
    if !suppressed.contains(from) {
        *candidate = candidate.replace(from, to);
    }
}

pub struct SpanishMakkusan {
    state: SyllableBasedState,
    dictionary_replacements: HashMap<String, String>,
}

impl Default for SpanishMakkusan {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,i,o,u,3,0", ',');
        state.consonants =
            split_list("b,d,dz,dZ,f,g,gn,j,k,l,m,M,n,N,p,r,rr,s,S,t,ts,tS,v,w,y,z,B,D,G,h,T,x,Y,'", ',');
        SpanishMakkusan {
            state,
            dictionary_replacements: replacement_map(
                "a=a;e=e;i=i;o=o;u=u;\
                 b=b;ch=tS;d=d;f=f;g=g;gn=gn;k=k;l=l;ll=Y;m=m;n=n;p=p;r=r;rr=rr;s=s;t=t;w=w;x=x;y=y;z=T;I=i;U=u;B=B;D=D;G=G;Y=Y",
                ';',
            ),
        }
    }
}

pub fn spanish_makkusan_phonemizer() -> SyllableBasedPhonemizer<SpanishMakkusan> {
    SyllableBasedPhonemizer(SpanishMakkusan::default())
}

impl SpanishMakkusan {
    fn existing_or_validated(&self, alias: String, tone: i32) -> String {
        if self.has_oto(&alias, tone) {
            alias
        } else {
            self.validate_alias(&alias, 0)
        }
    }
}

impl SyllableBased for SpanishMakkusan {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_es.txt".to_string())
    }

    fn load_base_dictionary(&self) -> G2pRef {
        spanish_g2p()
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let prev_v = &syllable.prev_v;
        let cc = &syllable.cc;
        let v = &syllable.v;
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;
        let va = |this: &Self, alias: &str| this.validate_alias(alias, 0);

        let mut base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(format!("-{v}"));
        } else if syllable.is_vv() {
            base_phoneme = (!self.can_make_alias_extension(&syllable)).then(|| format!("{prev_v} {v}"));
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("-{}{v}", cc[0]);
            base_phoneme = Some(if self.has_oto(&rcv, vowel_tone) {
                rcv
            } else {
                self.existing_or_validated(format!("{}{v}", cc[0]), vowel_tone)
            });
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let rccv = format!("-{}{v}", cc.concat());
            if self.has_oto(&rccv, vowel_tone) && !rccv.contains("-bre") {
                base_phoneme = Some(rccv);
            } else {
                let last = &cc[cc.len() - 1];
                let underscore_cv = format!("_{last}{v}");
                base_phoneme = Some(if self.has_oto(&underscore_cv, tone) {
                    self.existing_or_validated(underscore_cv, vowel_tone)
                } else {
                    self.existing_or_validated(format!("{last}{v}"), vowel_tone)
                });
                for i in (2..=cc.len()).rev() {
                    let rcc = format!("-{}", joined(cc, 0, i));
                    let ccs = joined(cc, 0, i);
                    let targets = [rcc.clone(), va(self, &rcc), ccs.clone(), va(self, &ccs)];
                    if self.try_add_phoneme(&mut phonemes, tone, &targets) {
                        first_c = i as isize;
                        break;
                    }
                }
            }
        } else {
            base_phoneme = Some(format!("{}{v}", cc[cc.len() - 1]));
            if cc.len() as isize - first_c > 1 {
                for i in first_c as usize..cc.len() {
                    let ccv = format!("{}{v}", joined(cc, i, usize::MAX));
                    if self.has_oto(&ccv, vowel_tone) && !ccv.contains("bre") {
                        last_c = i as isize;
                        base_phoneme = Some(ccv);
                        break;
                    }
                }
            }
            phonemes.push(Some(format!("{prev_v} {}", cc[0])));
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let rccv = format!("-{}{v}", cc.concat());
            if !self.has_oto(&rccv, vowel_tone) {
                let underscore_cv = format!("_{}{v}", cc[cc.len() - 1]);
                let rest = joined(cc, iu, usize::MAX);
                let pair = format!("{}{}", cc[iu], cc[iu + 1]);
                let spaced_pair = format!("{} {}", cc[iu], cc[iu + 1]);
                let mut cc1 = rest.clone();
                for fallback in [None, Some(&pair), None, Some(&spaced_pair), None] {
                    if !self.has_oto(&cc1, tone) {
                        cc1 = match fallback {
                            Some(alias) => alias.clone(),
                            None => va(self, &cc1),
                        };
                    }
                }
                if self.has_oto(&underscore_cv, vowel_tone) && !cc1.contains(&spaced_pair) {
                    base_phoneme = Some(underscore_cv.clone());
                }
                if i + 1 < last_c {
                    let next_pair = format!("{}{}", cc[iu + 1], cc[iu + 2]);
                    let spaced_next_pair = format!("{} {}", cc[iu + 1], cc[iu + 2]);
                    let mut cc2 = joined(cc, 0, iu);
                    for fallback in [None, Some(&next_pair), None, Some(&spaced_next_pair), None] {
                        if !self.has_oto(&cc2, tone) {
                            cc2 = match fallback {
                                Some(alias) => alias.clone(),
                                None => va(self, &cc2),
                            };
                        }
                    }
                    if self.has_oto(&underscore_cv, vowel_tone)
                        && self.has_oto(&cc2, vowel_tone)
                        && !cc2.contains(&spaced_next_pair)
                    {
                        base_phoneme = Some(underscore_cv);
                    }
                    if self.has_oto(&cc1, tone) && self.has_oto(&cc2, tone) && !cc1.contains(&rest) {
                        phonemes.push(Some(cc1));
                    } else if self.try_add_phoneme(&mut phonemes, tone, &[cc1.clone(), va(self, &cc1)]) {
                        i += 1;
                    } else {
                        let pair_end = format!("{pair}-");
                        self.try_add_phoneme(&mut phonemes, tone, &[pair_end.clone(), va(self, &pair_end)]);
                    }
                } else {
                    self.try_add_phoneme(&mut phonemes, tone, &[cc1.clone(), va(self, &cc1)]);
                }
            }
            i += 1;
        }
        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let v = &ending.prev_v;
        let tone = ending.tone;
        let mut phonemes = Vec::new();
        if ending.is_ending_v() {
            phonemes.push(Some(format!("{v} R")));
        } else if ending.is_ending_vc_with_one_consonant() {
            let vcr = format!("{v}{}-", cc[0]);
            phonemes.push(Some(if self.has_oto(&vcr, tone) { vcr } else { format!("{v} {}", cc[0]) }));
        } else {
            phonemes.push(Some(format!("{v} {}", cc[0])));
            for pair in cc.windows(2) {
                let cc1 = format!("{}{}-", pair[0], pair[1]);
                if self.has_oto(&cc1, tone) {
                    phonemes.push(Some(cc1));
                }
            }
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let mut candidate = alias.to_string();
        for (from, to) in [("B", "b"), ("D", "d"), ("G", "g"), ("T", "s"), ("Y", "y"), ("x", "h"), ("y", "i"), ("w", "u")] {
            replace_unless_suppressed(&mut candidate, suppressed, from, to);
        }
        (candidate != alias && self.has_oto(&candidate, tone)).then_some(candidate)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

pub struct SpanishSyllableBased {
    state: SyllableBasedState,
    dictionary_replacements: HashMap<String, String>,
    initial_cc: Vec<String>,
    not_clusters: Vec<String>,
    burst_consonants: Vec<String>,
    seseo: Vec<(String, String)>,
    semivowel_fallback: Vec<(String, String)>,
    ene_fallback: Vec<(String, String)>,
    is_seseo: bool,
    is_semivowel_fallback: bool,
    is_ene_fallback: bool,
}

impl Default for SpanishSyllableBased {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,i,o,u", ',');
        state.consonants = split_list("b,ch,d,dz,f,g,h,hh,j,k,l,ll,m,n,nh,p,r,rr,s,sh,t,ts,w,y,z,zz,zh,I,U", ',');
        SpanishSyllableBased {
            state,
            dictionary_replacements: replacement_map(
                "a=a;e=e;i=i;o=o;u=u;b=b;ch=ch;d=d;f=f;g=g;gn=nh;k=k;l=l;ll=j;m=m;n=n;p=p;r=r;rr=rr;s=s;t=t;w=w;x=h;y=y;z=z;I=I;U=U;B=b;D=d;G=g;Y=y",
                ';',
            ),
            initial_cc: split_list(
                "bl,bly,blw,br,bry,brw,by,bw,dr,dry,drw,dy,dw,fl,fly,flw,fr,fry,frw,fy,fw,gl,gly,glw,gr,gry,grw,gy,gw,kl,kly,klw,kr,kry,krw,ky,kw,\
                 pl,ply,plw,pr,pry,prw,py,pw,tl,tly,tlw,tr,try,trw,ty,tw,chy,chw,hy,hw,jy,jw,ly,lw,my,mw,ny,nw,ry,rw,sy,sw,vy,vw,zy,zw,nhy,nhw,rry,rrw,ts",
                ',',
            ),
            not_clusters: split_list("dz,hh,ll,nh,sh,zz,zh,th,ng", ','),
            burst_consonants: split_list("ch,dz,j,k,p,t,ts,r", ','),
            seseo: replacement_pairs("z=s", ';'),
            semivowel_fallback: replacement_pairs(
                "jya=ja;jye=je;jyo=jo;jyu=ju;chya=cha;chye=che;chyo=cho;chyu=chu;nhya=nha;nhye=nhe;nhyo=nho;nhyu=nhu;\
                 nhwa=nua;nhwe=nue;nhwi=nui;nhwo=nuo;ya=ia;ye=ie;yo=io;yu=iu;wa=ua;we=ue;wi=ui;wo=uo",
                ';',
            ),
            ene_fallback: replacement_pairs(
                "nhya=nya;nhye=nye;nhyo=nyo;nhyu=nyu;nhwa=nwa;nhwe=nwe;nhwi=nwi;nhwo=nwo;nha=nya;nhe=nye;nyi=ni;nhi=nyi;nho=nyo;nhu=nyu;\
                 a nh=a n;e nh=e n;i nh=i n;o nh=o n;u nh=u n;n nh=n n;l nh=l n;m nh=m n",
                ';',
            ),
            is_seseo: false,
            is_semivowel_fallback: false,
            is_ene_fallback: false,
        }
    }
}

pub fn spanish_syllable_based_phonemizer() -> SyllableBasedPhonemizer<SpanishSyllableBased> {
    SyllableBasedPhonemizer(SpanishSyllableBased::default())
}

impl SpanishSyllableBased {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    /// `HasOto(alias, tone) || HasOto(ValidateAlias(alias), tone)`.
    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias), tone)
    }

    fn is_initial_cluster(&self, cluster: &str) -> bool {
        self.initial_cc.iter().any(|c| c == cluster) || self.initial_cc.contains(&self.va(cluster))
    }

    fn is_not_cluster(&self, cluster: &str) -> bool {
        self.not_clusters.iter().any(|c| c == cluster) || self.not_clusters.contains(&self.va(cluster))
    }
}

impl SyllableBased for SpanishSyllableBased {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_es.txt".to_string())
    }

    fn load_base_dictionary(&self) -> G2pRef {
        let g2ps = singer_yaml_dictionary(self, "es-syl.yaml").into_iter().chain([spanish_g2p()]).collect();
        Arc::new(G2pFallbacks::new(g2ps))
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let prev_v = &syllable.prev_v;
        let cc = &syllable.cc;
        let v = &syllable.v;
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;

        let rv = format!("- {v}");
        let vv1 = format!("{prev_v} {v}");
        let vv2 = format!("{prev_v}{v}");

        if !self.has_oto(&format!("z{v}"), tone) && !self.has_oto(&format!("- z{v}"), tone) {
            self.is_seseo = true;
        }
        // C# interpolates the consonant count here, not a consonant.
        let semivowel_probe = format!("{}y{v}", cc.len());
        if !self.has_oto(&semivowel_probe, vowel_tone) && !self.has_oto(&format!("- {semivowel_probe}"), vowel_tone) {
            self.is_semivowel_fallback = true;
        }
        if !self.has_oto(&format!("nh{v}"), vowel_tone) && !self.has_oto(&format!("- nh{v}"), vowel_tone) {
            self.is_ene_fallback = true;
        }

        let base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(if self.has_oto(&rv, vowel_tone) { rv } else { v.clone() });
        } else if syllable.is_vv() {
            base_phoneme = if self.can_make_alias_extension(&syllable) {
                None
            } else if self.has_oto(&vv1, vowel_tone) {
                Some(vv1)
            } else if self.has_oto(&vv2, vowel_tone) {
                Some(vv2)
            } else {
                Some(v.clone())
            };
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("- {}{v}", cc[0]);
            base_phoneme = Some(if self.has(&rcv, vowel_tone) { rcv } else { format!("{}{v}", cc[0]) });
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let cluster = cc.concat();
            let rccv = format!("- {cluster}{v}");
            let ccv = format!("{cluster}{v}");
            let crv = format!("{} {v}", cc[cc.len() - 1]);
            if self.has(&rccv, vowel_tone) && self.is_initial_cluster(&cluster) {
                base_phoneme = Some(rccv);
                last_c = 0;
            } else if !self.has(&rccv, vowel_tone) && self.has(&ccv, vowel_tone) && self.is_initial_cluster(&cluster) {
                base_phoneme = Some(ccv);
                last_c = 0;
            } else {
                let validated_crv = self.va(&crv);
                base_phoneme = Some(if self.has_oto(&validated_crv, vowel_tone) {
                    validated_crv
                } else {
                    format!("{}{v}", cc[cc.len() - 1])
                });
                for i in (2..=cc.len()).rev() {
                    let cc1 = joined(cc, 0, i);
                    let rcc = format!("- {cc1}");
                    if self.is_initial_cluster(&cc1) {
                        let targets = [rcc.clone(), self.va(&rcc), cc1.clone(), self.va(&cc1)];
                        if self.try_add_phoneme(&mut phonemes, tone, &targets) {
                            first_c = i as isize - 1;
                            break;
                        }
                    }
                }
                if phonemes.is_empty() {
                    let rc = format!("- {}", cc[0]);
                    self.try_add_phoneme(&mut phonemes, tone, &[rc.clone(), self.va(&rc)]);
                }
            }
        } else {
            let cluster = cc.concat();
            let vcv = format!("{prev_v} {}{v}", cc[0]);
            let vccv = format!("{prev_v} {cluster}{v}");
            if self.has(&vcv, vowel_tone) && syllable.is_vcv_with_one_consonant() {
                base_phoneme = Some(vcv);
            } else if self.has(&vccv, vowel_tone)
                && syllable.is_vcv_with_more_than_one_consonant()
                && self.is_initial_cluster(&cluster)
            {
                base_phoneme = Some(vccv);
                last_c = 0;
            } else {
                let cv = format!("{}{v}", cc[cc.len() - 1]);
                let crv = format!("{} {v}", cc[cc.len() - 1]);
                let mut base = if self.has(&cv, vowel_tone) { cv } else { crv };
                if cc.len() as isize - first_c > 1 {
                    let mut i = first_c;
                    while i < last_c {
                        let iu = i as usize;
                        let rest = joined(cc, iu, usize::MAX);
                        let ccv = format!("{rest}{v}");
                        let ccv2 = format!("{}{v}", cc[iu..].join(" "));
                        let ccv3 = format!("{} {rest}{v}", cc[0]);
                        if self.has(&ccv, vowel_tone) && self.is_initial_cluster(&rest) {
                            last_c = i;
                            base = ccv;
                            break;
                        } else if self.has(&ccv2, vowel_tone) {
                            last_c = i;
                            base = ccv2;
                            break;
                        } else if self.has(&ccv3, vowel_tone) && self.is_initial_cluster(&rest) {
                            last_c = i;
                            base = ccv3;
                            break;
                        }
                        i += 1;
                    }
                }
                base_phoneme = Some(base);

                // The body of the C# loop around these checks does not depend on its index: one pass is equivalent.
                let vc1 = format!("{prev_v} {}", cc[0]);
                let vc2 = format!("{prev_v}{}", cc[0]);
                let first_two = joined(cc, 0, 2);
                let vcc = format!("{prev_v} {first_two}");
                let vcc2 = format!("{prev_v}{first_two}");
                let first_two_clusters = !self.is_not_cluster(&first_two);
                if self.has_oto(&self.va(&vcc), tone) && first_two_clusters {
                    phonemes.push(Some(vcc));
                    first_c = 1;
                } else if self.has(&vcc2, tone) && first_two_clusters {
                    phonemes.push(Some(vcc2));
                    first_c = 1;
                } else if self.has(&vc1, tone) {
                    phonemes.push(Some(vc1));
                } else if self.has(&vc2, tone) {
                    phonemes.push(Some(vc2));
                }
            }
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let mut cc1 = format!("{}{}", cc[iu], cc[iu + 1]);
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = format!("{} {}", cc[iu], cc[iu + 1]);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if i + 1 < last_c {
                let mut cc2 = format!("{}{}", cc[iu + 1], cc[iu + 2]);
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = format!("{} {}", cc[iu + 1], cc[iu + 2]);
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if self.has(&cc1, tone) && self.has(&cc2, tone) {
                    phonemes.push(Some(cc1));
                } else if !self.try_add_phoneme(&mut phonemes, tone, &[cc1.clone(), self.va(&cc1)]) {
                    self.try_add_phoneme(&mut phonemes, tone, &[cc[iu].clone(), self.va(&cc[iu])]);
                }
            } else {
                self.try_add_phoneme(&mut phonemes, tone, &[cc1, cc[iu].clone(), self.va(&cc[iu])]);
            }
            i += 1;
        }

        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let v = &ending.prev_v;
        let tone = ending.tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;

        if ending.is_ending_v() {
            self.try_add_phoneme(&mut phonemes, tone, &[format!("{v} -"), format!("{v}-"), format!("{v} R")]);
        } else if ending.is_ending_vc_with_one_consonant() {
            let c = &cc[0];
            let vcr = format!("{v} {c}-");
            let vcr2 = format!("{v}{c}-");
            let vc = format!("{v} {c}");
            let vc2 = format!("{v}{c}");
            if self.has(&vcr, tone) {
                phonemes.push(Some(vcr));
            } else if self.has(&vcr2, tone) {
                phonemes.push(Some(vcr2));
            } else {
                if self.has(&vc, tone) {
                    phonemes.push(Some(vc));
                } else if self.has(&vc2, tone) {
                    phonemes.push(Some(vc2));
                }
                let validated = self.va(c);
                let is_burst = self.burst_consonants.contains(c) || self.burst_consonants.contains(&validated);
                let targets = if is_burst {
                    vec![format!("{c} -"), format!("{validated} -"), c.clone(), validated]
                } else {
                    vec![
                        format!("{c} -"),
                        format!("{validated} -"),
                        format!("{c}-"),
                        format!("{validated}-"),
                        format!("{c} R"),
                        format!("{validated} R"),
                    ]
                };
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            }
        } else {
            let first_two = joined(cc, 0, 2);
            let first_two_clusters = !self.is_not_cluster(&first_two);
            // The C# loop always leaves on its first iteration.
            let vcc = format!("{v} {first_two}-");
            let vcc3 = format!("{v}{first_two}");
            let vcc2 = format!("{v} {first_two}");
            let vcc4 = format!("{v}{}-", cc[..2].join(" "));
            let vc = format!("{v} {}", cc[0]);
            let vc2 = format!("{v}{}", cc[0]);
            if self.has(&vcc, tone) && last_c == 1 && first_two_clusters {
                phonemes.push(Some(vcc));
                first_c = 1;
            } else if self.has(&vcc2, tone) && first_two_clusters {
                phonemes.push(Some(vcc2));
                first_c = 1;
            } else if self.has(&vcc3, tone) && first_two_clusters {
                phonemes.push(Some(vcc3));
                first_c = 1;
            } else if self.has(&vcc4, tone) && last_c == 1 && first_two_clusters {
                phonemes.push(Some(vcc4));
                first_c = 1;
            } else if self.has(&vc, tone) {
                phonemes.push(Some(vc));
            } else {
                self.try_add_phoneme(&mut phonemes, tone, &[vc2.clone(), self.va(&vc2)]);
            }

            let with_validated = |this: &Self, aliases: &[String]| -> Vec<String> {
                aliases.iter().flat_map(|a| [a.clone(), this.va(a)]).collect()
            };
            let mut i = first_c;
            while i < last_c {
                let iu = i as usize;
                let (c1, c2) = (&cc[iu], &cc[iu + 1]);
                let mut cc1 = format!("{c1} {c2}");
                if iu + 2 < cc.len() {
                    let c3 = &cc[iu + 2];
                    let mut cc2 = format!("{c2} {c3}");
                    if !self.has_oto(&cc1, tone) {
                        cc1 = self.va(&cc1);
                    }
                    if !self.has_oto(&cc1, tone) && !self.is_not_cluster(&format!("{c1}{c2}")) {
                        cc1 = format!("{c1}{c2}");
                    }
                    if !self.has_oto(&cc1, tone) {
                        cc1 = self.va(&cc1);
                    }
                    if !self.has_oto(&cc2, tone) {
                        cc2 = self.va(&cc2);
                    }
                    if !self.has_oto(&cc2, tone) {
                        cc2 = format!("{c2}{c3}");
                    }
                    if !self.has_oto(&cc2, tone) {
                        cc2 = self.va(&cc2);
                    }
                    let spaced_end = format!("{c2} {c3}-");
                    let joined_end = format!("{c2}{c3}-");
                    let has_spaced_end = self.has(&spaced_end, tone);
                    let has_joined_end = self.has(&joined_end, tone);
                    if (self.has_oto(&cc1, tone) && (self.has_oto(&cc2, tone) || has_spaced_end)) || has_joined_end {
                        phonemes.push(Some(cc1));
                    } else if self.has_oto(c1, tone)
                        || (self.has_oto(&self.va(c1), tone) && (self.has_oto(&cc2, tone) || has_spaced_end || has_joined_end))
                    {
                        phonemes.push(Some(c1.clone()));
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[spaced_end, joined_end])) {
                        i += 1;
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[format!("{c2}{c3}")])) {
                        i += 1;
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[cc1.clone()])) {
                        i += 1;
                    } else {
                        self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[c1.clone(), format!("{c1} -")]));
                        self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[c2.clone(), format!("{c2} -")]));
                        i += 1;
                    }
                } else {
                    if !self.has_oto(&cc1, tone) {
                        cc1 = self.va(&cc1);
                    }
                    if !self.has_oto(&cc1, tone) {
                        cc1 = format!("{c1}{c2}");
                    }
                    if !self.has_oto(&cc1, tone) {
                        cc1 = self.va(&cc1);
                    }
                    let c2_end = with_validated(self, &[format!("{c2} -"), c2.clone()]);
                    if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[format!("{c1} {c2}-"), format!("{c1}{c2}-")])) {
                        i += 1;
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[cc1.clone()])) {
                        self.try_add_phoneme(&mut phonemes, tone, &c2_end);
                        i += 1;
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[format!("{c1}{c2}")])) {
                        self.try_add_phoneme(&mut phonemes, tone, &c2_end);
                        i += 1;
                    } else {
                        self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, &[c1.clone(), format!("{c1} -")]));
                        self.try_add_phoneme(&mut phonemes, tone, &c2_end);
                        i += 1;
                    }
                }
                i += 1;
            }
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let mut candidate = alias.to_string();
        let apply_table = |table: &[(String, String)], candidate: &mut String| {
            let mut sorted: Vec<&(String, String)> = table.iter().collect();
            sorted.sort_by_key(|(from, _)| std::cmp::Reverse(from.chars().count()));
            for (from, to) in sorted {
                replace_unless_suppressed(candidate, suppressed, from, to);
            }
        };
        if self.is_seseo {
            apply_table(&self.seseo, &mut candidate);
        }
        if self.is_semivowel_fallback {
            apply_table(&self.semivowel_fallback, &mut candidate);
        }
        if self.is_ene_fallback {
            apply_table(&self.ene_fallback, &mut candidate);
        }
        for (from, to) in [("I", "i"), ("U", "u"), ("ks", "x")] {
            replace_unless_suppressed(&mut candidate, suppressed, from, to);
        }
        if candidate == "r" && !suppressed.contains("r") {
            candidate = "rr".to_string();
        }
        if candidate == "ch" && !suppressed.contains("ch") {
            candidate = "tch".to_string();
        }
        (candidate != alias && self.has_oto(&candidate, tone)).then_some(candidate)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

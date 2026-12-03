//! English phonemizers.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use openutau_core::api::PhonemizerContext;
use openutau_core::ustx::SingerRef;

use crate::base::phoneme_based::{parse_vowel_fallbacks, AliasStyle, PhonemeBased, PhonemeBasedPhonemizer};
use crate::data;
use crate::g2p::{arpabet_g2p, G2pDictionary, G2pFallbacks, G2pRef};

fn load_dictionary(path: &Path) -> anyhow::Result<G2pRef> {
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let mut builder = G2pDictionary::builder();
    builder.load(&text)?;
    Ok(Arc::new(builder.build()))
}

/// The plugin folder dictionary (created from `template` when missing), then the singer's, then `base`.
pub(crate) fn load_yaml_g2ps(
    file_name: &str,
    template: Option<&[u8]>,
    singer: Option<&SingerRef>,
    ctx: &PhonemizerContext,
    base: G2pRef,
) -> G2pRef {
    let mut g2ps = Vec::new();
    let plugin_dir = &ctx.plugin_dir;
    if !plugin_dir.as_os_str().is_empty() {
        let path = plugin_dir.join(file_name);
        if let (false, Some(template)) = (path.exists(), template) {
            let written = std::fs::create_dir_all(plugin_dir).and_then(|_| std::fs::write(&path, template));
            if let Err(e) = written {
                log::error!("Failed to write {}: {e}", path.display());
            }
        }
        if path.exists() {
            match load_dictionary(&path) {
                Ok(g2p) => g2ps.push(g2p),
                Err(e) => log::error!("Failed to load {}: {e:#}", path.display()),
            }
        }
    }
    if let Some(singer) = singer.filter(|s| s.found() && s.loaded()) {
        let file = Path::new(&singer.location()).join(file_name);
        if file.exists() {
            match load_dictionary(&file) {
                Ok(g2p) => g2ps.push(g2p),
                Err(e) => log::error!("Failed to load {}: {e:#}", file.display()),
            }
        }
    }
    g2ps.push(base);
    Arc::new(G2pFallbacks::new(g2ps))
}

#[derive(Default)]
pub struct Arpasing;

impl PhonemeBased for Arpasing {
    const STYLE: AliasStyle = AliasStyle::LatinDiphone;

    fn load_g2p(&self, singer: Option<&SingerRef>, ctx: &PhonemizerContext) -> G2pRef {
        load_yaml_g2ps("arpasing.yaml", Some(data::ARPASING_TEMPLATE), singer, ctx, arpabet_g2p())
    }

    fn load_vowel_fallbacks(&self) -> HashMap<String, Vec<String>> {
        parse_vowel_fallbacks("aa=ah,ae;ae=ah,aa;ah=aa,ae;ao=ow;ow=ao;eh=ae;ih=iy;iy=ih;uh=uw;uw=uh;aw=ao")
    }
}

pub type ArpasingPhonemizer = PhonemeBasedPhonemizer<Arpasing>;

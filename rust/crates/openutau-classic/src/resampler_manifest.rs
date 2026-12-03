use std::path::Path;

use anyhow::Result;
use indexmap::IndexMap;
use openutau_core::ustx::UExpressionDescriptor;
use serde::Deserialize;

/// A resampler's yaml manifest: the expressions it supports and extra per-sample files it uses.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ResamplerManifest {
    /// Keyed by lower-cased abbreviation.
    pub expressions: IndexMap<String, UExpressionDescriptor>,
    #[serde(deserialize_with = "openutau_core::util::yaml_bool::deserialize")]
    pub expression_filter: bool,
    pub files: Vec<String>,
}

impl ResamplerManifest {
    pub fn load(path: &Path) -> Result<ResamplerManifest> {
        let text = std::fs::read_to_string(path)?;
        Self::parse(text.strip_prefix('\u{feff}').unwrap_or(&text))
    }

    /// Keys differing only in case keep the first entry.
    pub fn parse(text: &str) -> Result<ResamplerManifest> {
        let mut manifest: ResamplerManifest = serde_yaml::from_str::<Option<ResamplerManifest>>(text)?.unwrap_or_default();
        let mut expressions = IndexMap::new();
        for (key, descriptor) in manifest.expressions {
            expressions.entry(key.to_lowercase()).or_insert(descriptor);
        }
        manifest.expressions = expressions;
        Ok(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_keys_are_lower_cased_keeping_first() {
        let manifest = ResamplerManifest::parse(
            "expressions:\n  Gen:\n    name: first\n    abbr: gen\n  gen:\n    name: second\n    abbr: gen\nfiles:\n- .rudb\n",
        )
        .unwrap();

        assert_eq!(manifest.expressions.len(), 1);
        assert_eq!(manifest.expressions["gen"].name, "first");
        assert_eq!(manifest.files, vec![".rudb"]);
        assert!(!manifest.expression_filter);
    }
}

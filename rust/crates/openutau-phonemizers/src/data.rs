//! `OpenUtau.Plugin.Builtin.Data.Resources`: YAML templates written to the plugin folder on first use.

macro_rules! template {
    ($name:literal) => {
        include_bytes!(concat!("../../../../OpenUtau.Plugin.Builtin/Data/", $name))
    };
}

pub const ARPASING_TEMPLATE: &[u8] = template!("arpasing.template.yaml");
pub const EN_XSAMPA_TEMPLATE: &[u8] = template!("en-xsampa.template.yaml");
pub const DE_VCCV_TEMPLATE: &[u8] = template!("de_vccv.template.yaml");
pub const GERMAN_TEMPLATE: &[u8] = template!("german.template.yaml");
pub const NJOKIS_TEMPLATE: &[u8] = template!("njokis.template.yaml");
pub const ENVCCV_TEMPLATE: &[u8] = template!("envccv.template.yaml");
pub const EN_CPV_TEMPLATE: &[u8] = template!("en_cPv.template.yaml");
pub const FILIPINO_TEMPLATE: &[u8] = template!("filipino-template.yaml");
pub const EN2JA_TEMPLATE: &[u8] = template!("en2ja.template.yaml");
pub const FIL2JA_TEMPLATE: &[u8] = template!("fil2ja.template.yaml");

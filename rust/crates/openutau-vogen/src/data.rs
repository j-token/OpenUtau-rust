//! `Data.VogenRes`: the bundled Vogen models and the Cantonese dictionary.

pub const F0_MAN: &[u8] = include_bytes!("../../../../OpenUtau.Core/Vogen/Data/f0.man.onnx");
pub const G2P_MAN: &[u8] = include_bytes!("../../../../OpenUtau.Core/Vogen/Data/g2p.man.onnx");
pub const PO_MAN: &[u8] = include_bytes!("../../../../OpenUtau.Core/Vogen/Data/po.man.onnx");
pub const G2P_YUE: &[u8] = include_bytes!("../../../../OpenUtau.Core/Vogen/Data/g2p.yue.onnx");
pub const PO_YUE: &[u8] = include_bytes!("../../../../OpenUtau.Core/Vogen/Data/po.yue.onnx");
pub const YUE: &str = include_str!("../../../../OpenUtau.Core/Vogen/Data/yue.csv");

//! `Scaler`: the min-max scalers NNSVS saves as JSON, one line per feature.

use std::path::Path;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ScalerLine {
    pub xmin: f32,
    pub scale: f32,
}

impl ScalerLine {
    pub fn inverse_transform(&self, values: &mut [f32]) {
        for value in values {
            *value = *value / self.scale + self.xmin;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct Scaler(pub Vec<ScalerLine>);

impl Scaler {
    pub fn load(path: &Path, encoding: &'static encoding_rs::Encoding) -> anyhow::Result<Scaler> {
        Ok(serde_json::from_str(&crate::utils::read_text(path, encoding)?)?)
    }

    /// A row ends with the shorter of the row and the scaler.
    pub fn transformed(&self, rows: &[Vec<f32>]) -> Vec<Vec<f32>> {
        rows.iter().map(|row| self.0.iter().zip(row).map(|(line, &x)| (x - line.xmin) * line.scale).collect()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_scales_each_feature_and_inverse_undoes_it() {
        let scaler: Scaler = serde_json::from_str(r#"[{"xmin": 1, "scale": 2}, {"xmin": -1, "scale": 0.5}]"#).unwrap();

        let rows = scaler.transformed(&[vec![2.0, 3.0, 9.0]]);
        let mut values = vec![2.0, 4.0];
        scaler.0[0].inverse_transform(&mut values);

        assert_eq!(rows, vec![vec![2.0, 2.0]]);
        assert_eq!(values, vec![2.0, 3.0]);
    }
}

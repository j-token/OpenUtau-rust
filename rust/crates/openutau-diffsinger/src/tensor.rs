//! The named tensors DiffSinger passes to and gets from its models (C# `NamedOnnxValue` over a
//! `DenseTensor`), and the ONNX models that run them through `openutau_ml::onnx`.

use std::path::Path;

use anyhow::{anyhow, bail};
use openutau_ml::onnx::{self, OnnxRunnerChoice, SharedSession};
use ort::session::SessionInputValue;
use ort::value::{DynValue, TensorElementType};

#[derive(Clone, Debug, PartialEq)]
pub enum TensorData {
    Float(Vec<f32>),
    Int64(Vec<i64>),
    Bool(Vec<bool>),
}

impl TensorData {
    pub fn len(&self) -> usize {
        match self {
            TensorData::Float(values) => values.len(),
            TensorData::Int64(values) => values.len(),
            TensorData::Bool(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NamedTensor {
    pub name: String,
    pub shape: Vec<i64>,
    pub data: TensorData,
}

impl NamedTensor {
    pub fn float(name: &str, shape: &[i64], values: Vec<f32>) -> Self {
        NamedTensor { name: name.into(), shape: shape.to_vec(), data: TensorData::Float(values) }
    }

    pub fn int64(name: &str, shape: &[i64], values: Vec<i64>) -> Self {
        NamedTensor { name: name.into(), shape: shape.to_vec(), data: TensorData::Int64(values) }
    }

    pub fn boolean(name: &str, shape: &[i64], values: Vec<bool>) -> Self {
        NamedTensor { name: name.into(), shape: shape.to_vec(), data: TensorData::Bool(values) }
    }

    /// A `[1, n]` float row, the layout of every per-phone and per-frame input.
    pub fn float_row(name: &str, values: Vec<f32>) -> Self {
        Self::float(name, &[1, values.len() as i64], values)
    }

    pub fn int64_row(name: &str, values: Vec<i64>) -> Self {
        Self::int64(name, &[1, values.len() as i64], values)
    }

    pub fn bool_row(name: &str, values: Vec<bool>) -> Self {
        Self::boolean(name, &[1, values.len() as i64], values)
    }

    pub fn int64_scalar(name: &str, value: i64) -> Self {
        Self::int64(name, &[1], vec![value])
    }

    pub fn as_float(&self) -> anyhow::Result<&[f32]> {
        match &self.data {
            TensorData::Float(values) => Ok(values),
            _ => bail!("Tensor \"{}\" is not a float tensor.", self.name),
        }
    }

    pub fn as_bool(&self) -> anyhow::Result<&[bool]> {
        match &self.data {
            TensorData::Bool(values) => Ok(values),
            _ => bail!("Tensor \"{}\" is not a bool tensor.", self.name),
        }
    }

    /// `"(1, 2, 3)"`, C# `DiffSingerUtils.ShapeString`.
    pub fn shape_string(&self) -> String {
        let dims: Vec<String> = self.shape.iter().map(|d| d.to_string()).collect();
        format!("({})", dims.join(", "))
    }

    /// C# `DiffSingerUtils.ValidateShape`: -1 in `expected` accepts any length on that axis.
    pub fn has_shape(&self, expected: &[i64]) -> bool {
        self.shape.len() == expected.len() && self.shape.iter().zip(expected).all(|(&d, &e)| d == e || e == -1)
    }
}

/// The output of a run with the given name.
pub fn find<'a>(tensors: &'a [NamedTensor], name: &str) -> anyhow::Result<&'a NamedTensor> {
    tensors.iter().find(|t| t.name == name).ok_or_else(|| anyhow!("Sequence contains no matching element: \"{name}\""))
}

/// An inference session shared between threads.
pub struct OnnxModel {
    session: SharedSession,
    input_names: Vec<String>,
}

impl OnnxModel {
    /// C# `Onnx.getInferenceSession(bytes, runner)`.
    pub fn from_memory(model: &[u8], runner: OnnxRunnerChoice) -> anyhow::Result<OnnxModel> {
        Ok(Self::new(SharedSession::new(onnx::session_from_memory(model, runner)?)))
    }

    /// C# `Onnx.getInferenceSession(path)`.
    pub fn from_file(path: &Path, runner: OnnxRunnerChoice) -> anyhow::Result<OnnxModel> {
        Ok(Self::new(SharedSession::new(onnx::session_from_file(path, runner)?)))
    }

    fn new(session: SharedSession) -> OnnxModel {
        let input_names = session.lock().inputs().iter().map(|input| input.name().to_string()).collect();
        OnnxModel { session, input_names }
    }

    pub fn input_names(&self) -> &[String] {
        &self.input_names
    }

    /// C# `Onnx.VerifyInputNames`.
    pub fn verify_input_names(&self, inputs: &[NamedTensor]) -> anyhow::Result<()> {
        onnx::verify_input_names(&self.session.lock(), inputs.iter().map(|t| t.name.as_str()))
    }

    /// Runs the model; the outputs keep the model's output order.
    pub fn run(&self, inputs: &[NamedTensor]) -> anyhow::Result<Vec<NamedTensor>> {
        let values = inputs.iter().map(|t| Ok((t.name.clone(), to_ort(t)?))).collect::<anyhow::Result<Vec<(String, SessionInputValue)>>>()?;
        self.session.run(|session| {
            let outputs = session.run(values)?;
            outputs.iter().map(|(name, value)| from_ort(name, &value)).collect()
        })
    }
}

fn to_ort(tensor: &NamedTensor) -> anyhow::Result<SessionInputValue<'static>> {
    let shape: Vec<usize> = tensor.shape.iter().map(|&d| d as usize).collect();
    let value = match &tensor.data {
        TensorData::Float(values) => onnx::tensor(&shape, values.clone())?,
        TensorData::Int64(values) => onnx::tensor(&shape, values.clone())?,
        TensorData::Bool(values) => onnx::tensor(&shape, values.clone())?,
    };
    Ok(value.into())
}

fn from_ort(name: &str, value: &DynValue) -> anyhow::Result<NamedTensor> {
    let element_type = value.dtype().tensor_type().ok_or_else(|| anyhow!("Output \"{name}\" is not a tensor."))?;
    let shape = value.dtype().tensor_shape().map(|shape| shape.to_vec()).unwrap_or_default();
    let data = match element_type {
        TensorElementType::Float32 => TensorData::Float(onnx::extract(value)?),
        TensorElementType::Int64 => TensorData::Int64(onnx::extract(value)?),
        TensorElementType::Bool => TensorData::Bool(onnx::extract(value)?),
        other => bail!("Unsupported output type {other:?} of \"{name}\"."),
    };
    Ok(NamedTensor { name: name.into(), shape, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_match_with_dynamic_axes() {
        let tensor = NamedTensor::float("waveform", &[1, 512], vec![0.0; 512]);

        assert!(tensor.has_shape(&[1, -1]));
        assert!(!tensor.has_shape(&[2, -1]));
        assert!(!tensor.has_shape(&[-1]));
        assert_eq!(tensor.shape_string(), "(1, 512)");
    }
}

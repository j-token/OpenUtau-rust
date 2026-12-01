//! The float64 .npy files the ENUNU server exchanges with OpenUtau (NumSharp `np.Load` / `np.Save`).

use std::path::Path;

use anyhow::{bail, ensure, Context};

const MAGIC: &[u8] = b"\x93NUMPY";

pub struct Array {
    pub shape: Vec<usize>,
    pub data: Vec<f64>,
}

fn header_value<'a>(header: &'a str, key: &str) -> anyhow::Result<&'a str> {
    let start = header.find(&format!("'{key}'")).with_context(|| format!("npy header has no {key}"))?;
    let rest = header[start + key.len() + 2..].trim_start();
    Ok(rest.strip_prefix(':').context("malformed npy header")?.trim_start())
}

fn parse_shape(header: &str) -> anyhow::Result<Vec<usize>> {
    let value = header_value(header, "shape")?;
    let inner = value.strip_prefix('(').and_then(|v| v.split(')').next()).context("malformed npy shape")?;
    inner.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| Ok(s.parse()?)).collect()
}

pub fn parse(bytes: &[u8]) -> anyhow::Result<Array> {
    ensure!(bytes.len() >= 10 && bytes.starts_with(MAGIC), "not an npy file");
    let (header_len, header_start) = match bytes[6] {
        1 => (u16::from_le_bytes([bytes[8], bytes[9]]) as usize, 10),
        2 | 3 => {
            ensure!(bytes.len() >= 12, "not an npy file");
            (u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize, 12)
        }
        version => bail!("unsupported npy version {version}"),
    };
    let data_start = header_start + header_len;
    ensure!(bytes.len() >= data_start, "truncated npy header");
    let header = std::str::from_utf8(&bytes[header_start..data_start])?;
    let descr = header_value(header, "descr")?;
    ensure!(descr.starts_with("'<f8'"), "unsupported npy dtype {descr}");
    ensure!(header_value(header, "fortran_order")?.starts_with("False"), "fortran-ordered npy is not supported");
    let shape = parse_shape(header)?;
    let count: usize = shape.iter().product();
    let body = &bytes[data_start..];
    ensure!(body.len() >= count * 8, "truncated npy data");
    let data = body.chunks_exact(8).take(count).map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect();
    Ok(Array { shape, data })
}

pub fn load(path: &Path) -> anyhow::Result<Array> {
    parse(&std::fs::read(path)?).with_context(|| format!("failed to read {}", path.display()))
}

pub fn load_1d(path: &Path) -> anyhow::Result<Vec<f64>> {
    let array = load(path)?;
    ensure!(array.shape.len() == 1, "{} is not one-dimensional", path.display());
    Ok(array.data)
}

/// Rows of a two-dimensional array, flattened, and the row length.
pub fn load_2d(path: &Path) -> anyhow::Result<(Vec<f64>, usize)> {
    let array = load(path)?;
    ensure!(array.shape.len() == 2, "{} is not two-dimensional", path.display());
    Ok((array.data, array.shape[1]))
}

pub fn save_1d(path: &Path, values: &[f64]) -> anyhow::Result<()> {
    let mut header = format!("{{'descr': '<f8', 'fortran_order': False, 'shape': ({},), }}", values.len());
    while (MAGIC.len() + 4 + header.len() + 1) % 64 != 0 {
        header.push(' ');
    }
    header.push('\n');
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&[1, 0]);
    bytes.extend_from_slice(&(header.len() as u16).to_le_bytes());
    bytes.extend_from_slice(header.as_bytes());
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_vectors_load_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f0.npy");

        save_1d(&path, &[0.0, 220.5, 441.0]).unwrap();

        assert_eq!(load_1d(&path).unwrap(), vec![0.0, 220.5, 441.0]);
        assert_eq!(std::fs::read(&path).unwrap().len() % 8, 0);
    }

    #[test]
    fn matrices_keep_their_row_length() {
        let header = "{'descr': '<f8', 'fortran_order': False, 'shape': (2, 3), }\n";
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&[1, 0]);
        bytes.extend_from_slice(&(header.len() as u16).to_le_bytes());
        bytes.extend_from_slice(header.as_bytes());
        for value in [1.0f64, 2.0, 3.0, 4.0, 5.0, 6.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }

        let array = parse(&bytes).unwrap();

        assert_eq!(array.shape, vec![2, 3]);
        assert_eq!(array.data[5], 6.0);
    }

    #[test]
    fn float32_files_are_rejected() {
        let header = "{'descr': '<f4', 'fortran_order': False, 'shape': (1,), }\n";
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&[1, 0]);
        bytes.extend_from_slice(&(header.len() as u16).to_le_bytes());
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend_from_slice(&1f32.to_le_bytes());

        assert!(parse(&bytes).is_err());
    }
}

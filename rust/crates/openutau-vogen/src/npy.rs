//! The NumPy `.npy` files of the f0 cache, `float32` vectors as NumSharp's `np.Save` and
//! `np.Load<float[]>` handle them.

use std::path::Path;

const MAGIC: &[u8] = b"\x93NUMPY";

pub fn save_f32(path: &Path, values: &[f32]) -> anyhow::Result<()> {
    let mut header = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({},), }}", values.len());
    let unpadded = MAGIC.len() + 2 + 2 + header.len() + 1;
    header.push_str(&" ".repeat((16 - unpadded % 16) % 16));
    header.push('\n');

    let mut bytes = Vec::with_capacity(unpadded + values.len() * 4 + 16);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&[1, 0]);
    bytes.extend_from_slice(&(header.len() as u16).to_le_bytes());
    bytes.extend_from_slice(header.as_bytes());
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

pub fn load_f32(path: &Path) -> anyhow::Result<Vec<f32>> {
    let bytes = std::fs::read(path)?;
    anyhow::ensure!(bytes.len() >= 10 && bytes.starts_with(MAGIC), "{} is not a npy file", path.display());
    let (header_len, header_start) = match bytes[6] {
        1 => (u16::from_le_bytes([bytes[8], bytes[9]]) as usize, 10),
        _ => {
            anyhow::ensure!(bytes.len() >= 12, "{} is not a npy file", path.display());
            (u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize, 12)
        }
    };
    let data_start = header_start + header_len;
    anyhow::ensure!(bytes.len() >= data_start, "{} has a truncated header", path.display());
    let header = String::from_utf8_lossy(&bytes[header_start..data_start]);
    anyhow::ensure!(header.contains("'<f4'"), "{} does not hold float32 values: {header}", path.display());
    Ok(bytes[data_start..].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_vector_loads_back_with_an_aligned_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f0.npy");

        save_f32(&path, &[0.0, 220.5, -1.0]).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!((bytes.len() - 12) % 16, 0);
        assert_eq!(load_f32(&path).unwrap(), vec![0.0, 220.5, -1.0]);
    }
}

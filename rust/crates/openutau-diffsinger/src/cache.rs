//! `DiffSingerCache.cs`: model outputs cached on disk under a hash of the model and its inputs.
//! The byte layout is .NET `BinaryWriter`'s, so hashes and files are shared with OpenUtau.

use std::cmp::Ordering;
use std::path::PathBuf;

use anyhow::{bail, Context};
use openutau_core::util::path_manager::PathManager;
use xxhash_rust::xxh64::xxh64;

use crate::tensor::{NamedTensor, TensorData};

const FORMAT_HEADER: &str = "TENSORCACHE";

/// ONNX `TensorElementType` codes.
const ELEMENT_FLOAT: i32 = 1;
const ELEMENT_INT64: i32 = 7;
const ELEMENT_BOOL: i32 = 9;

pub struct DiffSingerCache {
    hash: u64,
    filename: String,
}

impl DiffSingerCache {
    pub fn new(identifier: u64, inputs: &[NamedTensor]) -> DiffSingerCache {
        let mut sorted: Vec<&NamedTensor> = inputs.iter().collect();
        sorted.sort_by(|a, b| invariant_culture_cmp(&a.name, &b.name));
        let mut bytes = identifier.to_le_bytes().to_vec();
        for tensor in sorted {
            serialize(&mut bytes, tensor);
        }
        let hash = xxh64(&bytes, 0);
        DiffSingerCache { hash, filename: format!("ds-{hash:016x}.tensorcache") }
    }

    pub fn hash(&self) -> u64 {
        self.hash
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn path(&self) -> PathBuf {
        PathManager::inst().cache_path.join(&self.filename)
    }

    /// `None` when there is no cache file, or when it is corrupt (it is then deleted). A file with
    /// a foreign header is an error, as in C#.
    pub fn load(&self) -> anyhow::Result<Option<Vec<NamedTensor>>> {
        let path = self.path();
        let Ok(bytes) = std::fs::read(&path) else {
            return Ok(None);
        };
        let mut reader = Reader { bytes: &bytes, position: 0 };
        if reader.string().ok().as_deref() != Some(FORMAT_HEADER) {
            bail!("[TensorCache] Unexpected file header in {}.", self.filename);
        }
        match read_tensors(&mut reader) {
            Ok(tensors) => Ok(Some(tensors)),
            Err(e) => {
                log::error!("[TensorCache] Exception encountered when deserializing cache file. Root exception message: {e}");
                self.delete();
                Ok(None)
            }
        }
    }

    pub fn delete(&self) {
        let path = self.path();
        if path.is_file() {
            if let Err(e) = std::fs::remove_file(&path) {
                log::error!("Failed to delete {}: {e}", path.display());
            }
        }
    }

    pub fn save(&self, outputs: &[NamedTensor]) -> anyhow::Result<()> {
        let mut bytes = Vec::new();
        write_string(&mut bytes, FORMAT_HEADER);
        bytes.extend((outputs.len() as i32).to_le_bytes());
        for tensor in outputs {
            serialize(&mut bytes, tensor);
        }
        let path = self.path();
        std::fs::write(&path, bytes).with_context(|| format!("Failed to write {}", path.display()))
    }
}

/// `StringComparer.InvariantCulture` for tensor names: ICU's root collation puts punctuation
/// before digits before letters and compares letters case-insensitively first.
fn invariant_culture_cmp(a: &str, b: &str) -> Ordering {
    fn primary(c: char) -> (u8, char) {
        if c.is_alphabetic() {
            (2, c.to_ascii_lowercase())
        } else if c.is_ascii_digit() {
            (1, c)
        } else {
            (0, c)
        }
    }
    let primary_order = a.chars().map(primary).cmp(b.chars().map(primary));
    primary_order.then_with(|| {
        let lower_first = |c: char| (c.is_uppercase(), c);
        a.chars().map(lower_first).cmp(b.chars().map(lower_first))
    })
}

fn serialize(bytes: &mut Vec<u8>, tensor: &NamedTensor) {
    write_string(bytes, &tensor.name);
    let element_type = match tensor.data {
        TensorData::Float(_) => ELEMENT_FLOAT,
        TensorData::Int64(_) => ELEMENT_INT64,
        TensorData::Bool(_) => ELEMENT_BOOL,
    };
    bytes.extend(element_type.to_le_bytes());
    bytes.extend((tensor.shape.len() as i32).to_le_bytes());
    for &dim in &tensor.shape {
        bytes.extend((dim as i32).to_le_bytes());
    }
    bytes.extend((tensor.data.len() as i32).to_le_bytes());
    match &tensor.data {
        TensorData::Float(values) => values.iter().for_each(|v| bytes.extend(v.to_le_bytes())),
        TensorData::Int64(values) => values.iter().for_each(|v| bytes.extend(v.to_le_bytes())),
        TensorData::Bool(values) => bytes.extend(values.iter().map(|&v| v as u8)),
    }
}

/// `BinaryWriter.Write(string)`: a 7-bit encoded byte length, then UTF-8.
fn write_string(bytes: &mut Vec<u8>, text: &str) {
    let mut length = text.len() as u32;
    while length >= 0x80 {
        bytes.push((length as u8) | 0x80);
        length >>= 7;
    }
    bytes.push(length as u8);
    bytes.extend(text.as_bytes());
}

fn read_tensors(reader: &mut Reader) -> anyhow::Result<Vec<NamedTensor>> {
    let count = reader.i32()?;
    (0..count).map(|_| read_tensor(reader)).collect()
}

fn read_tensor(reader: &mut Reader) -> anyhow::Result<NamedTensor> {
    let name = reader.string()?;
    let element_type = reader.i32()?;
    let rank = reader.i32()?;
    let shape = (0..rank).map(|_| reader.i32().map(i64::from)).collect::<anyhow::Result<Vec<i64>>>()?;
    let size = usize::try_from(reader.i32()?)?;
    let data = match element_type {
        ELEMENT_FLOAT => TensorData::Float(reader.take(size * 4)?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()),
        ELEMENT_INT64 => TensorData::Int64(reader.take(size * 8)?.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect()),
        ELEMENT_BOOL => TensorData::Bool(reader.take(size)?.iter().map(|&b| b != 0).collect()),
        other => bail!("[TensorCache] Unsupported tensor element type: {other}."),
    };
    Ok(NamedTensor { name, shape, data })
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> anyhow::Result<&'a [u8]> {
        let end = self.position.checked_add(count).filter(|&end| end <= self.bytes.len());
        let Some(end) = end else {
            bail!("Unable to read beyond the end of the stream.");
        };
        let slice = &self.bytes[self.position..end];
        self.position = end;
        Ok(slice)
    }

    fn i32(&mut self) -> anyhow::Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn string(&mut self) -> anyhow::Result<String> {
        let mut length = 0usize;
        let mut shift = 0;
        loop {
            let byte = self.take(1)?[0];
            length |= ((byte & 0x7f) as usize) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 28 {
                bail!("Too many bytes in what should have been a 7-bit encoded integer.");
            }
        }
        Ok(String::from_utf8(self.take(length)?.to_vec())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_with_underscores_before_letters_and_digits() {
        let mut names = vec!["word_dur", "tokens", "word_div", "f0", "ph_dur", "pitch", "spk_embed", "speedup", "x_masks"];

        names.sort_by(|a, b| invariant_culture_cmp(a, b));

        assert_eq!(names, vec!["f0", "ph_dur", "pitch", "speedup", "spk_embed", "tokens", "word_div", "word_dur", "x_masks"]);
    }

    #[test]
    fn strings_are_written_with_a_seven_bit_length() {
        let mut bytes = Vec::new();

        write_string(&mut bytes, &"a".repeat(200));

        assert_eq!(&bytes[..2], &[0xc8, 0x01]);
        assert_eq!(bytes.len(), 202);
    }
}

//! The byte layout of .NET `BinaryWriter`, hashed with xxHash like the C# cache keys, so cache
//! file names stay the same as the original's.

#[derive(Default)]
pub(crate) struct HashWriter {
    bytes: Vec<u8>,
}

impl HashWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// `BinaryWriter.Write(string)`: a 7-bit encoded UTF-8 byte length, then the bytes.
    pub fn string(&mut self, value: &str) {
        let mut length = value.len() as u32;
        while length >= 0x80 {
            self.bytes.push((length as u8) | 0x80);
            length >>= 7;
        }
        self.bytes.push(length as u8);
        self.bytes.extend_from_slice(value.as_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn f32(&mut self, value: f32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn f64(&mut self, value: f64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub fn bool(&mut self, value: bool) {
        self.bytes.push(value as u8);
    }

    pub fn digest(&self) -> u64 {
        xxhash_rust::xxh64::xxh64(&self.bytes, 0)
    }
}

pub(crate) fn xxh32_hex(text: &str) -> String {
    format!("{:08x}", xxhash_rust::xxh32::xxh32(text.as_bytes(), 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_strings_get_a_multi_byte_length_prefix() {
        let mut writer = HashWriter::new();

        writer.string(&"a".repeat(200));

        assert_eq!(&writer.bytes[..2], &[0xc8, 0x01]);
        assert_eq!(writer.bytes.len(), 202);
    }
}

//! `OpenUtau.Core.Util.Zip` for in-memory archives.

use std::io::{Cursor, Read};

fn open(data: &[u8]) -> anyhow::Result<zip::ZipArchive<Cursor<&[u8]>>> {
    Ok(zip::ZipArchive::new(Cursor::new(data))?)
}

/// Bytes of an entry, `None` when the archive has no such entry.
pub fn extract_bytes(data: &[u8], key: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let mut archive = open(data)?;
    let mut entry = match archive.by_name(key) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// An entry decoded as UTF-8, `None` when missing.
pub fn extract_text(data: &[u8], key: &str) -> anyhow::Result<Option<String>> {
    Ok(extract_bytes(data, key)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

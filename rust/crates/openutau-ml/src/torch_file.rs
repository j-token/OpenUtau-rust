//! One float tensor in PyTorch's `torch.save` format (C# `Format/TorchFile.cs`): a stored zip with a
//! protocol 2 pickle (`data.pkl`) that rebuilds the tensor from a raw little-endian storage
//! (`data/0`). Reads what `torch.save` writes, including views with a storage offset and strides,
//! and writes files `torch.load` (`weights_only` too) accepts.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use anyhow::{anyhow, bail, ensure, Context};
use rand::Rng;

const ALIGNMENT: usize = 64;

/// A float32, float16 or float64 tensor as float32, row-major, with its shape.
pub fn read_float_tensor(path: &Path) -> anyhow::Result<(Vec<f32>, Vec<usize>)> {
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
    let pkl_name = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|name| name.ends_with("/data.pkl"))
        .map(|name| name.into_owned())
        .ok_or_else(|| anyhow!("No data.pkl in the torch file."))?;
    let prefix = &pkl_name[..pkl_name.len() - "data.pkl".len()];
    if let Ok(mut entry) = zip.by_name(&format!("{prefix}byteorder")) {
        let mut byte_order = String::new();
        entry.read_to_string(&mut byte_order)?;
        ensure!(byte_order.trim() == "little", "Big-endian torch files are not supported.");
    }
    let pickle = read_entry(&mut zip, &pkl_name)?;
    let Value::Tensor(tensor) = PickleReader::new(&pickle).load()? else {
        bail!("The torch file does not hold a single tensor.");
    };
    let bytes = read_entry(&mut zip, &format!("{prefix}data/{}", tensor.storage_key))
        .with_context(|| format!("Missing storage {}.", tensor.storage_key))?;
    let element_size = match tensor.storage_type.as_str() {
        "FloatStorage" => 4,
        "HalfStorage" => 2,
        "DoubleStorage" => 8,
        other => bail!("Unsupported storage {other}."),
    };
    let element = |i: i64| -> anyhow::Result<f32> {
        let start = usize::try_from(i * element_size).map_err(|_| anyhow!("Storage index out of range."))?;
        let raw = bytes.get(start..start + element_size as usize).ok_or_else(|| anyhow!("Storage index out of range."))?;
        Ok(match element_size {
            4 => f32::from_le_bytes(raw.try_into()?),
            2 => half_to_f32(u16::from_le_bytes(raw.try_into()?)),
            _ => f64::from_le_bytes(raw.try_into()?) as f32,
        })
    };
    let shape: Vec<usize> = tensor.size.iter().map(|&s| usize::try_from(s)).collect::<Result<_, _>>()?;
    ensure!(tensor.stride.len() == shape.len(), "Size and stride differ in rank.");
    let count: usize = shape.iter().product();
    let mut data = Vec::with_capacity(count);
    let mut index = vec![0usize; shape.len()];
    for _ in 0..count {
        let position = tensor.offset + index.iter().zip(&tensor.stride).map(|(&i, &s)| i as i64 * s).sum::<i64>();
        data.push(element(position)?);
        for d in (0..shape.len()).rev() {
            index[d] += 1;
            if index[d] < shape[d] {
                break;
            }
            index[d] = 0;
        }
    }
    Ok((data, shape))
}

/// Writes a contiguous float32 tensor of the given shape, as `torch.save` does.
pub fn write_float_tensor(path: &Path, data: &[f32], shape: &[usize]) -> anyhow::Result<()> {
    ensure!(shape.iter().product::<usize>() == data.len(), "Shape does not match the data length.");
    let mut stride = vec![0i64; shape.len()];
    let mut s = 1i64;
    for d in (0..shape.len()).rev() {
        stride[d] = s;
        s *= shape[d] as i64;
    }
    let storage: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut rng = rand::thread_rng();
    let serialization_id: String = (0..40).map(|_| char::from(b'0' + rng.gen_range(0..10u8))).collect();
    let shape: Vec<i64> = shape.iter().map(|&v| v as i64).collect();
    // torch.save's records, in its order, under its fallback archive name.
    let records: [(&str, Vec<u8>); 7] = [
        ("archive/data.pkl", tensor_pickle(data.len() as i64, &shape, &stride)),
        ("archive/.format_version", b"1".to_vec()),
        ("archive/.storage_alignment", ALIGNMENT.to_string().into_bytes()),
        ("archive/byteorder", b"little".to_vec()),
        ("archive/data/0", storage),
        ("archive/version", b"3\n".to_vec()),
        ("archive/.data/serialization_id", serialization_id.into_bytes()),
    ];
    let mut file = std::io::BufWriter::new(File::create(path)?);
    file.write_all(&stored_zip(&records)?)?;
    file.flush()?;
    Ok(())
}

fn read_entry<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> anyhow::Result<Vec<u8>> {
    let mut entry = zip.by_name(name)?;
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exponent = ((bits >> 10) & 0x1f) as i32;
    let mantissa = (bits & 0x3ff) as f32;
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        0x1f if mantissa == 0.0 => sign * f32::INFINITY,
        0x1f => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// The pickle `torch.save` writes for a contiguous float tensor (protocol 2).
fn tensor_pickle(numel: i64, shape: &[i64], stride: &[i64]) -> Vec<u8> {
    struct Pickler {
        bytes: Vec<u8>,
        memo: u32,
    }
    impl Pickler {
        fn op(&mut self, b: u8) {
            self.bytes.push(b);
        }
        fn put(&mut self) {
            if self.memo < 256 {
                self.op(b'q');
                self.op(self.memo as u8);
            } else {
                self.op(b'r');
                self.bytes.extend_from_slice(&self.memo.to_le_bytes());
            }
            self.memo += 1;
        }
        fn global(&mut self, module: &str, name: &str) {
            self.op(b'c');
            self.bytes.extend_from_slice(format!("{module}\n{name}\n").as_bytes());
            self.put();
        }
        fn unicode(&mut self, value: &str) {
            self.op(b'X');
            self.bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
            self.bytes.extend_from_slice(value.as_bytes());
            self.put();
        }
        fn int(&mut self, value: i64) {
            if (0..256).contains(&value) {
                self.op(b'K');
                self.op(value as u8);
            } else if (0..65536).contains(&value) {
                self.op(b'M');
                self.bytes.extend_from_slice(&(value as u16).to_le_bytes());
            } else if i32::try_from(value).is_ok() {
                self.op(b'J');
                self.bytes.extend_from_slice(&(value as i32).to_le_bytes());
            } else {
                self.op(0x8a);
                self.op(8);
                self.bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        fn tuple(&mut self, values: &[i64]) {
            self.op(b'(');
            for &v in values {
                self.int(v);
            }
            self.op(b't');
            self.put();
        }
    }

    let mut p = Pickler { bytes: Vec::new(), memo: 0 };
    p.op(0x80);
    p.op(2);
    p.global("torch._utils", "_rebuild_tensor_v2");
    p.op(b'(');
    p.op(b'(');
    p.unicode("storage");
    p.global("torch", "FloatStorage");
    p.unicode("0");
    p.unicode("cpu");
    p.int(numel);
    p.op(b't');
    p.put();
    p.op(b'Q');
    p.int(0);
    p.tuple(shape);
    p.tuple(stride);
    p.op(0x89);
    p.global("collections", "OrderedDict");
    p.op(b')');
    p.op(b'R');
    p.put();
    p.op(b't');
    p.put();
    p.op(b'R');
    p.put();
    p.op(b'.');
    p.bytes
}

/// A zip of stored records, each record's data 64-byte aligned as torch does.
fn stored_zip(records: &[(&str, Vec<u8>)]) -> anyhow::Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<(&[u8], u32, u32, u32)> = Vec::new();
    let u16le = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_le_bytes());
    let u32le = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    for (name, data) in records {
        let name = name.as_bytes();
        let offset = out.len();
        let data_start = offset + 30 + name.len();
        let mut pad = (ALIGNMENT - data_start % ALIGNMENT) % ALIGNMENT;
        if pad > 0 && pad < 4 {
            pad += ALIGNMENT;
        }
        let crc = crc32(data);
        let size = u32::try_from(data.len())?;
        u32le(&mut out, 0x04034b50);
        u16le(&mut out, 20);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u32le(&mut out, crc);
        u32le(&mut out, size);
        u32le(&mut out, size);
        u16le(&mut out, name.len() as u16);
        u16le(&mut out, pad as u16);
        out.extend_from_slice(name);
        if pad > 0 {
            // An "FB" extra field of zeros, as torch pads.
            out.extend_from_slice(b"FB");
            u16le(&mut out, (pad - 4) as u16);
            out.resize(out.len() + pad - 4, 0);
        }
        out.extend_from_slice(data);
        central.push((name, crc, size, u32::try_from(offset)?));
    }
    let central_start = out.len();
    for &(name, crc, size, offset) in &central {
        u32le(&mut out, 0x02014b50);
        u16le(&mut out, 20);
        u16le(&mut out, 20);
        for _ in 0..4 {
            u16le(&mut out, 0);
        }
        u32le(&mut out, crc);
        u32le(&mut out, size);
        u32le(&mut out, size);
        u16le(&mut out, name.len() as u16);
        for _ in 0..4 {
            u16le(&mut out, 0);
        }
        u32le(&mut out, 0);
        u32le(&mut out, offset);
        out.extend_from_slice(name);
    }
    let central_size = u32::try_from(out.len() - central_start)?;
    u32le(&mut out, 0x06054b50);
    u16le(&mut out, 0);
    u16le(&mut out, 0);
    u16le(&mut out, central.len() as u16);
    u16le(&mut out, central.len() as u16);
    u32le(&mut out, central_size);
    u32le(&mut out, u32::try_from(central_start)?);
    u16le(&mut out, 0);
    Ok(out)
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: once_cell::sync::Lazy<[u32; 256]> = once_cell::sync::Lazy::new(|| {
        let mut table = [0u32; 256];
        for (n, entry) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
            }
            *entry = c;
        }
        table
    });
    !data.iter().fold(0xFFFFFFFFu32, |c, &b| TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8))
}

#[derive(Clone, Debug)]
struct TensorRef {
    storage_type: String,
    storage_key: String,
    offset: i64,
    size: Vec<i64>,
    stride: Vec<i64>,
}

#[derive(Clone, Debug)]
enum Value {
    Mark,
    Global(String, String),
    Str(String),
    Int(i64),
    Tuple(Vec<Value>),
    Bool,
    None,
    Dict,
    Storage { storage_type: String, key: String },
    Tensor(TensorRef),
}

/// The subset of the pickle machine `torch.save` output uses: tensors rebuilt by
/// `_rebuild_tensor_v2` from persistent storages, with tuples, ints, strings and an empty
/// OrderedDict of backward hooks. Anything else is rejected.
struct PickleReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    stack: Vec<Value>,
    memo: HashMap<i64, Value>,
}

impl<'a> PickleReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0, stack: Vec::new(), memo: HashMap::new() }
    }

    fn take(&mut self, n: usize) -> anyhow::Result<&'a [u8]> {
        let slice = self.bytes.get(self.pos..self.pos + n).ok_or_else(|| anyhow!("Truncated pickle."))?;
        self.pos += n;
        Ok(slice)
    }

    fn byte(&mut self) -> anyhow::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn int32(&mut self) -> anyhow::Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn line(&mut self) -> anyhow::Result<String> {
        let rest = &self.bytes[self.pos.min(self.bytes.len())..];
        let end = rest.iter().position(|&b| b == b'\n').ok_or_else(|| anyhow!("Truncated pickle."))?;
        let text = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.pos += end + 1;
        Ok(text)
    }

    fn text(&mut self, n: usize) -> anyhow::Result<Value> {
        Ok(Value::Str(String::from_utf8_lossy(self.take(n)?).into_owned()))
    }

    fn pop(&mut self) -> anyhow::Result<Value> {
        self.stack.pop().ok_or_else(|| anyhow!("Pickle stack underflow."))
    }

    fn top(&self) -> anyhow::Result<Value> {
        self.stack.last().cloned().ok_or_else(|| anyhow!("Pickle stack underflow."))
    }

    fn pop_mark(&mut self) -> anyhow::Result<Vec<Value>> {
        let mark = self.stack.iter().rposition(|v| matches!(v, Value::Mark)).ok_or_else(|| anyhow!("Pickle mark missing."))?;
        let items = self.stack.split_off(mark + 1);
        self.stack.pop();
        Ok(items)
    }

    fn memo_get(&self, key: i64) -> anyhow::Result<Value> {
        self.memo.get(&key).cloned().ok_or_else(|| anyhow!("Pickle memo {key} missing."))
    }

    fn load(mut self) -> anyhow::Result<Value> {
        loop {
            let op = self.byte()?;
            match op {
                0x80 => {
                    self.byte()?;
                }
                0x95 => {
                    self.take(8)?;
                }
                b'c' => {
                    let module = self.line()?;
                    let name = self.line()?;
                    self.stack.push(Value::Global(module, name));
                }
                b'q' => {
                    let key = self.byte()? as i64;
                    let top = self.top()?;
                    self.memo.insert(key, top);
                }
                b'r' => {
                    let key = self.int32()? as i64;
                    let top = self.top()?;
                    self.memo.insert(key, top);
                }
                0x94 => {
                    let key = self.memo.len() as i64;
                    let top = self.top()?;
                    self.memo.insert(key, top);
                }
                b'h' => {
                    let key = self.byte()? as i64;
                    let value = self.memo_get(key)?;
                    self.stack.push(value);
                }
                b'j' => {
                    let key = self.int32()? as i64;
                    let value = self.memo_get(key)?;
                    self.stack.push(value);
                }
                b'(' => self.stack.push(Value::Mark),
                b'X' => {
                    let n = self.int32()? as usize;
                    let value = self.text(n)?;
                    self.stack.push(value);
                }
                0x8c => {
                    let n = self.byte()? as usize;
                    let value = self.text(n)?;
                    self.stack.push(value);
                }
                b'K' => {
                    let v = self.byte()?;
                    self.stack.push(Value::Int(v as i64));
                }
                b'M' => {
                    let v = u16::from_le_bytes(self.take(2)?.try_into()?);
                    self.stack.push(Value::Int(v as i64));
                }
                b'J' => {
                    let v = self.int32()?;
                    self.stack.push(Value::Int(v as i64));
                }
                0x8a => {
                    let n = self.byte()? as usize;
                    let raw = self.take(n)?;
                    let mut v: i64 = 0;
                    for (i, &b) in raw.iter().enumerate().take(8) {
                        v |= (b as i64) << (8 * i);
                    }
                    if n > 0 && n < 8 && raw[n - 1] & 0x80 != 0 {
                        v -= 1i64 << (8 * n);
                    }
                    self.stack.push(Value::Int(v));
                }
                b')' => self.stack.push(Value::Tuple(Vec::new())),
                b't' => {
                    let items = self.pop_mark()?;
                    self.stack.push(Value::Tuple(items));
                }
                0x85 => {
                    let a = self.pop()?;
                    self.stack.push(Value::Tuple(vec![a]));
                }
                0x86 => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Tuple(vec![a, b]));
                }
                0x87 => {
                    let c = self.pop()?;
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.stack.push(Value::Tuple(vec![a, b, c]));
                }
                0x88 | 0x89 => self.stack.push(Value::Bool),
                b'N' => self.stack.push(Value::None),
                b'}' => self.stack.push(Value::Dict),
                b'Q' => {
                    let pid = self.pop()?;
                    self.stack.push(persistent_load(pid)?);
                }
                b'R' => {
                    let Value::Tuple(args) = self.pop()? else {
                        bail!("REDUCE without a tuple.");
                    };
                    let callable = self.pop()?;
                    self.stack.push(reduce(callable, args)?);
                }
                b'.' => return self.pop(),
                _ => bail!("Unsupported pickle opcode 0x{op:02x}."),
            }
        }
    }
}

fn persistent_load(pid: Value) -> anyhow::Result<Value> {
    if let Value::Tuple(items) = pid {
        if let [Value::Str(tag), Value::Global(_, storage_type), Value::Str(key), ..] = items.as_slice() {
            if tag == "storage" {
                return Ok(Value::Storage { storage_type: storage_type.clone(), key: key.clone() });
            }
        }
    }
    bail!("Unsupported persistent id.")
}

fn ints(values: &[Value]) -> anyhow::Result<Vec<i64>> {
    values.iter().map(|v| if let Value::Int(i) = v { Ok(*i) } else { bail!("Expected an int.") }).collect()
}

fn reduce(callable: Value, args: Vec<Value>) -> anyhow::Result<Value> {
    match &callable {
        Value::Global(module, name) if module == "torch._utils" && name == "_rebuild_tensor_v2" => {
            if let [Value::Storage { storage_type, key }, Value::Int(offset), Value::Tuple(size), Value::Tuple(stride), ..] = args.as_slice() {
                return Ok(Value::Tensor(TensorRef {
                    storage_type: storage_type.clone(),
                    storage_key: key.clone(),
                    offset: *offset,
                    size: ints(size)?,
                    stride: ints(stride)?,
                }));
            }
            bail!("Unsupported pickle call {module}.{name}.")
        }
        Value::Global(module, name) if module == "collections" && name == "OrderedDict" => Ok(Value::Dict),
        other => bail!("Unsupported pickle call {other:?}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `torch.save(torch.arange(20.) * 0.25 - 1` sliced `[3:13]` as `[1, 1, 10]`) to a file named
    /// `_あ_hnsep`: a view with a storage offset, under torch's "archive" name, with data
    /// descriptors and zip64 records, as hifisampler's hnsep cache of a Japanese sample.
    const TORCH_SAVED_VIEW: &str = "UEsDBAAACAgAAAAAAAAAAAAAAAAAAAAAAAAQABIAYXJjaGl2ZS9kYXRhLnBrbEZCDgBaWlpaWlpaWlpaWlpaWoACY3RvcmNoLl91dGlscwpfcmVidWlsZF90ZW5zb3JfdjIKcQAoKFgHAAAAc3RvcmFnZXEBY3RvcmNoCkZsb2F0U3RvcmFnZQpxAlgBAAAAMHEDWAMAAABjcHVxBEsUdHEFUUsDSwFLAUsKh3EGSwpLCksBh3EHiWNjb2xsZWN0aW9ucwpPcmRlcmVkRGljdApxCClScQl0cQpScQsuUEsHCGdglkWeAAAAngAAAFBLAwQAAAgIAAAAAAAAAAAAAAAAAAAAAAAAFwAdAGFyY2hpdmUvLmZvcm1hdF92ZXJzaW9uRkIZAFpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWloxUEsHCLfv3IMBAAAAAQAAAFBLAwQAAAgIAAAAAAAAAAAAAAAAAAAAAAAAGgA3AGFyY2hpdmUvLnN0b3JhZ2VfYWxpZ25tZW50RkIzAFpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWjY0UEsHCD93cekCAAAAAgAAAFBLAwQAAAgIAAAAAAAAAAAAAAAAAAAAAAAAEQA/AGFyY2hpdmUvYnl0ZW9yZGVyRkI7AFpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpabGl0dGxlUEsHCIU94xkGAAAABgAAAFBLAwQAAAgIAAAAAAAAAAAAAAAAAAAAAAAADgA+AGFyY2hpdmUvZGF0YS8wRkI6AFpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWloAAIC/AABAvwAAAL8AAIC+AAAAAAAAgD4AAAA/AABAPwAAgD8AAKA/AADAPwAA4D8AAABAAAAQQAAAIEAAADBAAABAQAAAUEAAAGBAAABwQFBLBwjQPFgQUAAAAFAAAABQSwMEAAAICAAAAAAAAAAAAAAAAAAAAAAAAA8AMwBhcmNoaXZlL3ZlcnNpb25GQi8AWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlozClBLBwjRnmdVAgAAAAIAAABQSwMEAAAICAAAAAAAAAAAAAAAAAAAAAAAAB4AMgBhcmNoaXZlLy5kYXRhL3NlcmlhbGl6YXRpb25faWRGQi4AWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWjEwNTM0NjgwMjUwNDk4NDk3MjYzMDQzODQ2ODMyMjIwMzgyOTM5MzZQSwcIOJ9uUygAAAAoAAAAUEsBAgAAAAAICAAAAAAAAGdglkWeAAAAngAAABAAAAAAAAAAAAAAAAAAAAAAAGFyY2hpdmUvZGF0YS5wa2xQSwECAAAAAAgIAAAAAAAAt+/cgwEAAAABAAAAFwAAAAAAAAAAAAAAAADuAAAAYXJjaGl2ZS8uZm9ybWF0X3ZlcnNpb25QSwECAAAAAAgIAAAAAAAAP3dx6QIAAAACAAAAGgAAAAAAAAAAAAAAAABRAQAAYXJjaGl2ZS8uc3RvcmFnZV9hbGlnbm1lbnRQSwECAAAAAAgIAAAAAAAAhT3jGQYAAAAGAAAAEQAAAAAAAAAAAAAAAADSAQAAYXJjaGl2ZS9ieXRlb3JkZXJQSwECAAAAAAgIAAAAAAAA0DxYEFAAAABQAAAADgAAAAAAAAAAAAAAAABWAgAAYXJjaGl2ZS9kYXRhLzBQSwECAAAAAAgIAAAAAAAA0Z5nVQIAAAACAAAADwAAAAAAAAAAAAAAAAAgAwAAYXJjaGl2ZS92ZXJzaW9uUEsBAgAAAAAICAAAAAAAADifblMoAAAAKAAAAB4AAAAAAAAAAAAAAAAAkgMAAGFyY2hpdmUvLmRhdGEvc2VyaWFsaXphdGlvbl9pZFBLBgYsAAAAAAAAAB4DLQAAAAAAAAAAAAcAAAAAAAAABwAAAAAAAADPAQAAAAAAADgEAAAAAAAAUEsGBwAAAAAHBgAAAAAAAAEAAABQSwUGAAAAAAcABwDPAQAAOAQAAAAA";

    fn base64_decode(text: &str) -> Vec<u8> {
        let value = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let digits: Vec<u8> = text.bytes().filter(|&c| c != b'=').map(value).collect();
        digits
            .chunks(4)
            .flat_map(|chunk| {
                let bits = chunk.iter().enumerate().fold(0u32, |acc, (i, &d)| acc | (d as u32) << (18 - 6 * i));
                let bytes = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
                bytes.into_iter().take(chunk.len() - 1).collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn reads_a_torch_saved_view() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("_あ_hnsep");
        std::fs::write(&path, base64_decode(TORCH_SAVED_VIEW)).unwrap();

        let (data, shape) = read_float_tensor(&path).unwrap();

        assert_eq!(shape, vec![1, 1, 10]);
        let expected: Vec<f32> = (3..13).map(|i| i as f32 * 0.25 - 1.0).collect();
        assert_eq!(data, expected);
    }

    #[test]
    fn round_trips_a_long_tensor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x_hnsep");
        let data: Vec<f32> = (0..70000).map(|i| (i as f64 * 0.01).sin() as f32).collect();

        write_float_tensor(&path, &data, &[1, 1, data.len()]).unwrap();
        let (read, shape) = read_float_tensor(&path).unwrap();

        assert_eq!(shape, vec![1, 1, 70000]);
        assert_eq!(read, data);
    }

    #[test]
    fn aligns_storages_to_64_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x_hnsep");

        write_float_tensor(&path, &[1.0, 2.0, 3.0], &[1, 1, 3]).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let name = b"archive/data/0";
        let at = bytes.windows(name.len()).position(|w| w == name).unwrap();
        let extra_length = u16::from_le_bytes([bytes[at - 2], bytes[at - 1]]) as usize;
        assert_eq!((at + name.len() + extra_length) % 64, 0);
    }

    #[test]
    fn half_floats_decode_exactly() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x0001), 2f32.powi(-24));
    }
}

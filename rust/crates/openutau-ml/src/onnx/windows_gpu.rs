//! C# `Util/WindowsGpuDetector.cs`: virtual display adapters (upstream #2549) are hidden from the
//! DirectML device list.

/// Whether the adapter whose ONNX Runtime metadata carries `LUID` is an indirect display device.
#[cfg(windows)]
pub fn is_indirect_display_adapter(metadata: &[(String, String)]) -> bool {
    let Some(luid) = metadata.iter().find(|(key, _)| key == "LUID").and_then(|(_, value)| value.parse::<u64>().ok()) else {
        return false;
    };
    let mut adapter = OpenAdapterFromLuid { adapter_id_low: luid as u32, adapter_id_high: (luid >> 32) as i32, adapter_handle: 0 };
    // SAFETY: the structs match the D3DKMT layouts gdi32 expects and outlive the calls.
    unsafe {
        if D3DKMTOpenAdapterFromLuid(&mut adapter) < 0 {
            return false;
        }
        let mut adapter_type: u32 = 0;
        let mut query = QueryAdapterInfo {
            adapter_handle: adapter.adapter_handle,
            info_type: KMTQAITYPE_ADAPTERTYPE,
            data: (&mut adapter_type as *mut u32).cast(),
            size: std::mem::size_of::<u32>() as u32,
        };
        let is_indirect = D3DKMTQueryAdapterInfo(&mut query) >= 0 && has_indirect_display_flag(adapter_type);
        D3DKMTCloseAdapter(&mut adapter.adapter_handle);
        is_indirect
    }
}

#[cfg(not(windows))]
pub fn is_indirect_display_adapter(_metadata: &[(String, String)]) -> bool {
    false
}

#[cfg_attr(not(windows), allow(dead_code))]
fn has_indirect_display_flag(adapter_type: u32) -> bool {
    const INDIRECT_DISPLAY_DEVICE: u32 = 1 << 6;
    adapter_type & INDIRECT_DISPLAY_DEVICE != 0
}

#[cfg(windows)]
const KMTQAITYPE_ADAPTERTYPE: u32 = 15;

#[cfg(windows)]
#[repr(C)]
struct OpenAdapterFromLuid {
    adapter_id_low: u32,
    adapter_id_high: i32,
    adapter_handle: u32,
}

#[cfg(windows)]
#[repr(C)]
struct QueryAdapterInfo {
    adapter_handle: u32,
    info_type: u32,
    data: *mut std::ffi::c_void,
    size: u32,
}

#[cfg(windows)]
#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(request: *mut OpenAdapterFromLuid) -> i32;
    fn D3DKMTQueryAdapterInfo(request: *mut QueryAdapterInfo) -> i32;
    fn D3DKMTCloseAdapter(adapter_handle: *mut u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_indirect_display_bit_marks_an_adapter() {
        assert!(has_indirect_display_flag(1 << 6));
        assert!(has_indirect_display_flag(0b1100_0001));
        assert!(!has_indirect_display_flag(0b0011_1111));
    }

    #[test]
    fn metadata_without_a_luid_is_not_indirect() {
        assert!(!is_indirect_display_adapter(&[("Description".into(), "GPU".into())]));
        assert!(!is_indirect_display_adapter(&[("LUID".into(), "not a number".into())]));
    }
}

//! The shared ONNX Runtime infrastructure (C# `Util/Onnx.cs`): the process environment, the
//! execution provider and device the `OnnxRunner` / `OnnxGpu` preferences select, and the
//! DirectML lock.
//!
//! ONNX Runtime allows one [`Environment`] per process; every session must be built from
//! [`environment`].

mod runtime_version;
mod windows_gpu;

use std::ffi::{c_char, CStr};
use std::fmt;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use once_cell::sync::Lazy;
use openutau_core::util::preferences;
use ort::device::Device;
use ort::environment::Environment;
use ort::session::builder::SessionBuilder;
use ort::session::{Session, SessionOutputs};
use ort::value::{DynValue, PrimitiveTensorElementType, Tensor};
use ort::AsPointer;
use parking_lot::{Mutex, MutexGuard, ReentrantMutex, ReentrantMutexGuard};

pub use runtime_version::is_at_least as runtime_version_is_at_least;

pub const RUNNER_CPU: &str = "CPU";
pub const RUNNER_DIRECTML: &str = "DirectML";
pub const RUNNER_WEBGPU: &str = "WebGPU";

const WEBGPU_EP_NAME: &str = "WebGpuExecutionProvider";
/// Only used to unregister, so any unique name does.
const WEBGPU_REGISTRATION_NAME: &str = "openutau_webgpu";
const WEBGPU_LIBRARY_NAME: &str = "libonnxruntime_providers_webgpu.dylib";
/// The plugin library is built against ORT API 30 although its package advertises 1.24.4:
/// 1.24.x kills the process while a session is created and 1.26.x rejects the library.
const WEBGPU_MIN_MAJOR: u32 = 1;
const WEBGPU_MIN_MINOR: u32 = 30;

/// Which provider a session may use: the preference's ([`OnnxRunnerChoice::Default`]) or the CPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnnxRunnerChoice {
    #[default]
    Default,
    Cpu,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuInfo {
    pub device_id: i32,
    pub description: String,
}

impl fmt::Display for GpuInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.device_id, self.description)
    }
}

static ENVIRONMENT: Lazy<Result<Environment, String>> = Lazy::new(|| ort::init().build().map_err(|e| e.to_string()));

/// The process's ONNX Runtime environment.
pub fn environment() -> anyhow::Result<&'static Environment> {
    ENVIRONMENT.as_ref().map_err(|e| anyhow::anyhow!("ONNX Runtime unavailable: {e}"))
}

/// The version string of the linked ONNX Runtime.
pub fn runtime_version() -> String {
    // SAFETY: OrtGetApiBase and its version string are static for the life of the process.
    unsafe {
        let base = ort::sys::OrtGetApiBase();
        CStr::from_ptr(((*base).GetVersionString)()).to_string_lossy().into_owned()
    }
}

/// An enumerated device: its position among the devices of its execution provider, which is how
/// sessions find it again, and its description.
struct EpDevice {
    index: i32,
    description: String,
}

fn is_dml_device(device: &Device) -> bool {
    device.ep().is_ok_and(|ep| ep.to_ascii_lowercase().contains("dml"))
}

fn is_web_gpu_device(device: &Device) -> bool {
    device.ep().is_ok_and(|ep| ep.eq_ignore_ascii_case(WEBGPU_EP_NAME))
}

/// The DirectML devices without virtual display adapters, so a key is the original enumeration
/// index and the numbering may have gaps.
static DML_DEVICES: Lazy<Vec<EpDevice>> = Lazy::new(|| {
    let Ok(environment) = environment() else {
        return Vec::new();
    };
    environment
        .devices()
        .filter(is_dml_device)
        .enumerate()
        .filter(|(_, device)| !windows_gpu::is_indirect_display_adapter(&metadata(device)))
        .map(|(index, device)| EpDevice { index: index as i32, description: describe(&device) })
        .collect()
});

/// The hardware device's metadata entries, in ONNX Runtime's order.
fn metadata(device: &Device) -> Vec<(String, String)> {
    let api = ort::api();
    let hardware = device.hardware_device();
    // SAFETY: the key-value pairs belong to the hardware device, which lives as long as the
    // environment; the strings are copied before returning.
    unsafe {
        let pairs = (api.HardwareDevice_Metadata)(hardware.ptr());
        if pairs.is_null() {
            return Vec::new();
        }
        let mut keys: *const *const c_char = std::ptr::null();
        let mut values: *const *const c_char = std::ptr::null();
        let mut count = 0usize;
        (api.GetKeyValuePairs)(pairs, &mut keys, &mut values, &mut count);
        let text = |s: *const c_char| CStr::from_ptr(s).to_string_lossy().into_owned();
        (0..count).map(|i| (text(*keys.add(i)), text(*values.add(i)))).collect()
    }
}

fn describe(device: &Device) -> String {
    let hardware = device.hardware_device();
    let device_type = hardware.ty();
    if let Some((_, description)) = metadata(device).into_iter().find(|(key, _)| key.to_lowercase() == "description") {
        return format!("{description} ({device_type:?})");
    }
    format!("{} {} ({device_type:?})", device.ep().unwrap_or_default(), hardware.vendor().unwrap_or_default())
}

/// The WebGPU plugin's devices, once registered; `None` when it is unavailable. The plugin is
/// only packaged for macOS, so every other platform reports it unavailable.
static WEBGPU_DEVICES: Lazy<Option<Vec<EpDevice>>> = Lazy::new(register_web_gpu);

fn register_web_gpu() -> Option<Vec<EpDevice>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let environment = match environment() {
        Ok(environment) => environment,
        Err(e) => {
            log::error!("Failed to register the WebGPU execution provider: {e:#}");
            return None;
        }
    };
    let version = runtime_version();
    if !runtime_version_is_at_least(&version, WEBGPU_MIN_MAJOR, WEBGPU_MIN_MINOR) {
        log::warn!("WebGPU runner needs ONNX Runtime {WEBGPU_MIN_MAJOR}.{WEBGPU_MIN_MINOR} or newer, but {version} is loaded.");
        return None;
    }
    let Some(library) = find_web_gpu_library() else {
        log::info!("WebGPU runner is not available: {WEBGPU_LIBRARY_NAME} was not found next to the executable.");
        return None;
    };
    // Registration validates the plugin ABI, so a mismatched core fails here rather than at
    // session creation.
    if let Err(e) = environment.register_ep_library(WEBGPU_REGISTRATION_NAME, &library) {
        log::error!("Failed to register the WebGPU execution provider: {e}");
        return None;
    }
    let found: Vec<Device> = environment.devices().filter(is_web_gpu_device).collect();
    if found.is_empty() {
        log::warn!("WebGPU runner loaded {} but it reported no devices.", library.display());
        return None;
    }
    log::info!("WebGPU runner is ready with {} device(s).", found.len());
    // Logged in full because a second entry can be the same physical GPU enumerated twice, and
    // picking it aborts the process inside the plugin (microsoft/onnxruntime#33557).
    for (i, device) in found.iter().enumerate() {
        let entries: Vec<String> = metadata(device).iter().map(|(k, v)| format!("{k}={v}")).collect();
        log::info!("WebGPU device {i}: {} [{}]", describe(device), entries.join(", "));
    }
    Some(found.iter().enumerate().map(|(index, device)| EpDevice { index: index as i32, description: describe(device) }).collect())
}

/// Where a framework dependent build, an app bundle or a flat output directory puts the plugin.
fn find_web_gpu_library() -> Option<PathBuf> {
    let base_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    // The unprefixed name keeps a packaging change from silently disabling the runner.
    let names = [WEBGPU_LIBRARY_NAME, "onnxruntime_providers_webgpu.dylib"];
    names
        .iter()
        .flat_map(|name| {
            [base_dir.join(name), base_dir.join("runtimes").join("osx-arm64").join("native").join(name), base_dir.join("..").join("Resources").join(name)]
        })
        .find(|candidate| candidate.is_file())
}

/// Whether the WebGPU plugin is registered and reported a device.
pub fn is_web_gpu_available() -> bool {
    WEBGPU_DEVICES.is_some()
}

/// C# `getRunnerOptions`. CUDA and NNAPI are not offered: this build of ONNX Runtime has neither
/// provider.
pub fn runner_options() -> Vec<&'static str> {
    if cfg!(windows) {
        vec![RUNNER_CPU, RUNNER_DIRECTML]
    } else if cfg!(target_os = "macos") && is_web_gpu_available() {
        vec![RUNNER_CPU, RUNNER_WEBGPU]
    } else {
        vec![RUNNER_CPU]
    }
}

/// The GPUs the `OnnxGpu` preference picks from.
pub fn gpu_info() -> Vec<GpuInfo> {
    // Every WebGPU device is offered: which index works is not stable across machines.
    let devices: &[EpDevice] = if cfg!(target_os = "macos") { WEBGPU_DEVICES.as_deref().unwrap_or_default() } else { &DML_DEVICES };
    devices.iter().map(|device| GpuInfo { device_id: device.index, description: device.description.clone() }).collect()
}

/// The runner the preference resolves to, always one of [`runner_options`].
fn runner() -> &'static str {
    let options = runner_options();
    let preferred = preferences::get().onnx_runner.clone();
    if preferred.is_empty() {
        return options[0];
    }
    match options.iter().find(|option| **option == preferred) {
        Some(runner) => runner,
        None => {
            // Happens after a runner is dropped, e.g. CoreML on macOS.
            log::info!("Machine learning runner \"{preferred}\" is no longer available, using CPU.");
            RUNNER_CPU
        }
    }
}

/// Whether a session created now runs on CPU.
pub fn is_cpu_runner() -> bool {
    runner() == RUNNER_CPU
}

/// Whether sessions created now run on DirectML.
pub fn is_dml_runner() -> bool {
    runner() == RUNNER_DIRECTML
}

/// Whether sessions created now run on the WebGPU plugin.
pub fn is_web_gpu_runner() -> bool {
    runner() == RUNNER_WEBGPU
}

/// Serializes DirectML session creation, inference and disposal: the DirectML build of ONNX
/// Runtime kills the process natively when those overlap. Reentrant like the C# monitor.
static DML_LOCK: Lazy<ReentrantMutex<()>> = Lazy::new(|| ReentrantMutex::new(()));

/// Set once DirectML is or was in use. Cached sessions stay on DirectML after the preference
/// moves to CPU, so the lock stays engaged for them.
static DML_IN_USE: AtomicBool = AtomicBool::new(false);

/// Holds [`DML_LOCK`] while DirectML work can happen; a no-op otherwise.
#[must_use]
pub struct DmlScope(#[allow(dead_code)] Option<ReentrantMutexGuard<'static, ()>>);

/// C# `EnterDmlScope`. Deliberately not a lock for WebGPU: its failure mode is concurrent runs
/// across sessions (microsoft/onnxruntime#32561), which needs a lock over every GPU session.
pub fn enter_dml_scope() -> DmlScope {
    // Lock first, then check the runner: a CPU to DirectML switch can land while this thread
    // waits, and a no-op scope cannot be upgraded afterwards.
    let guard = DML_LOCK.lock();
    if !is_dml_runner() && !DML_IN_USE.load(Ordering::SeqCst) {
        return DmlScope(None);
    }
    DML_IN_USE.store(true, Ordering::SeqCst);
    DmlScope(Some(guard))
}

/// Creates a session with the selected provider. A GPU provider failure falls back to CPU: the
/// DirectML graph compiler rejects some models, and the WebGPU EP can fail to build a pipeline.
fn create_session(with_provider: impl Fn() -> anyhow::Result<Session>, cpu: impl Fn() -> anyhow::Result<Session>) -> anyhow::Result<Session> {
    if is_dml_runner() {
        // Before creating: whatever later runs on the session must keep the lock even if the
        // preference switches to CPU while the session is cached.
        DML_IN_USE.store(true, Ordering::SeqCst);
        let _guard = DML_LOCK.lock();
        return with_provider().or_else(|e| {
            log::warn!("Failed to create a DirectML inference session, falling back to CPU: {e:#}");
            cpu()
        });
    }
    if is_web_gpu_runner() {
        return with_provider().or_else(|e| {
            log::warn!("Failed to create a WebGPU inference session, falling back to CPU: {e:#}");
            cpu()
        });
    }
    with_provider()
}

fn select_device(devices: &[EpDevice], preferred: i32) -> anyhow::Result<i32> {
    devices
        .iter()
        .find(|device| device.index == preferred)
        .or_else(|| devices.first())
        .map(|device| device.index)
        .ok_or_else(|| anyhow::anyhow!("No GPU device for the selected runner."))
}

/// A builder with the provider of the selected runner appended (C# `getOnnxSessionOptions`).
fn builder_with_runner(environment: &'static Environment) -> anyhow::Result<SessionBuilder> {
    let builder = Session::builder(environment)?;
    let preferred_gpu = preferences::get().onnx_gpu;
    let device = match runner() {
        RUNNER_DIRECTML => {
            let index = select_device(&DML_DEVICES, preferred_gpu)?;
            environment.devices().filter(is_dml_device).nth(index as usize)
        }
        RUNNER_WEBGPU => {
            let devices = WEBGPU_DEVICES.as_deref().ok_or_else(|| anyhow::anyhow!("The WebGPU execution provider has no device."))?;
            let index = if preferred_gpu >= 0 && (preferred_gpu as usize) < devices.len() { preferred_gpu as usize } else { 0 };
            environment.devices().filter(is_web_gpu_device).nth(index)
        }
        _ => return Ok(builder),
    };
    let device = device.ok_or_else(|| anyhow::anyhow!("The selected GPU device is gone."))?;
    Ok(builder.with_devices([device], None).map_err(ort::Error::<()>::from)?)
}

/// C# `getInferenceSession(byte[], runnerChoice)`.
pub fn session_from_memory(model: &[u8], runner_choice: OnnxRunnerChoice) -> anyhow::Result<Session> {
    let environment = environment()?;
    let cpu = || Ok(Session::builder(environment)?.commit_from_memory(model)?);
    if runner_choice == OnnxRunnerChoice::Cpu {
        return cpu();
    }
    create_session(|| Ok(builder_with_runner(environment)?.commit_from_memory(model)?), cpu)
}

/// C# `getInferenceSession(string, runnerChoice)`.
pub fn session_from_file(model_path: &Path, runner_choice: OnnxRunnerChoice) -> anyhow::Result<Session> {
    let environment = environment()?;
    let cpu = || Ok(Session::builder(environment)?.commit_from_file(model_path)?);
    if runner_choice == OnnxRunnerChoice::Cpu {
        return cpu();
    }
    create_session(|| Ok(builder_with_runner(environment)?.commit_from_file(model_path)?), cpu)
}

/// C# `VerifyInputNames`: the given inputs must be exactly the session's.
pub fn verify_input_names<'a>(session: &Session, given: impl IntoIterator<Item = &'a str>) -> anyhow::Result<()> {
    let session_names: Vec<&str> = session.inputs().iter().map(|input| input.name()).collect();
    let given: Vec<&str> = given.into_iter().collect();
    check_input_names(&session_names, &given)
}

fn check_input_names(session_names: &[&str], given: &[&str]) -> anyhow::Result<()> {
    let sorted_difference = |a: &[&str], b: &[&str]| {
        let mut names: Vec<String> = a.iter().filter(|name| !b.contains(name)).map(|name| name.to_string()).collect();
        names.sort();
        names.dedup();
        names
    };
    let missing = sorted_difference(session_names, given);
    anyhow::ensure!(missing.is_empty(), "Missing input(s) for the inference session: {}", missing.join(", "));
    let unexpected = sorted_difference(given, session_names);
    anyhow::ensure!(unexpected.is_empty(), "Unexpected input(s) for the inference session: {}", unexpected.join(", "));
    Ok(())
}

/// A row-major tensor input of the given shape.
pub fn tensor<T: PrimitiveTensorElementType + fmt::Debug + Clone + 'static>(shape: &[usize], data: Vec<T>) -> anyhow::Result<DynValue> {
    Ok(Tensor::from_array((shape.to_vec(), data))?.into_dyn())
}

/// A rank-0 tensor input.
pub fn scalar_tensor<T: PrimitiveTensorElementType + fmt::Debug + Clone + 'static>(value: T) -> anyhow::Result<DynValue> {
    Ok(Tensor::from_array(((), vec![value]))?.into_dyn())
}

/// A tensor output's elements, row-major.
pub fn extract<T: PrimitiveTensorElementType + Clone>(value: &DynValue) -> anyhow::Result<Vec<T>> {
    Ok(value.try_extract_tensor::<T>()?.1.to_vec())
}

/// A tensor output's shape and elements, row-major.
pub fn extract_shaped<T: PrimitiveTensorElementType + Clone>(value: &DynValue) -> anyhow::Result<(Vec<usize>, Vec<T>)> {
    let (shape, data) = value.try_extract_tensor::<T>()?;
    Ok((shape.iter().map(|&d| d.max(0) as usize).collect(), data.to_vec()))
}

/// The output named `name`.
pub fn output<'a>(outputs: &'a SessionOutputs<'_>, name: &str) -> anyhow::Result<&'a DynValue> {
    outputs.get(name).ok_or_else(|| anyhow::anyhow!("The model has no output \"{name}\"."))
}

/// A session used from several threads. ort runs take `&mut Session`, so the runs of one session
/// are serialized, also on CPU where C# runs them concurrently. Runs and the final drop happen
/// inside [`enter_dml_scope`].
pub struct SharedSession {
    session: ManuallyDrop<Mutex<Session>>,
}

impl SharedSession {
    pub fn new(session: Session) -> Self {
        Self { session: ManuallyDrop::new(Mutex::new(session)) }
    }

    pub fn run<R>(&self, run: impl FnOnce(&mut Session) -> anyhow::Result<R>) -> anyhow::Result<R> {
        let mut session = self.session.lock();
        let _dml_scope = enter_dml_scope();
        run(&mut session)
    }

    /// The session for reading its inputs and outputs, without the DirectML lock.
    pub fn lock(&self) -> MutexGuard<'_, Session> {
        self.session.lock()
    }
}

impl Drop for SharedSession {
    fn drop(&mut self) {
        let _dml_scope = enter_dml_scope();
        // SAFETY: dropped once, here, and never used again.
        unsafe { ManuallyDrop::drop(&mut self.session) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_info_prints_its_id_and_description() {
        let info = GpuInfo { device_id: 2, description: "Radeon (GPU)".into() };

        assert_eq!(info.to_string(), "[2] Radeon (GPU)");
    }

    #[test]
    fn input_names_must_match_the_session_exactly() {
        assert!(check_input_names(&["a", "b"], &["b", "a"]).is_ok());

        let missing = check_input_names(&["tokens", "durations", "f0"], &["f0"]).unwrap_err();
        assert_eq!(missing.to_string(), "Missing input(s) for the inference session: durations, tokens");

        let unexpected = check_input_names(&["f0"], &["f0", "z", "mel"]).unwrap_err();
        assert_eq!(unexpected.to_string(), "Unexpected input(s) for the inference session: mel, z");
    }

    #[test]
    fn device_selection_falls_back_to_the_first_device() {
        let devices = [EpDevice { index: 1, description: String::new() }, EpDevice { index: 3, description: String::new() }];

        assert_eq!(select_device(&devices, 3).unwrap(), 3);
        assert_eq!(select_device(&devices, 0).unwrap(), 1);
        assert!(select_device(&[], 0).is_err());
    }

    #[test]
    fn windows_offers_cpu_then_directml() {
        if cfg!(windows) {
            assert_eq!(runner_options(), vec![RUNNER_CPU, RUNNER_DIRECTML]);
        }
    }
}

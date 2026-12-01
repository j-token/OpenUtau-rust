use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use parking_lot::Mutex;

use crate::format::WdlResampler;
use crate::sample_provider::{MonoToStereo, SampleProvider, WdlResamplingProvider};

use super::{AudioOutput, AudioOutputDevice, PlaybackState};

const CHANNELS: usize = 2;
const SAMPLE_RATE: u32 = 44100;
/// Callback scratch reserved up front so the callback does not allocate for common periods.
const INITIAL_CALLBACK_FRAMES: usize = 8192;

/// State shared between the control side and the audio callback.
struct Shared {
    /// Locked by `init` only to swap the source. The callback uses `try_lock` and plays silence
    /// for the one period in which a swap holds it.
    provider: Mutex<Option<Box<dyn SampleProvider>>>,
    /// f64 bits of the milliseconds of source audio played, written only by the callback.
    current_time_ms: AtomicU64,
    eof: AtomicBool,
    /// f32 bits of the output gain.
    volume: AtomicU32,
    reset_time: AtomicBool,
    use_system_default: bool,
    /// Between `init` and `stop`, while NAudio keeps its default device notification registered.
    watch_default_device: AtomicBool,
    stop_requested: AtomicBool,
}

impl Shared {
    /// Fills `buffer` with 44.1 kHz stereo source audio; returns the samples read.
    fn read_source(&self, buffer: &mut [f32]) -> usize {
        let Some(mut provider) = self.provider.try_lock() else {
            buffer.fill(0.0);
            return buffer.len();
        };
        let n = provider.as_mut().map_or(0, |p| p.read(buffer));
        drop(provider);
        buffer[n..].fill(0.0);
        if n == 0 {
            self.eof.store(true, Ordering::Relaxed);
        }
        let mut ms = if self.reset_time.swap(false, Ordering::Relaxed) {
            0.0
        } else {
            f64::from_bits(self.current_time_ms.load(Ordering::Relaxed))
        };
        ms += (n / CHANNELS) as f64 * 1000.0 / SAMPLE_RATE as f64;
        self.current_time_ms.store(ms.to_bits(), Ordering::Relaxed);
        n
    }
}

enum Command {
    Open { device_id: Option<String>, reply: mpsc::Sender<Result<()>> },
    Play(mpsc::Sender<Result<()>>),
    Pause(mpsc::Sender<Result<()>>),
}

/// cpal output replacing the NAudio, MiniAudio and SDL3 backends.
///
/// As NAudio, the Windows backend, does with its `WaveOutEvent`/`WasapiOut`, each `init` opens
/// the device anew: the selected device, or the system default of that moment. A device that
/// does not open fails the next `play`, not the construction.
///
/// A worker thread owns the cpal stream (not `Send` on every platform), so this type can move
/// between threads. The device runs at 44.1 kHz stereo when it supports that; otherwise at its
/// default rate and channel count, with the 44.1 kHz source resampled by the WDL resampler and
/// mapped to the device channels inside the callback.
pub struct CpalAudioOutput {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    state: PlaybackState,
    device_number: i32,
    selected_device: Option<String>,
    devices: Vec<AudioOutputDevice>,
    use_system_default: bool,
}

impl CpalAudioOutput {
    /// The `NAudioOutput` constructor: the system default device when `use_system_default`,
    /// otherwise `preferred_device_id` or else the first device. Opens nothing yet.
    pub fn new(use_system_default: bool, preferred_device_id: Option<&str>, preferred_device_number: i32) -> Result<Self> {
        let shared = Arc::new(Shared {
            provider: Mutex::new(None),
            current_time_ms: AtomicU64::new(0f64.to_bits()),
            eof: AtomicBool::new(false),
            volume: AtomicU32::new(1f32.to_bits()),
            reset_time: AtomicBool::new(false),
            use_system_default,
            watch_default_device: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
        });
        let (commands, receiver) = mpsc::channel();
        let worker_shared = shared.clone();
        thread::Builder::new()
            .name("openutau-audio-output".into())
            .spawn(move || stream_worker(worker_shared, receiver))
            .context("Failed to start audio output thread")?;
        let mut output = CpalAudioOutput {
            shared,
            commands,
            state: PlaybackState::Stopped,
            device_number: 0,
            selected_device: None,
            devices: Vec::new(),
            use_system_default,
        };

        if use_system_default {
            return Ok(output);
        }
        output.devices = list_devices();
        if output.devices.is_empty() {
            bail!("Failed to get any audio device info");
        }
        let id = preferred_device_id.unwrap_or_default();
        output.select_device(id, preferred_device_number)?;
        Ok(output)
    }

    /// The id of the opened device, to store in the playback device preference.
    pub fn selected_device(&self) -> Option<&str> {
        self.selected_device.as_deref()
    }

    fn request(&self, command: impl FnOnce(mpsc::Sender<Result<()>>) -> Command) -> Result<()> {
        let (reply, response) = mpsc::channel();
        self.commands.send(command(reply)).map_err(|_| anyhow!("Audio output thread stopped"))?;
        response.recv().map_err(|_| anyhow!("Audio output thread stopped"))?
    }
}

impl AudioOutput for CpalAudioOutput {
    fn playback_state(&self) -> PlaybackState {
        self.state
    }

    fn device_number(&self) -> i32 {
        self.device_number
    }

    /// An unknown id falls back to the first device, as in C#. `device_number` is recomputed
    /// from the device list. The device is used from the next `init`.
    fn select_device(&mut self, id: &str, _device_number: i32) -> Result<()> {
        if self.use_system_default {
            return Ok(());
        }
        let Some(first) = self.devices.first() else {
            bail!("No audio device");
        };
        let device = self.devices.iter().find(|d| d.id == id).unwrap_or(first);
        self.selected_device = Some(device.id.clone());
        self.device_number = device.device_number;
        Ok(())
    }

    fn init(&mut self, provider: Box<dyn SampleProvider>) {
        let device_id = self.selected_device.clone();
        if let Err(e) = self.request(|reply| Command::Open { device_id, reply }) {
            log::error!("Failed to init audio device: {e:#}");
        }
        self.state = PlaybackState::Stopped;
        self.shared.watch_default_device.store(self.use_system_default, Ordering::Relaxed);
        self.shared.eof.store(false, Ordering::Relaxed);
        self.shared.reset_time.store(true, Ordering::Relaxed);
        let provider: Box<dyn SampleProvider> = if provider.sample_rate() != SAMPLE_RATE {
            Box::new(WdlResamplingProvider::new(provider, SAMPLE_RATE))
        } else {
            provider
        };
        let provider: Option<Box<dyn SampleProvider>> = match provider.channels() {
            2 => Some(provider),
            1 => Some(Box::new(MonoToStereo::new(provider))),
            channels => {
                log::error!("Cannot play a {channels}-channel source");
                None
            }
        };
        let old = std::mem::replace(&mut *self.shared.provider.lock(), provider);
        drop(old);
    }

    fn play(&mut self) -> Result<()> {
        if self.state != PlaybackState::Playing {
            self.request(Command::Play)?;
        }
        if self.state != PlaybackState::Paused {
            self.shared.reset_time.store(true, Ordering::Relaxed);
        }
        self.state = PlaybackState::Playing;
        self.shared.eof.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if self.state == PlaybackState::Playing {
            self.request(Command::Pause)?;
        }
        self.state = PlaybackState::Paused;
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.shared.watch_default_device.store(false, Ordering::Relaxed);
        if self.state == PlaybackState::Playing {
            self.request(Command::Pause)?;
        }
        self.state = PlaybackState::Stopped;
        Ok(())
    }

    fn get_position(&mut self) -> i64 {
        if self.shared.eof.load(Ordering::Relaxed) && self.state == PlaybackState::Playing {
            if let Err(e) = self.stop() {
                log::error!("Failed to stop audio output: {e}");
            }
        }
        let current_time_ms = if self.shared.reset_time.load(Ordering::Relaxed) {
            0.0
        } else {
            f64::from_bits(self.shared.current_time_ms.load(Ordering::Relaxed))
        };
        // 2 bytes per sample: C# reports the position as 16-bit audio.
        (current_time_ms.max(0.0) / 1000.0 * SAMPLE_RATE as f64 * 2.0 * CHANNELS as f64) as i64
    }

    fn get_output_devices(&self) -> Vec<AudioOutputDevice> {
        if self.use_system_default {
            return Vec::new();
        }
        self.devices.clone()
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
    }

    fn set_volume(&mut self, volume: f32) {
        self.shared.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    fn take_stop_request(&mut self) -> bool {
        self.shared.stop_requested.swap(false, Ordering::Relaxed)
    }
}

fn device_id(api: &str, name: &str) -> String {
    format!("{api}:{name}")
}

fn list_devices() -> Vec<AudioOutputDevice> {
    let mut devices = Vec::new();
    for host_id in cpal::available_hosts() {
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        let Ok(outputs) = host.output_devices() else {
            continue;
        };
        for device in outputs {
            let Ok(name) = device.name() else {
                continue;
            };
            let api = host_id.name().to_string();
            devices.push(AudioOutputDevice { id: device_id(&api, &name), name, api, device_number: devices.len() as i32 });
        }
    }
    devices
}

fn find_device(id: &str) -> Option<cpal::Device> {
    for host_id in cpal::available_hosts() {
        let Ok(host) = cpal::host_from_id(host_id) else {
            continue;
        };
        let Ok(outputs) = host.output_devices() else {
            continue;
        };
        for device in outputs {
            if device.name().is_ok_and(|name| device_id(host_id.name(), &name) == id) {
                return Some(device);
            }
        }
    }
    None
}

/// cpal has no device change notification, so the default device is compared this often.
const DEFAULT_DEVICE_POLL: Duration = Duration::from_millis(500);

fn default_device_name() -> Option<String> {
    cpal::default_host().default_output_device().and_then(|device| device.name().ok())
}

fn stream_worker(shared: Arc<Shared>, commands: mpsc::Receiver<Command>) {
    let mut stream: Option<cpal::Stream> = None;
    let mut default_device = None;
    loop {
        let command = match commands.recv_timeout(DEFAULT_DEVICE_POLL) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if shared.watch_default_device.load(Ordering::Relaxed) {
                    let current = default_device_name();
                    if current != default_device {
                        log::info!("Default audio device changed to {current:?}");
                        default_device = current;
                        shared.stop_requested.store(true, Ordering::Relaxed);
                    }
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        match command {
            Command::Open { device_id, reply } => {
                stream = None;
                if device_id.is_none() {
                    default_device = default_device_name();
                }
                let opened = open_stream(&shared, device_id.as_deref());
                let _ = reply.send(opened.map(|s| stream = Some(s)));
            }
            Command::Play(reply) => {
                let result = match &stream {
                    Some(s) => s.play().map_err(|e| anyhow!("{e}")),
                    None => Err(anyhow!("No audio device")),
                };
                let _ = reply.send(result);
            }
            Command::Pause(reply) => {
                let result = match &stream {
                    Some(s) => s.pause().map_err(|e| anyhow!("{e}")),
                    None => Err(anyhow!("No audio device")),
                };
                let _ = reply.send(result);
            }
        }
    }
}

fn open_stream(shared: &Arc<Shared>, device_id: Option<&str>) -> Result<cpal::Stream> {
    let device = match device_id {
        Some(id) => find_device(id).with_context(|| format!("Audio device {id} not found"))?,
        None => cpal::default_host().default_output_device().context("No default audio device")?,
    };
    let config = choose_config(&device)?;
    let sample_format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let stream = match sample_format {
        SampleFormat::F32 => build_stream::<f32>(&device, &stream_config, shared.clone()),
        SampleFormat::I16 => build_stream::<i16>(&device, &stream_config, shared.clone()),
        SampleFormat::U16 => build_stream::<u16>(&device, &stream_config, shared.clone()),
        SampleFormat::I32 => build_stream::<i32>(&device, &stream_config, shared.clone()),
        other => bail!("Unsupported device sample format {other}"),
    }?;
    stream.pause().map_err(|e| anyhow!("{e}"))?;
    Ok(stream)
}

/// 44.1 kHz stereo when the device offers it (f32 preferred), else the device default.
fn choose_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig> {
    let target = cpal::SampleRate(SAMPLE_RATE);
    if let Ok(configs) = device.supported_output_configs() {
        let mut matching: Vec<_> = configs
            .filter(|c| c.channels() as usize == CHANNELS && c.min_sample_rate() <= target && target <= c.max_sample_rate())
            .collect();
        matching.sort_by_key(|c| c.sample_format() != SampleFormat::F32);
        if let Some(config) = matching.into_iter().next() {
            return Ok(config.with_sample_rate(target));
        }
    }
    device.default_output_config().map_err(|e| anyhow!("{e}"))
}

fn build_stream<T>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let device_channels = config.channels as usize;
    let device_rate = config.sample_rate.0;
    let mut resampler = (device_rate != SAMPLE_RATE).then(|| {
        let mut resampler = WdlResampler::new();
        resampler.set_mode(true, 2);
        resampler.set_filter_parms(0.693, 0.707);
        resampler.set_feed_mode(false);
        resampler.set_rates(SAMPLE_RATE as f64, device_rate as f64);
        resampler
    });
    let error_shared = shared.clone();
    let mut stereo = vec![0f32; INITIAL_CALLBACK_FRAMES * CHANNELS];
    let data_callback = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
        let frames = data.len() / device_channels;
        if stereo.len() < frames * CHANNELS {
            stereo.resize(frames * CHANNELS, 0.0);
        }
        let stereo = &mut stereo[..frames * CHANNELS];
        match &mut resampler {
            None => {
                shared.read_source(stereo);
            }
            Some(resampler) => {
                let needed = resampler.resample_prepare(frames as i32, CHANNELS as i32) as usize;
                let input = &mut resampler.prepared_input(CHANNELS as i32)[..needed * CHANNELS];
                shared.read_source(input);
                let produced = resampler.resample_out(stereo, needed as i32, frames as i32, CHANNELS as i32) as usize;
                stereo[produced * CHANNELS..].fill(0.0);
            }
        }
        let volume = f32::from_bits(shared.volume.load(Ordering::Relaxed));
        for (out, frame) in data.chunks_exact_mut(device_channels).zip(stereo.chunks_exact(CHANNELS)) {
            match device_channels {
                1 => out[0] = T::from_sample((frame[0] + frame[1]) * 0.5 * volume),
                _ => {
                    out[0] = T::from_sample(frame[0] * volume);
                    out[1] = T::from_sample(frame[1] * volume);
                    for sample in &mut out[2..] {
                        *sample = T::from_sample(0.0);
                    }
                }
            }
        }
    };
    let error_callback = move |e| {
        log::error!("Audio output error: {e}");
        if error_shared.use_system_default {
            error_shared.stop_requested.store(true, Ordering::Relaxed);
        }
    };
    device.build_output_stream(config, data_callback, error_callback, None).map_err(|e| anyhow!("Failed to init audio device: {e}"))
}

//! cpal-backed implementation of Signal's output-stream contract, plus real
//! output-device enumeration — and, since recording v1, the matching input
//! side ([`CpalInputBackend`], [`enumerate_input_devices`]).
//!
//! This is the first crate in the stack that actually produces sound: it
//! opens a real output stream and pulls interleaved f32 frames from the
//! caller's render callback.
//!
//! # Config negotiation
//!
//! The requested spec is matched against the device's supported configs and
//! the nearest usable config wins (exact rate and channels, then the
//! device's preference order). The handle reports the *negotiated* sample
//! rate and channel count — never the requested values — so hosts can detect
//! a mismatch and recompile their plans at the real rate.
//!
//! # Threading
//!
//! `cpal::Stream` is not `Send` on every platform, so each open stream is
//! owned by a dedicated thread: the stream is built, started, and dropped on
//! that thread, and the handle communicates with it through channels. The
//! render callback itself still runs on the OS audio thread exactly as cpal
//! schedules it; the owner thread just parks until the handle drops.
//!
//! # Real-time posture
//!
//! This crate adds no locks or allocation on the callback path beyond cpal's
//! own internals: the render callback moves into the stream closure once at
//! open time and is called directly. Callers own the rest of the RT contract
//! (see `signal_hardware::output_stream`). The cpal error callback can also
//! run on the audio thread, so it follows the same rules (see
//! `stream_error`).

#![warn(missing_docs)]

mod input;
mod stream_error;

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use signal_hardware::{
    OutputRenderFn, OutputStreamBackend, OutputStreamError, OutputStreamHandle, OutputStreamSpec,
    OutputStreamState,
};

pub use input::{
    default_input_device_name, enumerate_input_devices, CpalInputBackend, CpalInputEndpoint,
    InputChannelDescription, InputDeviceDescription,
};

const STATE_RUNNING: u8 = 0;
const STATE_STOPPED: u8 = 1;
const STATE_FAULTED: u8 = 2;

/// Output backend over the host's default cpal device, or a specific device
/// chosen by name (device selection seam, aura g12.016).
#[derive(Debug, Default)]
pub struct CpalOutputBackend {
    /// OS device name to open on; `None` follows the host default.
    preferred_device: Option<String>,
}

impl CpalOutputBackend {
    /// Construct a backend over the default cpal host's default device.
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a backend that opens streams on the named output device
    /// (as reported by [`enumerate_output_devices`]). Opening fails with a
    /// typed [`OutputStreamError`] when no device by that name exists, so
    /// hosts can fall back to the default device visibly instead of
    /// silently.
    pub fn with_preferred_device(name: impl Into<String>) -> Self {
        Self {
            preferred_device: Some(name.into()),
        }
    }
}

/// A real output device as enumerated by cpal.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputDeviceDescription {
    /// Device name as reported by the OS.
    pub name: String,
    /// Whether this is the host's current default output device.
    pub is_default: bool,
    /// Sample rate of the device's default output config.
    pub default_sample_rate_hz: u32,
    /// Channel count of the device's default output config.
    pub default_channels: u16,
    /// Distinct sample rates supported across the device's output configs
    /// (supported ranges sampled at common audio rates), ascending.
    pub supported_sample_rates_hz: Vec<u32>,
    /// Maximum output channel count across supported configs.
    pub max_channels: u16,
}

const COMMON_RATES_HZ: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Name of the host's current default output device, when one exists and
/// reports a name. Hosts compare this against an open stream's
/// [`OutputStreamHandle::device_name`] to detect that the OS default moved.
pub fn default_output_device_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()
        .and_then(|device| device_name(&device))
}

/// Persisted device selector string matching cpal 0.16's `Device::name()` where
/// cpal 0.18 exposes it:
/// - CoreAudio and WASAPI/ASIO: `description().name()` matches 0.16 directly.
/// - ALSA: `device.id().id()` carries the PCM ID (`"default"`, `"pipewire"`,
///   `"hw:CARD=...,DEV=..."`, `"plughw:CARD=...,DEV=..."`), avoiding 0.18's
///   `"Default Audio Device"` default mismatch and `hw:`/`plughw:` first-line
///   description collisions.
/// - Null: `"null"`, matching 0.16.
pub(crate) fn device_name(device: &cpal::Device) -> Option<String> {
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
    ))]
    if let Ok(id) = device.id() {
        if id.host() == cpal::HostId::Alsa {
            return Some(id.id().to_owned());
        }
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_vendor = "apple",
        target_os = "android",
    )))]
    if let Ok(id) = device.id() {
        if id.host().name() == "Null" {
            return Some("null".to_owned());
        }
    }
    device
        .description()
        .ok()
        .map(|description| description.name().to_owned())
}

/// Enumerate real output devices with their supported configurations.
///
/// Replaces inventory-style device listings (system_profiler parsing) with
/// the same source of truth the streams open against.
pub fn enumerate_output_devices() -> Result<Vec<OutputDeviceDescription>, OutputStreamError> {
    let host = cpal::default_host();
    let default_name = default_output_device_name();
    let devices = host
        .output_devices()
        .map_err(|error| OutputStreamError::new(format!("enumerate output devices: {error}")))?;

    let mut descriptions = Vec::new();
    for device in devices {
        let Some(name) = device_name(&device) else {
            continue;
        };
        let Ok(default_config) = device.default_output_config() else {
            continue;
        };
        let mut rates = Vec::new();
        let mut max_channels = default_config.channels();
        if let Ok(configs) = device.supported_output_configs() {
            for config in configs {
                max_channels = max_channels.max(config.channels());
                for rate in COMMON_RATES_HZ {
                    if config.contains_rate(rate) && !rates.contains(&rate) {
                        rates.push(rate);
                    }
                }
            }
        }
        rates.sort_unstable();
        descriptions.push(OutputDeviceDescription {
            is_default: default_name.as_deref() == Some(name.as_str()),
            default_sample_rate_hz: default_config.sample_rate(),
            default_channels: default_config.channels(),
            supported_sample_rates_hz: rates,
            max_channels,
            name,
        });
    }
    Ok(descriptions)
}

/// Pick the best supported config for `spec` on `device`.
///
/// Preference order: exact channels with the exact rate, then exact channels
/// with the nearest supported rate, then the device default config. The
/// result is what the stream actually runs at.
fn negotiate_config(
    device: &cpal::Device,
    spec: &OutputStreamSpec,
) -> Result<cpal::StreamConfig, OutputStreamError> {
    let default_config: cpal::StreamConfig = device
        .default_output_config()
        .map_err(|error| OutputStreamError::new(format!("default output config: {error}")))?
        .into();

    let mut best: Option<(u32, cpal::StreamConfig)> = None;
    if let Ok(configs) = device.supported_output_configs() {
        for config in configs {
            if config.channels() != spec.channels {
                continue;
            }
            let rate = spec
                .sample_rate_hz
                .clamp(config.min_sample_rate(), config.max_sample_rate());
            let distance = rate.abs_diff(spec.sample_rate_hz);
            let candidate = cpal::StreamConfig {
                channels: config.channels(),
                sample_rate: rate,
                buffer_size: cpal::BufferSize::Default,
            };
            if best
                .as_ref()
                .map(|(best_distance, _)| distance < *best_distance)
                .unwrap_or(true)
            {
                let exact = distance == 0;
                best = Some((distance, candidate));
                if exact {
                    break;
                }
            }
        }
    }

    let mut config = best.map(|(_, config)| config).unwrap_or(default_config);
    if let Some(buffer_frames) = spec.buffer_frames {
        config.buffer_size = cpal::BufferSize::Fixed(buffer_frames);
    }
    Ok(config)
}

/// Handle over a stream owned by its dedicated thread. Dropping signals the
/// owner thread, which drops the stream on the thread that built it.
struct CpalOutputStream {
    state: Arc<AtomicU8>,
    /// First fatal cpal stream error. The error callback parks it here without
    /// allocating or blocking; `last_error` formats it on the caller's thread.
    last_error: stream_error::ErrorSlot,
    /// Most recent callback→DAC latency in µs, stored by the data callback
    /// from cpal's `OutputCallbackInfo` timestamps. 0 = not yet observed.
    latency_micros: Arc<AtomicU64>,
    sample_rate_hz: u32,
    channels: u16,
    device_name: Option<String>,
    stop: Option<mpsc::Sender<()>>,
    owner: Option<std::thread::JoinHandle<()>>,
}

impl OutputStreamHandle for CpalOutputStream {
    fn state(&self) -> OutputStreamState {
        match self.state.load(Ordering::Acquire) {
            STATE_RUNNING => OutputStreamState::Running,
            STATE_STOPPED => OutputStreamState::Stopped,
            _ => OutputStreamState::Faulted,
        }
    }

    fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn last_error(&self) -> Option<String> {
        stream_error::last_error(&self.last_error)
    }

    fn output_latency_micros(&self) -> Option<u64> {
        match self.latency_micros.load(Ordering::Relaxed) {
            0 => None,
            micros => Some(micros),
        }
    }

    fn device_name(&self) -> Option<String> {
        self.device_name.clone()
    }
}

impl Drop for CpalOutputStream {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
        if self.state.load(Ordering::Acquire) == STATE_RUNNING {
            self.state.store(STATE_STOPPED, Ordering::Release);
        }
    }
}

impl OutputStreamBackend for CpalOutputBackend {
    fn open_output_stream(
        &self,
        spec: OutputStreamSpec,
        mut render: OutputRenderFn,
    ) -> Result<Box<dyn OutputStreamHandle>, OutputStreamError> {
        let state = Arc::new(AtomicU8::new(STATE_RUNNING));
        let thread_state = Arc::clone(&state);
        let last_error: stream_error::ErrorSlot = Arc::new(Mutex::new(None));
        let thread_last_error = Arc::clone(&last_error);
        let latency_micros = Arc::new(AtomicU64::new(0));
        let thread_latency = Arc::clone(&latency_micros);
        type Negotiated = (u32, u16, Option<String>);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Negotiated, OutputStreamError>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let preferred_device = self.preferred_device.clone();

        // The stream lives and dies on this thread; cpal::Stream is not Send
        // on every platform, so it never crosses a thread boundary.
        let owner = std::thread::Builder::new()
            .name("signal-output-stream".to_string())
            .spawn(move || {
                let open = (|| {
                    let host = cpal::default_host();
                    let device = match preferred_device.as_deref() {
                        // Named device: resolve against the same enumeration
                        // the pickers list; a missing name is a typed error,
                        // never a silent fallback (the host owns fallback).
                        Some(name) => host
                            .output_devices()
                            .map_err(|error| {
                                OutputStreamError::new(format!("enumerate output devices: {error}"))
                            })?
                            .find(|device| device_name(device).as_deref() == Some(name))
                            .ok_or_else(|| {
                                OutputStreamError::new(format!("output device not found: {name}"))
                            })?,
                        None => host
                            .default_output_device()
                            .ok_or_else(|| OutputStreamError::new("no default output device"))?,
                    };
                    let device_name = device_name(&device);
                    let config = negotiate_config(&device, &spec)?;
                    let on_error = stream_error::error_callback(
                        Arc::clone(&thread_state),
                        STATE_FAULTED,
                        Arc::clone(&thread_last_error),
                    );
                    let callback_latency = Arc::clone(&thread_latency);
                    let stream = device
                        .build_output_stream(
                            config,
                            move |frames: &mut [f32], info: &cpal::OutputCallbackInfo| {
                                // Output latency = when this buffer will hit
                                // the DAC minus when the callback ran. RT-safe:
                                // StreamInstant subtraction plus one atomic
                                // store, no allocation. Early callbacks may
                                // not have a usable pair (`None`): keep the
                                // last observation (0 = never observed).
                                let timestamp = info.timestamp();
                                if let Some(latency) = timestamp
                                    .playback
                                    .checked_duration_since(timestamp.callback)
                                {
                                    callback_latency
                                        .store(latency.as_micros() as u64, Ordering::Relaxed);
                                }
                                render(frames);
                            },
                            on_error,
                            None,
                        )
                        .map_err(|error| {
                            OutputStreamError::new(format!("build output stream: {error}"))
                        })?;
                    stream.play().map_err(|error| {
                        OutputStreamError::new(format!("start output stream: {error}"))
                    })?;
                    Ok((stream, (config.sample_rate, config.channels, device_name)))
                })();

                match open {
                    Ok((stream, negotiated)) => {
                        if ready_tx.send(Ok(negotiated)).is_err() {
                            return;
                        }
                        // Park until the handle drops (sender disconnects).
                        let _ = stop_rx.recv();
                        drop(stream);
                        if thread_state.load(Ordering::Acquire) == STATE_RUNNING {
                            thread_state.store(STATE_STOPPED, Ordering::Release);
                        }
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            })
            .map_err(|error| OutputStreamError::new(format!("spawn stream thread: {error}")))?;

        let negotiated = ready_rx
            .recv()
            .map_err(|_| OutputStreamError::new("stream thread exited before reporting"))?;
        match negotiated {
            Ok((sample_rate_hz, channels, device_name)) => Ok(Box::new(CpalOutputStream {
                state,
                last_error,
                latency_micros,
                sample_rate_hz,
                channels,
                device_name,
                stop: Some(stop_tx),
                owner: Some(owner),
            })),
            Err(error) => {
                let _ = owner.join();
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::traits::HostTrait;

    /// Smoke test against real hardware; skips quietly when no output device
    /// is available (CI).
    #[test]
    fn opens_negotiates_and_reports_honestly() {
        if cpal::default_host().default_output_device().is_none() {
            eprintln!("no output device; skipping");
            return;
        }
        let backend = CpalOutputBackend::new();
        let stream = backend
            .open_output_stream(
                OutputStreamSpec {
                    sample_rate_hz: 48_000,
                    channels: 2,
                    buffer_frames: Some(256),
                },
                Box::new(|frames| frames.fill(0.0)),
            )
            .expect("open output stream");
        assert_eq!(stream.state(), OutputStreamState::Running);
        // Negotiated values are real device properties, never echoes.
        assert!(stream.sample_rate_hz() > 0);
        assert!(stream.channels() > 0);
        // The opened device's identity is recorded for default-drift checks.
        assert!(stream.device_name().is_some(), "device name recorded");
        // Output latency comes from real callback timestamps; give the
        // stream a few hundred ms of callbacks to observe one.
        let mut measured = None;
        for _ in 0..50 {
            measured = stream.output_latency_micros();
            if measured.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let latency = measured.expect("output latency observed from callback timestamps");
        assert!(latency > 0);
        eprintln!(
            "measured output latency: {latency} us on {:?}",
            stream.device_name()
        );
        drop(stream);
    }

    /// A preferred device that does not exist is a typed open error — never
    /// a silent fallback to the default device. Deterministic on any machine
    /// (the name cannot exist).
    #[test]
    fn preferred_device_not_found_is_a_typed_error() {
        let backend = CpalOutputBackend::with_preferred_device("signal-test-no-such-device-7f3a");
        let result = backend.open_output_stream(
            OutputStreamSpec {
                sample_rate_hz: 48_000,
                channels: 2,
                buffer_frames: None,
            },
            Box::new(|frames| frames.fill(0.0)),
        );
        let error = result.err().expect("open must fail for a missing device");
        assert!(
            error.message.contains("output device not found"),
            "unexpected error: {}",
            error.message
        );
    }

    #[test]
    fn enumerates_output_devices_when_present() {
        let devices = enumerate_output_devices().expect("enumerate");
        if devices.is_empty() {
            eprintln!("no output devices; skipping");
            return;
        }
        assert!(devices.iter().any(|device| device.is_default));
        for device in &devices {
            assert!(device.default_sample_rate_hz > 0);
            assert!(device.max_channels > 0);
        }
    }
}

//! System audio output through cpal (WASAPI shared mode on Windows).
//!
//! The device and its format are resolved when the output is created (a cheap
//! query, no stream); the stream itself is opened on the first `start` and
//! released by `close`. When the stream is invalidated (default device switch,
//! headset unplugged) the output reopens on the new default device.

use super::render::{RenderShared, Renderer};
use super::{AudioOutput, OutputEvent, OutputFormat};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use gengfi_model::{GengfiError, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// What an output is, for the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputSort {
    /// The device's own speaker.
    Speaker,
    /// Wired headphones or headset.
    Headphones,
    Bluetooth,
    Usb,
    Other,
}

/// One audio output the system offers right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputChoice {
    pub id: String,
    pub name: String,
    pub sort: OutputSort,
}

/// The output picked in the app (`None` = the system's choice), and a counter
/// bumped on each change so the open output moves over.
static CHOSEN: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);
static CHOSEN_GEN: AtomicU64 = AtomicU64::new(0);

/// Outputs the system offers right now (speaker, headphones, Bluetooth…),
/// without duplicates or call-only devices.
pub fn outputs() -> Vec<OutputChoice> {
    use cpal::{DeviceType, InterfaceType};
    let Ok(devices) = cpal::default_host().output_devices() else { return Vec::new() };
    let mut out: Vec<OutputChoice> = Vec::new();
    for d in devices {
        let (Ok(id), Ok(desc)) = (d.id(), d.description()) else { continue };
        let sort = match (desc.device_type(), desc.interface_type()) {
            (DeviceType::Earpiece | DeviceType::Microphone | DeviceType::Virtual, _) => continue,
            (_, InterfaceType::Bluetooth) => OutputSort::Bluetooth,
            (_, InterfaceType::Usb) => OutputSort::Usb,
            (DeviceType::Speaker, InterfaceType::BuiltIn) => OutputSort::Speaker,
            (DeviceType::Headphones | DeviceType::Headset, _) => OutputSort::Headphones,
            (_, InterfaceType::Hdmi | InterfaceType::Line) => OutputSort::Other,
            // Internal buses, telephony, tuners…: not places to listen.
            _ => continue,
        };
        let name = desc.name().to_string();
        // One entry per device: the phone's speakers, and a Bluetooth
        // device's music and call profiles, would show twice.
        if out.iter().any(|o| o.sort == sort && (sort == OutputSort::Speaker || o.name == name)) {
            continue;
        }
        out.push(OutputChoice { id: id.to_string(), name, sort });
    }
    out
}

/// Sends the sound to `id` (from [`outputs`]); `None` lets the system choose.
pub fn choose_output(id: Option<String>) {
    *CHOSEN.lock() = id;
    CHOSEN_GEN.fetch_add(1, Ordering::Relaxed);
}

/// The output picked with [`choose_output`], if any.
pub fn chosen_output() -> Option<String> {
    CHOSEN.lock().clone()
}

/// Flags raised by the cpal error callback.
#[derive(Debug, Default)]
struct DeviceFlags {
    /// The stream is dead: rebuild it (on the new default device).
    reopen: AtomicBool,
    /// The OS rerouted the stream itself; only notify.
    rerouted: AtomicBool,
}

/// cpal-backed output.
pub struct CpalOutput {
    shared: Arc<RenderShared>,
    wanted: Option<String>,
    host: cpal::Host,
    device: Option<cpal::Device>,
    name: Option<String>,
    config: Option<(StreamConfig, SampleFormat)>,
    stream: Option<cpal::Stream>,
    flags: Arc<DeviceFlags>,
    /// [`CHOSEN_GEN`] when the device was last picked.
    chosen_gen: u64,
}

impl std::fmt::Debug for CpalOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpalOutput")
            .field("device", &self.name)
            .field("open", &self.stream.is_some())
            .finish_non_exhaustive()
    }
}

impl CpalOutput {
    /// Resolves the device (`wanted` = case-insensitive name substring, `None` =
    /// system default) and its format. Never opens a stream.
    pub fn new(shared: Arc<RenderShared>, wanted: Option<String>) -> Self {
        let mut out = Self {
            shared,
            wanted,
            host: cpal::default_host(),
            device: None,
            name: None,
            config: None,
            stream: None,
            flags: Arc::new(DeviceFlags::default()),
            chosen_gen: CHOSEN_GEN.load(Ordering::Relaxed),
        };
        out.resolve();
        out
    }

    /// Picks the device and stream config (falls back to the default device
    /// when the wanted one is missing).
    fn resolve(&mut self) {
        let device = self.find_wanted().or_else(|| self.host.default_output_device());
        self.name = device.as_ref().and_then(device_name);
        self.config = device.as_ref().and_then(|d| match pick_config(d) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(error = %e, "audio device has no usable output config");
                None
            }
        });
        self.device = device;
    }

    fn find_wanted(&self) -> Option<cpal::Device> {
        if let Some(id) = chosen_output() {
            let found = self.host.output_devices().ok()?.find(|d| d.id().is_ok_and(|i| i.to_string() == id));
            if found.is_some() {
                return found;
            }
        }
        self.find_wanted_by_name()
    }

    fn find_wanted_by_name(&self) -> Option<cpal::Device> {
        let wanted = self.wanted.as_deref()?.to_lowercase();
        let devices = self.host.output_devices().ok()?;
        let found = devices.into_iter().find(|d| device_name(d).is_some_and(|n| n.to_lowercase().contains(&wanted)));
        if found.is_none() {
            tracing::warn!(device = %wanted, "configured audio device not found, using the default");
        }
        found
    }

    fn open(&mut self) -> Result<()> {
        if self.stream.is_some() {
            return Ok(());
        }
        if self.device.is_none() || self.config.is_none() {
            self.resolve();
        }
        let (Some(device), Some((config, format))) = (&self.device, self.config) else {
            return Err(GengfiError::audio("no audio output device"));
        };
        self.flags.reopen.store(false, Ordering::Relaxed);
        let stream = match format {
            SampleFormat::F32 => build::<f32>(device, config, &self.shared, &self.flags),
            SampleFormat::I16 => build::<i16>(device, config, &self.shared, &self.flags),
            SampleFormat::U16 => build::<u16>(device, config, &self.shared, &self.flags),
            SampleFormat::I32 => build::<i32>(device, config, &self.shared, &self.flags),
            other => return Err(GengfiError::unsupported(format!("device sample format {other:?}"))),
        }
        .map_err(|e| GengfiError::audio(format!("cannot open audio device: {e}")))?;
        stream.play().map_err(|e| GengfiError::audio(format!("cannot start audio device: {e}")))?;
        tracing::info!(device = ?self.name, rate = config.sample_rate, channels = config.channels, ?format, "audio device opened");
        self.stream = Some(stream);
        Ok(())
    }
}

impl AudioOutput for CpalOutput {
    fn format(&self) -> OutputFormat {
        self.config.map(|(c, _)| OutputFormat { sample_rate: c.sample_rate, channels: c.channels }).unwrap_or_default()
    }

    fn device_name(&self) -> Option<String> {
        self.name.clone()
    }

    fn start(&mut self) -> Result<()> {
        self.open()?;
        self.shared.set_playing(true);
        Ok(())
    }

    fn pause(&mut self) {
        self.shared.set_playing(false);
    }

    fn close(&mut self) {
        self.shared.set_playing(false);
        if self.stream.take().is_some() {
            tracing::info!(device = ?self.name, "audio device closed");
        }
    }

    fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    fn poll_event(&mut self) -> Option<OutputEvent> {
        let chosen = CHOSEN_GEN.load(Ordering::Relaxed);
        if chosen != self.chosen_gen {
            self.chosen_gen = chosen;
            self.flags.reopen.store(true, Ordering::Relaxed);
        }
        if self.flags.reopen.swap(false, Ordering::Relaxed) {
            let was_open = self.stream.take().is_some();
            let playing = self.shared.is_playing();
            self.resolve();
            let name = self.name.clone().unwrap_or_else(|| "none".into());
            if was_open {
                if let Err(e) = self.open() {
                    return Some(OutputEvent::Failed(e.message));
                }
                self.shared.set_playing(playing);
            }
            return Some(OutputEvent::DeviceChanged { name, format: self.format() });
        }
        if self.flags.rerouted.swap(false, Ordering::Relaxed) {
            self.resolve();
            let name = self.name.clone().unwrap_or_else(|| "default".into());
            return Some(OutputEvent::DeviceChanged { name, format: self.format() });
        }
        None
    }
}

fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|desc| desc.name().to_string())
}

/// The device's default config when its sample format is supported, otherwise
/// an f32/i16 config at the same rate.
fn pick_config(device: &cpal::Device) -> Result<(StreamConfig, SampleFormat), cpal::Error> {
    let default = device.default_output_config()?;
    let supported =
        |f: SampleFormat| matches!(f, SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16 | SampleFormat::I32);
    if supported(default.sample_format()) {
        return Ok((default.config(), default.sample_format()));
    }
    let rate = default.sample_rate();
    for wanted in [SampleFormat::F32, SampleFormat::I16] {
        let found = device
            .supported_output_configs()?
            .filter(|r| r.sample_format() == wanted)
            .find_map(|r| r.try_with_sample_rate(rate));
        if let Some(c) = found {
            return Ok((c.config(), wanted));
        }
    }
    Ok((default.config(), default.sample_format()))
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    shared: &Arc<RenderShared>,
    flags: &Arc<DeviceFlags>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let channels = usize::from(config.channels.max(1));
    let shared = shared.clone();
    let flags = flags.clone();
    let mut renderer = Renderer::new();
    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _info| {
            renderer.render(&shared, data, channels, T::EQUILIBRIUM, T::from_sample);
        },
        move |err: cpal::Error| match err.kind() {
            cpal::ErrorKind::DeviceChanged => flags.rerouted.store(true, Ordering::Relaxed),
            cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable => {
                flags.reopen.store(true, Ordering::Relaxed);
            }
            cpal::ErrorKind::Xrun => tracing::debug!("audio device xrun"),
            _ => tracing::warn!(error = %err, "audio device error"),
        },
        None,
    )
}

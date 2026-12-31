use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use shared_errors::{Error, Result};

use crate::model::PcmSound;

#[derive(Default)]
struct Transport {
    frame: AtomicU64,
    side: AtomicUsize,
    playing: AtomicBool,
    failed: AtomicBool,
}

pub struct SoundPlayer {
    stream: Stream,
    transport: Arc<Transport>,
    device_rate: u32,
    seconds: f32,
}

fn refused(error: impl std::fmt::Display) -> Error {
    Error::Validation { reason: error.to_string() }
}

fn sample_at(sound: &PcmSound, seconds: f64, channel: usize) -> f32 {
    let place = seconds * f64::from(sound.facts.rate);
    let frame = place as usize;
    if frame >= sound.facts.frames {
        return 0.0;
    }
    let read = |frame: usize| {
        let at = frame * sound.width + channel.min(sound.width - 1);
        f32::from(sound.samples[at]) / f32::from(i16::MAX)
    };
    let here = read(frame);
    let next = read((frame + 1).min(sound.facts.frames - 1));
    here + (next - here) * (place.fract() as f32)
}

fn output<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    sides: [Option<PcmSound>; 2],
    transport: Arc<Transport>,
    seconds: f32,
) -> Result<Stream> {
    let channels = usize::from(config.channels).max(1);
    let rate = f64::from(config.sample_rate.0);
    let end = (f64::from(seconds) * rate) as u64;
    let failed = Arc::clone(&transport);
    device
        .build_output_stream(
            config,
            move |buffer: &mut [T], _: &cpal::OutputCallbackInfo| {
                for frame in buffer.chunks_mut(channels) {
                    let playing = transport.playing.load(Ordering::Acquire);
                    let at = transport.frame.load(Ordering::Acquire);
                    let side = sides.get(transport.side.load(Ordering::Acquire));
                    let sound = side.and_then(Option::as_ref);
                    for (channel, slot) in frame.iter_mut().enumerate() {
                        let value = match sound {
                            Some(sound) if playing => sample_at(sound, at as f64 / rate, channel),
                            _ => 0.0,
                        };
                        *slot = T::from_sample(value);
                    }
                    if playing {
                        transport.frame.fetch_add(1, Ordering::AcqRel);
                        if at + 1 >= end {
                            transport.playing.store(false, Ordering::Release);
                        }
                    }
                }
            },
            move |_| failed.failed.store(true, Ordering::Release),
            None,
        )
        .map_err(refused)
}

impl SoundPlayer {
    pub fn open(sides: [Option<PcmSound>; 2], side: usize) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| refused(crate::copy::SOUND_NO_OUTPUT))?;
        let supported = device.default_output_config().map_err(refused)?;
        let config = supported.config();
        let seconds =
            sides.iter().flatten().map(|sound| sound.facts.seconds()).fold(0.0_f32, f32::max);
        let transport = Arc::new(Transport::default());
        transport.side.store(side, Ordering::Release);
        let shared = Arc::clone(&transport);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, &config, sides, shared, seconds),
            SampleFormat::I16 => output::<i16>(&device, &config, sides, shared, seconds),
            SampleFormat::U16 => output::<u16>(&device, &config, sides, shared, seconds),
            format => Err(refused(format)),
        }?;
        Ok(Self { stream, transport, device_rate: config.sample_rate.0, seconds })
    }

    pub fn play(&self) -> Result<()> {
        if self.position() >= self.seconds {
            self.seek(0.0);
        }
        self.stream.play().map_err(refused)?;
        self.transport.playing.store(true, Ordering::Release);
        Ok(())
    }

    pub fn pause(&self) {
        self.transport.playing.store(false, Ordering::Release);
    }

    pub fn is_playing(&self) -> bool {
        self.transport.playing.load(Ordering::Acquire)
    }

    pub fn has_failed(&self) -> bool {
        self.transport.failed.load(Ordering::Acquire)
    }

    pub fn position(&self) -> f32 {
        self.transport.frame.load(Ordering::Acquire) as f32 / self.device_rate as f32
    }

    pub fn seek(&self, seconds: f32) {
        let frame = (seconds.clamp(0.0, self.seconds) * self.device_rate as f32) as u64;
        self.transport.frame.store(frame, Ordering::Release);
    }

    pub fn set_side(&self, side: usize) {
        self.transport.side.store(side, Ordering::Release);
    }
}

use std::io::Cursor;
use std::pin::Pin;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gpui::SvgRenderer;
use image::{ImageFormat, Rgba, RgbaImage};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use shared_errors::Error;
use shared_types::{BlobRefusal, ImageBlobRead, SoundBlobRead, UassetAbsence};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as CodecError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::copy;
use crate::model::{ImagePreview, ReadyImage, image_preview};
use crate::theme;

pub const MAX_SOUND_CHANNELS: usize = 8;
pub const MAX_SOUND_RATE: u32 = 192_000;
pub const MAX_SOUND_FRAMES: usize = 30_000_000;
pub const SPECTRUM_COLUMNS: usize = 1024;
pub const SPECTRUM_BINS: usize = 256;

const FFT_SIZE: usize = SPECTRUM_BINS * 4;
const WINDOWS_PER_COLUMN: usize = 4;
const SPECTRUM_FLOOR_DB: f32 = -96.0;
const PICTURE_MIME: &str = "image/png";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundFault {
    Unsupported,
    Malformed,
    TooLong,
    TooManyChannels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoundFacts {
    pub rate: u32,
    pub channels: usize,
    pub frames: usize,
    pub damaged: bool,
}

impl SoundFacts {
    pub fn seconds(&self) -> f32 {
        self.frames as f32 / self.rate as f32
    }
}

pub struct PcmSound {
    pub facts: SoundFacts,
    pub width: usize,
    pub samples: Vec<i16>,
}

pub struct Spectrum {
    pub seconds: f32,
    pub rate: u32,
    pub columns: usize,
    pub levels: Vec<u8>,
    pub peaks: Vec<(i16, i16)>,
}

impl Spectrum {
    fn level_at(&self, seconds: f32, hertz: f32) -> u8 {
        let nyquist = self.rate as f32 / 2.0;
        if seconds >= self.seconds || hertz >= nyquist {
            return 0;
        }
        let column =
            ((seconds / self.seconds * self.columns as f32) as usize).min(self.columns - 1);
        let bin = ((hertz / nyquist * SPECTRUM_BINS as f32) as usize).min(SPECTRUM_BINS - 1);
        self.levels[column * SPECTRUM_BINS + bin]
    }
}

pub fn decode_sound(bytes: Arc<[u8]>) -> Result<PcmSound, SoundFault> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(&Hint::new(), stream, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|_| SoundFault::Unsupported)?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or(SoundFault::Unsupported)?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| SoundFault::Unsupported)?;
    let mut shape: Option<(u32, usize)> = None;
    let mut samples: Vec<i16> = Vec::new();
    let mut frames = 0;
    let mut damaged = false;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(CodecError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => return Err(SoundFault::Malformed),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(CodecError::DecodeError(_)) => {
                damaged = true;
                continue;
            }
            Err(_) => return Err(SoundFault::Malformed),
        };
        let spec = *decoded.spec();
        let found = (spec.rate, spec.channels.count());
        let (rate, channels) = *shape.get_or_insert(found);
        if found != (rate, channels) || rate == 0 || channels == 0 || rate > MAX_SOUND_RATE {
            return Err(SoundFault::Malformed);
        }
        if channels > MAX_SOUND_CHANNELS {
            return Err(SoundFault::TooManyChannels);
        }
        let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        frames += buffer.samples().len() / channels;
        if frames > MAX_SOUND_FRAMES {
            return Err(SoundFault::TooLong);
        }
        for frame in buffer.samples().chunks_exact(channels) {
            samples.extend_from_slice(&frame[..channels.min(2)]);
        }
    }
    match shape {
        Some((rate, channels)) if frames > 0 => Ok(PcmSound {
            facts: SoundFacts { rate, channels, frames, damaged },
            width: channels.min(2),
            samples,
        }),
        _ => Err(SoundFault::Malformed),
    }
}

pub fn spectrum(sound: &PcmSound) -> Spectrum {
    let frames = sound.facts.frames;
    let columns = frames.div_ceil(FFT_SIZE).clamp(1, SPECTRUM_COLUMNS);
    let mono = |frame: usize| {
        let start = frame * sound.width;
        let sum: i32 =
            sound.samples[start..start + sound.width].iter().map(|s| i32::from(*s)).sum();
        (sum / sound.width as i32) as i16
    };
    let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
    let hann: Vec<f32> = (0..FFT_SIZE)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_SIZE as f32).cos())
        .collect();
    let full_scale = f32::from(i16::MAX) * FFT_SIZE as f32 / 4.0;
    let mut levels = vec![0_u8; columns * SPECTRUM_BINS];
    let mut peaks = Vec::with_capacity(columns);
    let mut window = vec![Complex::new(0.0_f32, 0.0); FFT_SIZE];
    for (column, levels) in levels.as_chunks_mut::<SPECTRUM_BINS>().0.iter_mut().enumerate() {
        let start = column * frames / columns;
        let end = ((column + 1) * frames / columns).max(start + 1);
        peaks.push(
            (start..end).map(mono).fold((0, 0), |(low, high): (i16, i16), sample| {
                (low.min(sample), high.max(sample))
            }),
        );
        let windows = (end - start).div_ceil(FFT_SIZE).min(WINDOWS_PER_COLUMN);
        for index in 0..windows {
            let at = start + index * (end - start) / windows;
            for (offset, value) in window.iter_mut().enumerate() {
                let frame = at + offset;
                let sample = if frame < frames { f32::from(mono(frame)) } else { 0.0 };
                *value = Complex::new(sample * hann[offset], 0.0);
            }
            fft.process(&mut window);
            for (bin, level) in levels.iter_mut().enumerate() {
                let magnitude = window[bin * 2].norm().max(window[bin * 2 + 1].norm());
                let decibels = 20.0 * (magnitude / full_scale).log10();
                let share = 1.0 - (decibels / SPECTRUM_FLOOR_DB).clamp(0.0, 1.0);
                *level = (*level).max((share * f32::from(u8::MAX)) as u8);
            }
        }
    }
    Spectrum { seconds: sound.facts.seconds(), rate: sound.facts.rate, columns, levels, peaks }
}

fn blend(from: u32, to: u32, share: f32) -> Rgba<u8> {
    let channel = |shift: u32| {
        let (a, b) = (((from >> shift) & 0xff) as f32, ((to >> shift) & 0xff) as f32);
        (a + (b - a) * share.clamp(0.0, 1.0)) as u8
    };
    Rgba([channel(16), channel(8), channel(0), u8::MAX])
}

fn heat(level: u8) -> Rgba<u8> {
    let stops = theme::SOUND_SPECTRUM_STOPS;
    let place = f32::from(level) / f32::from(u8::MAX) * (stops.len() - 1) as f32;
    let index = (place as usize).min(stops.len() - 2);
    blend(stops[index], stops[index + 1], place - index as f32)
}

pub fn spectrum_picture(spectrum: &Spectrum) -> RgbaImage {
    let wave = theme::SOUND_WAVE_ROWS;
    let middle = wave as f32 / 2.0;
    let row = |sample: i16| middle - f32::from(sample) / f32::from(i16::MAX) * middle;
    RgbaImage::from_fn(spectrum.columns as u32, wave + SPECTRUM_BINS as u32, |x, y| {
        let column = x as usize;
        if y < wave {
            let (low, high) = spectrum.peaks[column];
            let lit = y as f32 >= row(high).floor() && y as f32 <= row(low);
            let share = f32::from(u8::from(lit));
            return blend(theme::SOUND_SPECTRUM_STOPS[0], theme::SOUND_WAVE_COLOR, share);
        }
        let bin = SPECTRUM_BINS - 1 - (y - wave) as usize;
        heat(spectrum.levels[column * SPECTRUM_BINS + bin])
    })
}

pub fn difference_picture(before: &Spectrum, after: &Spectrum) -> RgbaImage {
    let seconds = before.seconds.max(after.seconds);
    let nyquist = before.rate.max(after.rate) as f32 / 2.0;
    let (width, height) = (SPECTRUM_COLUMNS as u32, SPECTRUM_BINS as u32);
    RgbaImage::from_fn(width, height, |x, y| {
        let time = (x as f32 + 0.5) / width as f32 * seconds;
        let hertz = ((height - 1 - y) as f32 + 0.5) / height as f32 * nyquist;
        let change =
            i16::from(after.level_at(time, hertz)) - i16::from(before.level_at(time, hertz));
        let color = if change > 0 { theme::SOUND_LOUDER_COLOR } else { theme::SOUND_QUIETER_COLOR };
        let share = f32::from(change.unsigned_abs()) / f32::from(u8::MAX);
        blend(theme::SOUND_SPECTRUM_STOPS[0], color, share * theme::SOUND_DIFFERENCE_GAIN)
    })
}

pub fn png_picture(picture: &RgbaImage, renderer: SvgRenderer) -> Result<ReadyImage, Error> {
    let mut bytes = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let size = bytes.len() as u64;
    let read = ImageBlobRead::Ready { mime_type: PICTURE_MIME.to_owned(), bytes, size };
    match image_preview(read, false, renderer) {
        (ImagePreview::Ready(ready), _) => Ok(ready),
        (ImagePreview::Notice(_), Some(error)) => Err(error),
        (ImagePreview::Notice(notice), None) => {
            Err(Error::Validation { reason: notice.line().to_owned() })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundNotice {
    Refused(BlobRefusal),
    Broken(SoundFault),
    ReadFailed,
}

impl SoundNotice {
    pub fn line(self) -> &'static str {
        match self {
            Self::Refused(BlobRefusal::TooLarge { .. }) => copy::SOUND_TOO_LARGE.as_str(),
            Self::Refused(BlobRefusal::LfsNotDownloaded { .. }) => {
                copy::IMAGE_LFS_NOT_DOWNLOADED.as_str()
            }
            Self::Refused(BlobRefusal::LfsDamaged { .. }) => copy::IMAGE_LFS_DAMAGED.as_str(),
            Self::Refused(BlobRefusal::Unavailable { reason }) => match reason {
                UassetAbsence::Missing => copy::UASSET_FILE_MISSING.as_str(),
                UassetAbsence::NotRegularFile => copy::UASSET_NOT_A_FILE.as_str(),
                UassetAbsence::ObjectMissing => copy::UASSET_OBJECT_MISSING.as_str(),
                UassetAbsence::Unreadable => copy::UASSET_UNREADABLE.as_str(),
                UassetAbsence::ReadFailed => copy::UASSET_ABSENT.as_str(),
            },
            Self::Broken(SoundFault::Unsupported) => copy::SOUND_UNSUPPORTED.as_str(),
            Self::Broken(SoundFault::Malformed) => copy::SOUND_MALFORMED.as_str(),
            Self::Broken(SoundFault::TooLong) => copy::SOUND_TOO_LONG.as_str(),
            Self::Broken(SoundFault::TooManyChannels) => copy::SOUND_TOO_MANY_CHANNELS.as_str(),
            Self::ReadFailed => copy::UASSET_ABSENT.as_str(),
        }
    }
}

pub type SoundLoading = Pin<Box<dyn Future<Output = Result<PcmSound, Error>> + Send>>;
pub type SoundSamples = Arc<dyn Fn() -> SoundLoading + Send + Sync>;

pub struct SoundReady {
    pub facts: SoundFacts,
    pub spectrum: Spectrum,
    pub picture: ReadyImage,
    pub samples: SoundSamples,
}

#[derive(Clone)]
pub enum SoundPreview {
    Loading,
    Ready(Arc<SoundReady>),
    Notice(SoundNotice),
}

fn opened_sound(read: SoundBlobRead) -> Result<PcmSound, (SoundNotice, Option<Box<Error>>)> {
    let bytes_base64 = match read {
        SoundBlobRead::Ready { bytes_base64 } => bytes_base64,
        SoundBlobRead::Refused { refusal } => return Err((SoundNotice::Refused(refusal), None)),
    };
    let bytes = STANDARD.decode(bytes_base64).map_err(|error| {
        (SoundNotice::ReadFailed, Some(Box::new(Error::Validation { reason: error.to_string() })))
    })?;
    decode_sound(bytes.into()).map_err(|fault| (SoundNotice::Broken(fault), None))
}

pub fn sound_samples(read: SoundBlobRead) -> Result<PcmSound, Error> {
    opened_sound(read).map_err(|(notice, error)| match error {
        Some(error) => *error,
        None => Error::Validation { reason: notice.line().to_owned() },
    })
}

pub type LoadedSound = (SoundPreview, Option<Error>);

pub fn sound_preview(
    read: SoundBlobRead,
    samples: SoundSamples,
    renderer: SvgRenderer,
) -> LoadedSound {
    let sound = match opened_sound(read) {
        Ok(sound) => sound,
        Err((notice, error)) => return (SoundPreview::Notice(notice), error.map(|error| *error)),
    };
    let spectrum = spectrum(&sound);
    match png_picture(&spectrum_picture(&spectrum), renderer) {
        Ok(picture) => {
            let ready = SoundReady { facts: sound.facts, spectrum, picture, samples };
            (SoundPreview::Ready(Arc::new(ready)), None)
        }
        Err(error) => (SoundPreview::Notice(SoundNotice::ReadFailed), Some(error)),
    }
}

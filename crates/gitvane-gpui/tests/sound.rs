use std::sync::Arc;

use gitvane_gpui::copy::WORKING_DIFF_SUBJECT;
use gitvane_gpui::model::{
    DiffModel, SPECTRUM_BINS, SoundFault, decode_sound, difference_picture, media_row_key,
    spectrum, spectrum_picture,
};
use gitvane_gpui::theme;
use gpui::TestAppContext;
use shared_types::{DiffBlob, DiffFile, WorkingBlob};

const RATE: u32 = 8_000;
const FRAMES: usize = 8_000;

fn wav(hertz: f32, channels: u16) -> Arc<[u8]> {
    let samples: Vec<u8> = (0..FRAMES)
        .flat_map(|frame| {
            let angle = std::f32::consts::TAU * hertz * frame as f32 / RATE as f32;
            let sample = ((angle.sin() * f32::from(i16::MAX / 2)) as i16).to_le_bytes();
            std::iter::repeat_n(sample, usize::from(channels)).flatten()
        })
        .collect();
    let block = channels * 2;
    let mut file = Vec::new();
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16_u32.to_le_bytes());
    file.extend_from_slice(&1_u16.to_le_bytes());
    file.extend_from_slice(&channels.to_le_bytes());
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * u32::from(block)).to_le_bytes());
    file.extend_from_slice(&block.to_le_bytes());
    file.extend_from_slice(&16_u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    file.extend_from_slice(&samples);
    file.into()
}

#[test]
fn a_tone_is_read_with_its_facts_and_its_frequency() {
    let sound = decode_sound(wav(1_000.0, 2)).ok();
    let Some(sound) = sound else {
        panic!("the tone was not read");
    };
    assert_eq!((sound.facts.rate, sound.facts.channels, sound.facts.frames), (RATE, 2, FRAMES));
    let drawn = spectrum(&sound);
    let first = &drawn.levels[..SPECTRUM_BINS];
    let loudest = (0..SPECTRUM_BINS).max_by_key(|bin| first[*bin]);
    assert_eq!(loudest, Some(SPECTRUM_BINS / 4));
    let picture = spectrum_picture(&drawn);
    assert_eq!(picture.width() as usize, drawn.columns);
    assert_eq!(picture.height(), theme::SOUND_WAVE_ROWS + SPECTRUM_BINS as u32);
}

#[test]
fn equal_sounds_have_an_empty_difference() {
    let sounds = [wav(500.0, 1), wav(500.0, 1)].map(|file| decode_sound(file).ok());
    let [Some(before), Some(after)] = sounds else {
        panic!("the tones were not read");
    };
    let picture = difference_picture(&spectrum(&before), &spectrum(&after));
    let empty = picture.get_pixel(0, 0);
    assert!(picture.pixels().len() > SPECTRUM_BINS);
    assert!(picture.pixels().all(|pixel| pixel == empty));
}

#[test]
fn a_broken_file_gives_a_typed_reason() {
    let fault = decode_sound(Arc::from(b"not a sound".as_slice())).err();
    assert_eq!(fault, Some(SoundFault::Unsupported));
}

fn recording(modified: i64) -> DiffFile {
    let path = "a.wav".to_owned();
    DiffFile {
        binary: true,
        new_blob: Some(DiffBlob {
            working: Some(WorkingBlob { path: path.clone(), modified: (modified, 0) }),
            oid: None,
            bytes: 8,
            lfs: None,
        }),
        ..crate::diff_support::file(&path, Vec::new())
    }
}

#[gpui::test]
fn a_sound_keeps_its_player_until_the_file_or_its_version_goes(cx: &mut TestAppContext) {
    let mut model = DiffModel::default();
    let generation = model.begin(WORKING_DIFF_SUBJECT.as_str());
    model.apply(generation, Ok(vec![recording(1)]));
    let decks = model.sound_decks();
    let key = media_row_key(None, Some(&"a.wav".to_owned()));
    let mut open = || cx.update(|cx| decks.open(&key, cx).entity_id());

    let first = open();
    let other = crate::diff_support::file("b.rs", Vec::new());
    model.refresh(model.generation(), Ok(vec![recording(1), other]));
    assert_eq!(open(), first);
    model.refresh(model.generation(), Ok(vec![recording(2)]));
    let changed = open();
    assert_ne!(changed, first);
    let generation = model.begin(WORKING_DIFF_SUBJECT.as_str());
    model.apply(generation, Ok(vec![recording(2)]));
    assert_ne!(open(), changed);
}

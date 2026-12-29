//! TagLib's `WavPack.File` and `WavPack.StreamHeader`; the tags are the
//! non-container ones, APEv2 at the end as a rule.

use super::mpeg::{read_outer, OuterTag};
use super::{corrupt, ticks_from_seconds, total_seconds, Codec, ReadFile, Room, TagResult};

const SAMPLE_RATES: [u32; 15] = [
    6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 192000,
];

pub fn read(src: &mut super::source::Source) -> TagResult<ReadFile> {
    let outer = read_outer(src, &mut Room::default())?;
    let h = src.read(outer.start, 32)?;
    if h.len() < 32 {
        return corrupt("Insufficient data in stream header");
    }
    if &h[..4] != b"wvpk" {
        return corrupt("Data does not begin with identifier.");
    }
    let version = u16::from_le_bytes([h[8], h[9]]);
    let samples = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
    let flags = u32::from_le_bytes([h[24], h[25], h[26], h[27]]);
    let rate_index = ((flags >> 23) & 0xf) as usize;
    // Index 15, a custom rate, is out of TagLib's table: it throws.
    let Some(rate) = SAMPLE_RATES.get(rate_index).map(|r| *r as i32) else {
        return corrupt("Index was outside the bounds of the array.");
    };
    let duration = if rate > 0 {
        ticks_from_seconds(samples as f64 / rate as f64 + 0.5)
    } else {
        0
    };
    let stream_length = (outer.end - outer.start) as i64;
    let bitrate = if duration > 0 {
        ((stream_length * 8) as f64 / total_seconds(duration) / 1000.0) as i32
    } else {
        0
    };
    let bits = (((flags & 3) + 1) * 8) as i32 - ((flags >> 13) & 0x1f) as i32;
    Ok(ReadFile {
        tags: outer.tags.iter().map(OuterTag::fields).collect(),
        on_disk: outer.on_disk,
        extras: outer.extras(),
        codec: Some(Codec {
            description: format!("WavPack Version {version} Audio"),
            bitrate,
            sample_rate: rate,
            channels: if flags & 4 != 0 { 1 } else { 2 },
            bits_per_sample: bits,
        }),
        duration,
    })
}

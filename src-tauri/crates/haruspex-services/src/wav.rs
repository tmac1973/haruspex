//! The WAV container for 16-bit mono PCM, as koko and the speech routes
//! write it.

/// The 44-byte header of a 16-bit mono PCM WAV holding `data_len` bytes.
pub fn wav_header(sample_rate: u32, data_len: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&36u32.saturating_add(data_len).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&(sample_rate * 2).to_le_bytes()); // bytes per second
    h[32..34].copy_from_slice(&2u16.to_le_bytes()); // bytes per frame
    h[34..36].copy_from_slice(&16u16.to_le_bytes()); // bits per sample
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

/// Samples as 16-bit little-endian PCM.
pub fn pcm16(samples: &[f32]) -> Vec<u8> {
    let sample = |s: &f32| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes();
    samples.iter().flat_map(sample).collect()
}

/// 16-bit mono PCM bytes as a WAV file.
pub fn wav_from_pcm16(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(&wav_header(sample_rate, pcm.len() as u32));
    wav.extend_from_slice(pcm);
    wav
}

/// A PCM WAV's length in seconds.
pub fn wav_seconds(wav: &[u8]) -> f64 {
    fn u32_at(b: &[u8], i: usize) -> Option<u32> {
        let s = b.get(i..i + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    let mut at = 12;
    let (mut rate, mut block) = (0u32, 0u32);
    while at + 8 <= wav.len() {
        let size = u32_at(wav, at + 4).unwrap_or(0);
        match &wav[at..at + 4] {
            b"fmt " => {
                rate = u32_at(wav, at + 12).unwrap_or(0);
                block = wav
                    .get(at + 20..at + 22)
                    .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]) as u32);
            }
            b"data" if rate > 0 && block > 0 => {
                return f64::from(size) / f64::from(rate * block);
            }
            _ => {}
        }
        at += 8 + size as usize + (size as usize & 1);
    }
    0.0
}

/// Make a WAV's RIFF and `data` sizes match its bytes: a pipe or a streamed
/// answer leaves them as placeholders. None when it has no `data` chunk.
pub fn wav_fix_sizes(wav: &mut [u8]) -> Option<()> {
    let data = wav_data_start(wav)?;
    let riff = (wav.len() - 8) as u32;
    let len = (wav.len() - data) as u32;
    wav[4..8].copy_from_slice(&riff.to_le_bytes());
    wav[data - 4..data].copy_from_slice(&len.to_le_bytes());
    Some(())
}

/// Where a WAV's `data` chunk starts (after its header) in `wav`, or None
/// when it is not a RIFF/WAVE file or has no `data` chunk.
pub fn wav_data_start(wav: &[u8]) -> Option<usize> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= wav.len() {
        let id = &wav[at..at + 4];
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into().ok()?) as usize;
        if id == b"data" {
            return Some(at + 8);
        }
        at = at.checked_add(8 + size + (size & 1))?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_fix_sizes_fills_in_placeholders() {
        let mut wav = wav_from_pcm16(&[1, 0, 2, 0], 16_000);
        wav[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        wav[40..44].copy_from_slice(&0u32.to_le_bytes());
        wav_fix_sizes(&mut wav).unwrap();
        assert_eq!(wav, wav_from_pcm16(&[1, 0, 2, 0], 16_000));
        assert_eq!(wav_data_start(&wav), Some(44));
        assert!(wav_fix_sizes(&mut b"not a wav file".to_vec()).is_none());
    }
}

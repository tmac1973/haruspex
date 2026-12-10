//! Shared helpers for placing and validating audio-track clips across Kdenlive
//! and Shotcut projects.

use crate::video::timeline::AudioPlacement;
use std::collections::HashSet;

/// Collect every audio-track entry as `(audio_track_idx, tracks_idx, entry)`,
/// sorted in timeline order `(start, audio_track_idx)`.
pub fn placed_entries<E>(
    audio_tracks: &[usize],
    entries_of: impl Fn(usize) -> Vec<E>,
    start_of: impl Fn(&E) -> i64,
) -> Vec<(usize, usize, E)> {
    let mut out: Vec<(usize, usize, E)> = audio_tracks
        .iter()
        .copied()
        .enumerate()
        .flat_map(|(k, t)| entries_of(t).into_iter().map(move |e| (k, t, e)))
        .collect();
    out.sort_by_key(|(k, _, e)| (start_of(e), *k));
    out
}

/// Look up an `AudioSource::Existing(i)` item in `have`, rejecting out-of-range
/// or duplicate indices with the user-facing error message.
pub fn existing_item<'a, T>(
    have: &'a [T],
    seen: &mut HashSet<usize>,
    index: usize,
) -> Result<&'a T, String> {
    let item = have.get(index).ok_or_else(|| {
        format!(
            "There is no audio item {} (the audio tracks have {}).",
            index + 1,
            have.len()
        )
    })?;
    if !seen.insert(index) {
        return Err(format!("Audio item {} is listed twice.", index + 1));
    }
    Ok(item)
}

/// Resolve and validate an audio placement's `(in_frame, out_frame)`, clamping
/// `out_frame` to `max_out` with a note when it extends past the file's end.
pub fn clamp_audio_range(
    n: usize,
    placement: &AudioPlacement,
    default_in: i64,
    default_out: i64,
    max_out: Option<i64>,
    notes: &mut Vec<String>,
) -> Result<(i64, i64), String> {
    let in_frame = placement.in_frame.unwrap_or(default_in).max(0);
    let mut out_frame = placement.out_frame.unwrap_or(default_out);
    if let Some(max) = max_out.filter(|&m| out_frame > m) {
        notes.push(format!(
            "Audio item {}: the end was past the file's end, so it ends there.",
            n + 1
        ));
        out_frame = max;
    }
    if out_frame < in_frame {
        return Err(format!(
            "Audio item {}: it would end before it starts.",
            n + 1
        ));
    }
    Ok((in_frame, out_frame))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::timeline::AudioSource;

    fn dummy_placement(in_frame: Option<i64>, out_frame: Option<i64>) -> AudioPlacement {
        AudioPlacement {
            source: AudioSource::Existing(0),
            track: 0,
            at: 0,
            in_frame,
            out_frame,
            gain_db: None,
            limiter: false,
            lufs: None,
        }
    }

    #[test]
    fn placed_entries_sorts_by_start_then_track() {
        let out = placed_entries(
            &[10, 20],
            |t| {
                if t == 10 {
                    vec![(50, "a"), (10, "b")]
                } else {
                    vec![(10, "c")]
                }
            },
            |&(start, _)| start,
        );
        assert_eq!(
            out,
            vec![(0, 10, (10, "b")), (1, 20, (10, "c")), (0, 10, (50, "a"))]
        );
    }

    #[test]
    fn existing_item_rejects_missing_and_duplicate_indices() {
        let have = vec!["first", "second"];
        let mut seen = HashSet::new();
        assert_eq!(existing_item(&have, &mut seen, 1), Ok(&"second"));
        assert!(existing_item(&have, &mut seen, 1)
            .unwrap_err()
            .contains("listed twice"));
        assert!(existing_item(&have, &mut seen, 5)
            .unwrap_err()
            .contains("There is no audio item 6"));
    }

    #[test]
    fn clamp_audio_range_clamps_end_and_rejects_inverted_range() {
        let mut notes = Vec::new();
        let (in_f, out_f) = clamp_audio_range(
            0,
            &dummy_placement(Some(-5), Some(200)),
            0,
            100,
            Some(120),
            &mut notes,
        )
        .unwrap();
        assert_eq!((in_f, out_f), (0, 120));
        assert_eq!(notes.len(), 1);

        let err = clamp_audio_range(
            1,
            &dummy_placement(Some(50), Some(10)),
            0,
            100,
            None,
            &mut notes,
        )
        .unwrap_err();
        assert!(err.contains("Audio item 2"));
    }
}

//! Follows what the user says from its first sound to the end of their turn,
//! one scored 16 ms frame at a time. It holds no clock and asks nobody: it
//! says when there is something to ask, and is told the answer.

use super::segmenter::FRAME;
use std::collections::VecDeque;

/// Voiced frames in a row that open an utterance (48 ms).
pub const OPENS: usize = 3;
/// The same while Haruspex can be heard (128 ms), so that a crumb of echo
/// doesn't.
pub const OPENS_OVER_SPEECH: usize = 8;
/// How many of the frames in a row the strict canceller has to leave a voice in
/// too, before one opens over speech.
pub const SURE_OVER_SPEECH: usize = 6;
/// A voice that took longer to open keeps this much of its start (1 s).
const LATE: usize = 62;
/// Frames kept from before those, so the first sound isn't clipped (320 ms).
const PREROLL: usize = 20;
/// Frames of quiet after which the turn may be over (208 ms).
pub const CHECK: usize = 13;
/// Frames of quiet after which to ask once more, when it wasn't (1.2 s). The
/// longer the quiet, the more the detector takes a pause for the end: asked
/// again after 608 ms, it ended 4 of 28 sentences at a hesitation that it had
/// seen for what it was at first.
const RECHECK: usize = 75;
/// Frames of quiet that end the turn whatever the answer (3 s).
const HARD_END: usize = 188;
/// Fewer voiced frames than this isn't speech (160 ms). Constant listening's
/// 19 would drop "No."
pub const LEAST_VOICED: usize = 10;
/// At a pause, a piece longer than this is written down for good (8 s), so a
/// long turn still ends quickly where writing down is slow.
const KEEP: usize = 500;
/// A piece is cut here even without a pause (28 s). The speech models hear 30 s.
const FULL: usize = 1750;
/// How far back the quietest place for that cut may be (2 s).
const CUT_WITHIN: usize = 125;
/// An utterance ends here whatever happens (3 min).
const LONGEST: usize = 11_250;
/// Frames of quiet before an utterance, for nothing to be missing from it
/// (208 ms).
const CLEAN: usize = 13;
/// What the turn detector looks at (8 s).
const JUDGED: usize = 500 * FRAME;

/// What one frame held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Voice,
    Quiet,
    /// Nobody listened, so it may have held anything.
    Dropped,
}

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// The user began to speak.
    Opened,
    /// They went on before their turn was over, so whatever was asked about
    /// the pause no longer counts.
    WentOn,
    /// They paused: is the turn over?
    Paused,
    /// They are still quiet, and the last answer was no: is it over now?
    StillPaused,
    /// They have talked so long without a pause that this much has to be
    /// written down now.
    Full(Vec<f32>),
    /// The turn is over. `cut` when it wasn't the user who ended it.
    Over { cut: bool },
}

/// Speech to write down.
#[derive(Debug, PartialEq)]
pub struct Piece {
    pub samples: Vec<f32>,
    /// What comes next starts a new piece. Otherwise this one is given out
    /// again, longer, if the user goes on.
    pub kept: bool,
}

/// What became of the last question whether the turn is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Nothing,
    AtPause,
    NotOver,
    Again,
}

struct Turn {
    frames: usize,
    quiet: usize,
    clean: bool,
    asked: Asked,
    /// What hasn't been written down for good.
    piece: Vec<f32>,
    piece_has_voice: bool,
    /// The end of what has.
    before: Vec<f32>,
}

#[derive(Default)]
pub struct Listener {
    /// The last frames, for the start of the next utterance.
    recent: VecDeque<[f32; FRAME]>,
    voiced_run: usize,
    quiet_run: usize,
    /// Whether the current run of voiced frames had `CLEAN` quiet ones before.
    clean: bool,
    turn: Option<Turn>,
}

impl Listener {
    /// Takes one frame. An utterance opens after `opens` voiced ones in a row,
    /// or as soon after that as `opens` is given.
    pub fn push(
        &mut self,
        frame: &[f32; FRAME],
        sound: Sound,
        opens: Option<usize>,
    ) -> Option<Heard> {
        match sound {
            Sound::Voice => {
                if self.voiced_run == 0 {
                    self.clean = self.quiet_run >= CLEAN;
                }
                self.voiced_run += 1;
                self.quiet_run = 0;
            }
            Sound::Quiet => {
                self.voiced_run = 0;
                self.quiet_run += 1;
            }
            Sound::Dropped => {
                self.voiced_run = 0;
                self.quiet_run = 0;
            }
        }
        if sound == Sound::Dropped {
            self.recent.clear();
        } else {
            self.recent.push_back(*frame);
            self.trim_recent(PREROLL + self.voiced_run.min(LATE));
        }

        if let Some(turn) = &mut self.turn {
            return turn.push(frame, sound);
        }
        if opens.is_none_or(|opens| self.voiced_run < opens) {
            return None;
        }
        self.turn = Some(Turn {
            frames: self.recent.len(),
            quiet: 0,
            clean: self.clean,
            asked: Asked::Nothing,
            piece: self.recent.iter().flatten().copied().collect(),
            piece_has_voice: true,
            before: Vec::new(),
        });
        Some(Heard::Opened)
    }

    fn trim_recent(&mut self, most: usize) {
        let extra = self.recent.len().saturating_sub(most);
        self.recent.drain(..extra);
    }

    /// The last question's answer: the turn isn't over. Not to be called when
    /// the user has gone on since.
    pub fn not_over(&mut self) {
        if let Some(turn) = &mut self.turn {
            if turn.asked == Asked::AtPause {
                turn.asked = Asked::NotOver;
            }
        }
    }

    /// Whether nothing can be missing from the start or the middle of it.
    pub fn clean(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| t.clean)
    }

    /// The last 8 s of the utterance, for the turn detector.
    pub fn for_judging(&self) -> Vec<f32> {
        self.turn.as_ref().map_or_else(Vec::new, Turn::end)
    }

    /// What is to be written down now; `None` when no voice came since the
    /// last piece that was kept.
    pub fn piece(&mut self) -> Option<Piece> {
        let turn = self.turn.as_mut().filter(|t| t.piece_has_voice)?;
        let kept = turn.piece.len() > KEEP * FRAME;
        let samples = if kept {
            turn.keep(turn.piece.len())
        } else {
            turn.piece.clone()
        };
        Some(Piece { samples, kept })
    }

    /// Ends the utterance. With `again`, its end may come back as the start of
    /// the next one: a word too short to be speech can be the first of a
    /// sentence.
    pub fn close(&mut self, again: bool) {
        self.turn = None;
        self.voiced_run = 0;
        if !again {
            self.trim_recent(self.quiet_run.min(PREROLL));
        }
    }
}

impl Turn {
    fn push(&mut self, frame: &[f32; FRAME], sound: Sound) -> Option<Heard> {
        self.piece.extend_from_slice(frame);
        self.frames += 1;
        self.clean &= sound != Sound::Dropped;
        let mut went_on = false;
        if sound == Sound::Voice {
            self.quiet = 0;
            self.piece_has_voice = true;
            went_on = self.asked != Asked::Nothing;
            self.asked = Asked::Nothing;
        } else {
            self.quiet += 1;
        }

        if self.frames >= LONGEST {
            self.clean = false;
            Some(Heard::Over { cut: true })
        } else if went_on {
            Some(Heard::WentOn)
        } else if self.quiet >= HARD_END {
            Some(Heard::Over { cut: false })
        } else if self.quiet == CHECK {
            self.asked = Asked::AtPause;
            Some(Heard::Paused)
        } else if self.quiet >= RECHECK && self.asked == Asked::NotOver {
            self.asked = Asked::Again;
            Some(Heard::StillPaused)
        } else if self.piece.len() >= FULL * FRAME {
            let cut = self.quietest_end();
            let samples = self.keep(cut);
            // The cut is in the middle of speech.
            self.piece_has_voice = !self.piece.is_empty();
            Some(Heard::Full(samples))
        } else {
            None
        }
    }

    /// Takes the first `samples` of the piece away to be written down.
    fn keep(&mut self, samples: usize) -> Vec<f32> {
        let rest = self.piece.split_off(samples);
        let kept = std::mem::replace(&mut self.piece, rest);
        self.before = kept[kept.len().saturating_sub(JUDGED)..].to_vec();
        self.piece_has_voice = false;
        kept
    }

    /// Where the quietest of the last frames ends.
    fn quietest_end(&self) -> usize {
        let frames = self.piece.as_chunks::<FRAME>().0;
        let from = frames.len().saturating_sub(CUT_WITHIN);
        let energy = |frame: &[f32; FRAME]| frame.iter().map(|s| s * s).sum::<f32>();
        let quietest = frames[from..]
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| energy(a).total_cmp(&energy(b)));
        (from + quietest.map_or(0, |(i, _)| i) + 1) * FRAME
    }

    fn end(&self) -> Vec<f32> {
        let from_before = JUDGED.saturating_sub(self.piece.len());
        let mut end = self.before[self.before.len().saturating_sub(from_before)..].to_vec();
        end.extend_from_slice(&self.piece[self.piece.len().saturating_sub(JUDGED)..]);
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `n` frames whose samples are all `value`, and returns what was
    /// heard and in which of them.
    fn feed(l: &mut Listener, n: usize, sound: Sound, value: f32) -> Vec<(usize, Heard)> {
        let frame = [value; FRAME];
        (1..=n)
            .filter_map(|i| Some((i, l.push(&frame, sound, Some(OPENS))?)))
            .collect()
    }

    fn quiet(l: &mut Listener, n: usize) -> Vec<(usize, Heard)> {
        feed(l, n, Sound::Quiet, 0.0)
    }

    fn voice(l: &mut Listener, n: usize) -> Vec<(usize, Heard)> {
        feed(l, n, Sound::Voice, 0.5)
    }

    /// A listener in the middle of an utterance of `n` voiced frames, after
    /// plenty of quiet.
    fn talking(n: usize) -> Listener {
        let mut l = Listener::default();
        assert_eq!(quiet(&mut l, 50), []);
        assert_eq!(voice(&mut l, n), [(OPENS, Heard::Opened)]);
        l
    }

    fn frames_of(piece: &Piece) -> usize {
        piece.samples.len() / FRAME
    }

    #[test]
    fn a_pause_is_asked_about_twice_and_then_ends_the_turn() {
        let mut l = talking(60);
        assert_eq!(quiet(&mut l, CHECK), [(CHECK, Heard::Paused)]);
        let piece = l.piece().unwrap();
        assert_eq!(frames_of(&piece), PREROLL + 60 + CHECK);
        assert!(!piece.kept);
        l.not_over();
        let more = RECHECK - CHECK;
        assert_eq!(quiet(&mut l, more), [(more, Heard::StillPaused)]);
        l.not_over();
        let over = Heard::Over { cut: false };
        let rest = HARD_END - RECHECK;
        assert_eq!(quiet(&mut l, rest), [(rest, over)]);
        assert!(l.clean());
    }

    #[test]
    fn it_waits_for_the_first_answer_before_it_asks_again() {
        let mut l = talking(60);
        assert_eq!(quiet(&mut l, RECHECK + 20), [(CHECK, Heard::Paused)]);
        l.not_over();
        assert_eq!(quiet(&mut l, 1), [(1, Heard::StillPaused)]);
    }

    #[test]
    fn going_on_puts_everything_in_the_same_utterance() {
        let mut l = talking(60);
        quiet(&mut l, 30);
        assert_eq!(voice(&mut l, 40), [(1, Heard::WentOn)]);
        assert_eq!(quiet(&mut l, CHECK), [(CHECK, Heard::Paused)]);
        let frames = PREROLL + 60 + 30 + 40 + CHECK;
        assert_eq!(frames_of(&l.piece().unwrap()), frames);
    }

    #[test]
    fn a_short_pause_is_not_asked_about() {
        let mut l = talking(60);
        assert_eq!(quiet(&mut l, CHECK - 1), []);
        assert_eq!(voice(&mut l, 5), []);
    }

    #[test]
    fn over_speech_it_takes_a_longer_run_to_open() {
        let mut l = Listener::default();
        quiet(&mut l, 50);
        let frame = [0.5; FRAME];
        let over_speech = Some(OPENS_OVER_SPEECH);
        for _ in 1..OPENS_OVER_SPEECH {
            assert_eq!(l.push(&frame, Sound::Voice, over_speech), None);
        }
        let opened = l.push(&frame, Sound::Voice, over_speech);
        assert_eq!(opened, Some(Heard::Opened));
        assert_eq!(frames_of(&l.piece().unwrap()), PREROLL + OPENS_OVER_SPEECH);
    }

    #[test]
    fn a_voice_that_opens_late_keeps_its_start() {
        let mut l = Listener::default();
        quiet(&mut l, 50);
        let frame = [0.5; FRAME];
        for _ in 0..30 {
            assert_eq!(l.push(&frame, Sound::Voice, None), None);
        }
        let opened = l.push(&frame, Sound::Voice, Some(OPENS_OVER_SPEECH));
        assert_eq!(opened, Some(Heard::Opened));
        assert_eq!(frames_of(&l.piece().unwrap()), PREROLL + 31);
    }

    #[test]
    fn at_a_pause_a_long_piece_is_kept_and_a_new_one_starts() {
        let mut l = talking(KEEP);
        quiet(&mut l, CHECK);
        let piece = l.piece().unwrap();
        assert!(piece.kept);
        assert_eq!(frames_of(&piece), PREROLL + KEEP + CHECK);
        // Nothing but quiet since: there is nothing more to write down.
        quiet(&mut l, 30);
        assert_eq!(l.piece(), None);
        voice(&mut l, 20);
        quiet(&mut l, CHECK);
        let rest = l.piece().unwrap();
        assert!(!rest.kept);
        assert_eq!(frames_of(&rest), 30 + 20 + CHECK);
        // The turn detector still hears the pieces before it.
        assert_eq!(l.for_judging().len(), JUDGED);
    }

    #[test]
    fn with_no_pause_it_is_cut_at_the_quietest_place() {
        let mut l = talking(FULL - PREROLL - 50);
        assert_eq!(feed(&mut l, 1, Sound::Voice, 0.1), []);
        let heard = voice(&mut l, 49);
        let [(49, Heard::Full(samples))] = &heard[..] else {
            panic!("no cut at 28 s: {} events", heard.len());
        };
        assert_eq!(samples.len(), (FULL - 49) * FRAME);
        assert_eq!(samples.last(), Some(&0.1));
        assert_eq!(frames_of(&l.piece().unwrap()), 49);
    }

    #[test]
    fn a_minute_without_a_pause_comes_in_pieces_that_miss_nothing() {
        let mut l = Listener::default();
        quiet(&mut l, 50);
        // Each frame has a value of its own.
        let mut said = vec![];
        let mut pieces = vec![];
        for i in 0..3750 {
            let value = 0.2 + i as f32 / 10_000.0;
            said.push(value);
            let heard = l.push(&[value; FRAME], Sound::Voice, Some(OPENS));
            if let Some(Heard::Full(samples)) = heard {
                assert!(samples.len() < 30 * 16_000);
                pieces.extend(samples);
            }
        }
        pieces.extend(l.piece().unwrap().samples);
        let frames = pieces.as_chunks::<FRAME>().0;
        let got: Vec<f32> = frames.iter().map(|f| f[0]).filter(|v| *v > 0.0).collect();
        assert_eq!(got, said);
    }

    #[test]
    fn three_minutes_end_it_and_neither_side_of_the_cut_is_clean() {
        let mut l = Listener::default();
        quiet(&mut l, 50);
        let last = LONGEST - PREROLL;
        let mut heard = voice(&mut l, last);
        heard.retain(|(_, h)| !matches!(h, Heard::Opened | Heard::Full(_)));
        let over = Heard::Over { cut: true };
        assert_eq!(heard, [(last, over)]);
        assert!(!l.clean());
        l.close(false);
        assert_eq!(voice(&mut l, 5), [(OPENS, Heard::Opened)]);
        assert!(!l.clean());
        // It starts where the other one ended.
        assert_eq!(frames_of(&l.piece().unwrap()), 5);
    }

    #[test]
    fn it_is_clean_only_after_200_ms_of_quiet_that_was_heard() {
        let clean_after = |before: &[(usize, Sound)]| {
            let mut l = Listener::default();
            quiet(&mut l, 50);
            for (n, sound) in before {
                feed(&mut l, *n, *sound, 0.1);
            }
            voice(&mut l, 20);
            l.clean()
        };
        assert!(clean_after(&[]));
        assert!(clean_after(&[(1, Sound::Dropped), (13, Sound::Quiet)]));
        assert!(!clean_after(&[(1, Sound::Dropped), (12, Sound::Quiet)]));
        assert!(clean_after(&[(2, Sound::Voice), (13, Sound::Quiet)]));
        assert!(!clean_after(&[(2, Sound::Voice), (12, Sound::Quiet)]));
        assert!(!clean_after(&[(200, Sound::Dropped)]));
    }

    #[test]
    fn a_gap_in_the_middle_is_not_clean_either() {
        let mut l = talking(20);
        feed(&mut l, 2, Sound::Dropped, 0.0);
        voice(&mut l, 20);
        assert!(!l.clean());
    }

    #[test]
    fn nothing_from_before_a_gap_is_put_in_front() {
        let mut l = Listener::default();
        quiet(&mut l, 50);
        feed(&mut l, 1, Sound::Dropped, 0.0);
        quiet(&mut l, 4);
        voice(&mut l, 5);
        assert_eq!(frames_of(&l.piece().unwrap()), 4 + 5);
    }

    #[test]
    fn a_word_too_short_for_speech_can_start_the_next_utterance() {
        for (again, frames) in [(true, PREROLL), (false, CHECK)] {
            let mut l = talking(LEAST_VOICED - 4);
            quiet(&mut l, CHECK);
            l.close(again);
            voice(&mut l, 5);
            assert_eq!(frames_of(&l.piece().unwrap()), frames + 5);
        }
    }
}

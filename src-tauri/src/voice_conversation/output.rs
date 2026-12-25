//! What a conversation says, on this computer's speakers: one sound that never
//! ends. The echo canceller has to know every sample that is played, silence
//! too, so the stream never stops between sentences.

use haruspex_services::voice::speech::{SpeechOutput, SPEECH_RATE};
use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

/// Samples are made this many at a time (10 ms).
const BLOCK: usize = SPEECH_RATE as usize / 100;
/// Speech that stops in the middle fades out over this many samples, and in
/// again when it goes on, because a sudden stop clicks (10 ms).
const FADE: usize = SPEECH_RATE as usize / 100;

enum Order {
    Play(u32, Vec<f32>),
    End(u32),
    Pause,
    Resume,
    Clear,
}

/// What became of the speech, in the order it happens.
#[derive(Debug, PartialEq)]
pub enum Progress {
    /// These samples are played now, silence too.
    Samples(Vec<f32>),
    /// The sentence begins with the next sample, or goes on after a pause.
    Playing(u32),
    /// The sentence ended with the last sample.
    Played(u32),
}

/// The conversation's end of the sound. Its orders wait for the next block.
pub struct DeviceOutput(Sender<Order>);

impl DeviceOutput {
    fn order(&self, order: Order) {
        // It only fails when the speakers are closed.
        let _ = self.0.send(order);
    }
}

impl SpeechOutput for DeviceOutput {
    fn play(&mut self, id: u32, samples: Vec<f32>) {
        self.order(Order::Play(id, samples));
    }
    fn end(&mut self, id: u32) {
        self.order(Order::End(id));
    }
    fn pause(&mut self) {
        self.order(Order::Pause);
    }
    fn resume(&mut self) {
        self.order(Order::Resume);
    }
    fn clear(&mut self) {
        self.order(Order::Clear);
    }
}

struct Sentence {
    id: u32,
    samples: VecDeque<f32>,
    /// Part of it was played.
    begun: bool,
    /// Nothing more comes of it.
    ended: bool,
}

/// The speakers' end of the sound, which the sound card pulls from. Nothing in
/// here waits.
pub struct EndlessSpeech<F> {
    orders: Receiver<Order>,
    tell: F,
    sentences: VecDeque<Sentence>,
    paused: bool,
    /// The first sentence is being played, and `tell` was told.
    playing: bool,
    /// The fading rest of speech that was stopped.
    tail: VecDeque<f32>,
    /// How many samples it takes until speech is at its full level again.
    rising: usize,
    block: Vec<f32>,
    /// How much of `block` was pulled.
    pulled: usize,
}

/// A sound for the speakers, and the way to put speech in it. `tell` is called
/// on the sound card's thread, so it must not wait.
pub fn endless_speech<F: FnMut(Progress)>(tell: F) -> (DeviceOutput, EndlessSpeech<F>) {
    let (to, orders) = channel();
    let speech = EndlessSpeech {
        orders,
        tell,
        sentences: VecDeque::new(),
        paused: false,
        playing: false,
        tail: VecDeque::new(),
        rising: 0,
        block: Vec::new(),
        pulled: 0,
    };
    (DeviceOutput(to), speech)
}

impl<F: FnMut(Progress)> EndlessSpeech<F> {
    fn obey(&mut self, order: Order) {
        match order {
            Order::Play(id, samples) => match self.sentences.back_mut().filter(|s| s.id == id) {
                Some(sentence) => sentence.samples.extend(samples),
                None => self.sentences.push_back(Sentence {
                    id,
                    samples: samples.into(),
                    begun: false,
                    ended: false,
                }),
            },
            Order::End(id) => {
                if let Some(sentence) = self.sentences.iter_mut().find(|s| s.id == id) {
                    sentence.ended = true;
                }
            }
            Order::Pause => {
                self.fade_out();
                self.paused = true;
            }
            Order::Resume => {
                self.paused = false;
                if !self.playing && self.sentences.front().is_some_and(|s| s.begun) {
                    self.rising = FADE;
                }
            }
            Order::Clear => {
                self.fade_out();
                self.sentences.clear();
                self.rising = 0;
            }
        }
    }

    /// Puts the next samples in the tail, going down to nothing. They stay in
    /// their sentence too, so a pause loses none of it.
    fn fade_out(&mut self) {
        if !std::mem::take(&mut self.playing) {
            return;
        }
        let Some(sentence) = self.sentences.front() else {
            return;
        };
        let level = self.level();
        let steps = sentence.samples.len().min(FADE);
        let next = sentence.samples.iter().take(steps).enumerate();
        self.tail = next
            .map(|(i, s)| s * level * (1.0 - (i + 1) as f32 / steps as f32))
            .collect();
    }

    fn level(&self) -> f32 {
        1.0 - self.rising as f32 / FADE as f32
    }

    /// Makes the next block, and tells what is in it.
    fn make_block(&mut self) {
        while let Ok(order) = self.orders.try_recv() {
            self.obey(order);
        }
        self.block.clear();
        self.pulled = 0;
        let mut told = 0;
        loop {
            // First, so that a sentence that was played to its end isn't held
            // back by a pause or by the end of a block.
            let over = |s: &Sentence| s.ended && s.samples.is_empty();
            if let Some(done) = self.sentences.pop_front_if(|s| over(s)) {
                self.tell_samples(&mut told);
                self.playing = false;
                (self.tell)(Progress::Played(done.id));
                continue;
            }
            if self.block.len() == BLOCK {
                break;
            }
            let sample = match self.tail.pop_front() {
                Some(sample) => sample,
                None => match self.next_of_sentence(&mut told) {
                    Some(sample) => sample,
                    None => break,
                },
            };
            self.block.push(sample);
        }
        self.block.resize(BLOCK, 0.0);
        self.tell_samples(&mut told);
    }

    /// The next sample of the first sentence; none when it is paused, or when
    /// there is none yet.
    fn next_of_sentence(&mut self, told: &mut usize) -> Option<f32> {
        if self.paused || self.sentences.front()?.samples.is_empty() {
            return None;
        }
        if !std::mem::replace(&mut self.playing, true) {
            self.tell_samples(told);
            let id = self.sentences.front()?.id;
            (self.tell)(Progress::Playing(id));
        }
        self.rising = self.rising.saturating_sub(1);
        let level = self.level();
        let sentence = self.sentences.front_mut()?;
        sentence.begun = true;
        Some(sentence.samples.pop_front()? * level)
    }

    /// Tells the part of the block that wasn't told yet, so that what comes
    /// next is told in its place.
    fn tell_samples(&mut self, told: &mut usize) {
        if *told < self.block.len() {
            (self.tell)(Progress::Samples(self.block[*told..].to_vec()));
            *told = self.block.len();
        }
    }
}

impl<F: FnMut(Progress)> Iterator for EndlessSpeech<F> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.pulled == self.block.len() {
            self.make_block();
        }
        self.pulled += 1;
        self.block.get(self.pulled - 1).copied()
    }
}

impl<F: FnMut(Progress)> rodio::Source for EndlessSpeech<F> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZero<u16> {
        NonZero::<u16>::MIN
    }
    fn sample_rate(&self) -> NonZero<u32> {
        const { NonZero::new(SPEECH_RATE).unwrap() }
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Rig<F: FnMut(Progress)> {
        output: DeviceOutput,
        speech: EndlessSpeech<F>,
        told: Rc<RefCell<Vec<Progress>>>,
    }

    fn rig() -> Rig<impl FnMut(Progress)> {
        let told = Rc::<RefCell<Vec<Progress>>>::default();
        let tell = Rc::clone(&told);
        let (output, speech) = endless_speech(move |p| tell.borrow_mut().push(p));
        Rig {
            output,
            speech,
            told,
        }
    }

    impl<F: FnMut(Progress)> Rig<F> {
        /// What the sound card gets in so many blocks.
        fn pull(&mut self, blocks: usize) -> Vec<f32> {
            self.speech.by_ref().take(blocks * BLOCK).collect()
        }

        /// What was told since the last time: the samples, and where among them
        /// each sentence began or ended.
        fn told(&mut self) -> (Vec<f32>, Vec<(usize, Progress)>) {
            let (mut samples, mut marks) = (vec![], vec![]);
            for progress in self.told.borrow_mut().drain(..) {
                match progress {
                    Progress::Samples(s) => samples.extend(s),
                    mark => marks.push((samples.len(), mark)),
                }
            }
            (samples, marks)
        }
    }

    /// `count` samples that can be told apart, all but silent at the start.
    fn ramp(count: usize) -> Vec<f32> {
        (1..=count).map(|i| i as f32 / 10_000.0).collect()
    }

    use Progress::{Played, Playing};

    #[test]
    fn with_nothing_to_say_it_plays_silence_and_tells_it() {
        let mut rig = rig();
        assert_eq!(rig.pull(3), [0.0; 3 * BLOCK]);
        assert_eq!(rig.told(), (vec![0.0; 3 * BLOCK], vec![]));
    }

    #[test]
    fn what_is_told_is_what_is_played_with_each_sentence_in_its_place() {
        let mut rig = rig();
        let mut played = rig.pull(1);
        rig.output.play(1, ramp(100));
        rig.output.play(1, ramp(50));
        rig.output.end(1);
        rig.output.play(2, ramp(300));
        rig.output.end(2);
        played.extend(rig.pull(3));
        let said = [ramp(100), ramp(50), ramp(300)].concat();
        assert_eq!(played[BLOCK..BLOCK + 450], said);
        assert_eq!(played[BLOCK + 450..], [0.0; 270]);
        let marks = vec![
            (BLOCK, Playing(1)),
            (BLOCK + 150, Played(1)),
            (BLOCK + 150, Playing(2)),
            (BLOCK + 450, Played(2)),
        ];
        assert_eq!(rig.told(), (played, marks));
    }

    #[test]
    fn samples_that_are_late_leave_silence_and_the_sentence_goes_on() {
        let mut rig = rig();
        rig.output.play(1, ramp(100));
        let mut played = rig.pull(1);
        assert_eq!(played[100..], [0.0; BLOCK - 100]);
        rig.output.play(1, ramp(100));
        played.extend(rig.pull(1));
        assert_eq!(played[BLOCK..BLOCK + 100], ramp(100));
        // Its last sample was played before anybody knew that it was the last.
        rig.output.end(1);
        played.extend(rig.pull(1));
        let marks = vec![(0, Playing(1)), (2 * BLOCK, Played(1))];
        assert_eq!(rig.told(), (played, marks));
    }

    #[test]
    fn a_pause_fades_out_and_no_sample_is_lost() {
        let mut rig = rig();
        rig.output.play(1, vec![0.5; 4 * BLOCK]);
        rig.output.end(1);
        let mut played = rig.pull(1);
        rig.output.pause();
        played.extend(rig.pull(3));
        assert_eq!(played[2 * BLOCK..], [0.0; 2 * BLOCK]);
        rig.output.resume();
        played.extend(rig.pull(4));

        // No step is big enough to click, but for the start and the end, where
        // real speech is quiet.
        let steps = played[1..7 * BLOCK].windows(2).map(|w| (w[1] - w[0]).abs());
        assert!(steps.fold(0.0, f32::max) < 0.01);
        // The three blocks that were left are all played after it, the first
        // of them for the second time and getting louder.
        assert!(played[4 * BLOCK] > 0.0);
        assert_eq!(played[5 * BLOCK..7 * BLOCK], [0.5; 2 * BLOCK]);
        assert_eq!(played[7 * BLOCK..], [0.0; BLOCK]);
        let marks = vec![
            (0, Playing(1)),
            (4 * BLOCK, Playing(1)),
            (7 * BLOCK, Played(1)),
        ];
        assert_eq!(rig.told(), (played, marks));
    }

    #[test]
    fn speech_that_comes_in_a_pause_waits_for_its_end() {
        let mut rig = rig();
        rig.output.pause();
        rig.output.play(1, ramp(BLOCK));
        rig.output.end(1);
        assert_eq!(rig.pull(2), [0.0; 2 * BLOCK]);
        rig.output.resume();
        // It never began, so nothing has to fade in.
        assert_eq!(rig.pull(1), ramp(BLOCK));
    }

    #[test]
    fn a_sentence_that_was_played_to_its_end_is_over_in_a_pause_too() {
        let mut rig = rig();
        rig.output.play(1, ramp(BLOCK));
        rig.pull(1);
        rig.output.end(1);
        rig.output.pause();
        rig.pull(1);
        assert_eq!(rig.told().1, [(0, Playing(1)), (BLOCK, Played(1))]);
    }

    #[test]
    fn clearing_fades_out_and_drops_the_rest() {
        let mut rig = rig();
        rig.output.play(1, vec![0.5; 4 * BLOCK]);
        rig.output.end(1);
        rig.output.play(2, vec![0.5; BLOCK]);
        let mut played = rig.pull(1);
        rig.output.clear();
        // Heard after the fade, as the queue isn't paused.
        rig.output.play(3, ramp(BLOCK));
        rig.output.end(3);
        played.extend(rig.pull(3));
        assert!(played[BLOCK] > 0.49 && played[BLOCK] < 0.5);
        assert_eq!(played[2 * BLOCK - 1], 0.0);
        assert_eq!(played[2 * BLOCK..3 * BLOCK], ramp(BLOCK));
        let marks = vec![
            (0, Playing(1)),
            (2 * BLOCK, Playing(3)),
            (3 * BLOCK, Played(3)),
        ];
        assert_eq!(rig.told(), (played, marks));
    }

    #[test]
    fn clearing_in_a_pause_leaves_it_paused() {
        let mut rig = rig();
        rig.output.play(1, ramp(2 * BLOCK));
        rig.pull(1);
        rig.output.pause();
        rig.output.clear();
        rig.output.play(2, ramp(BLOCK));
        let faded = rig.pull(3);
        assert_eq!(faded[BLOCK..], [0.0; 2 * BLOCK]);
        rig.output.resume();
        assert_eq!(rig.pull(1), ramp(BLOCK));
    }
}

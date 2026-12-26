//! Room check for the echo canceller (`haruspex_services::voice::echo`):
//! plays a speech file on the speakers, records the microphone, and reports
//! how much of the file is left once the canceller has run.
//!
//! ```text
//! cargo run --example echo_check --features voice-check -- \
//!     --wav speech.wav --out /tmp/echo-check
//! ```
//!
//! `--input` and `--output` name the devices, as Settings → Audio lists them.
//! `--no-cancel` runs it with the canceller off. `--replay <dir>` checks a
//! recording an earlier run left in its `--out` folder, with no sound and
//! nobody in the room.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use haruspex_services::voice::echo::{EchoCanceller, FRAME, RATE};
use haruspex_services::voice::segmenter::{FRAME as VOICE_FRAME, VOICE_THRESHOLD};
use haruspex_services::voice::sinc::SincResampler;
use haruspex_services::voice::Detector;
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

type Error = Box<dyn std::error::Error>;

/// The canceller is still finding the delay this long after the start.
const SETTLING: usize = 3 * RATE as usize;
/// Time to react to the prompt, left out of the talking half.
const REACTION: usize = RATE as usize;
/// Silence played after the speech, for the last of it to reach the microphone.
const TRAILING: usize = RATE as usize / 2;
/// Voiced frames in a row that would interrupt a reply.
const INTERRUPTS: usize = 8;
/// Share of the talking half that has to be voiced.
const HEARD: f32 = 0.35;

struct Args {
    wav: Option<PathBuf>,
    out: Option<PathBuf>,
    input: Option<String>,
    output: Option<String>,
    replay: Option<PathBuf>,
    cancel: bool,
}

fn parse_args() -> Result<Args, Error> {
    let mut parsed = Args {
        wav: None,
        out: None,
        input: None,
        output: None,
        replay: None,
        cancel: true,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--wav" => parsed.wav = Some(value()?.into()),
            "--out" => parsed.out = Some(value()?.into()),
            "--input" => parsed.input = Some(value()?),
            "--output" => parsed.output = Some(value()?),
            "--replay" => parsed.replay = Some(value()?.into()),
            "--no-cancel" => parsed.cancel = false,
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    Ok(parsed)
}

/// Both sides at 16 kHz, in the order they reached this program.
struct Recording {
    /// What the microphone heard.
    mic: Vec<f32>,
    /// What the speakers were given.
    played: Vec<f32>,
    /// For each microphone frame, how many `played` samples came before it.
    played_before: Vec<usize>,
}

impl Recording {
    fn save(&self, dir: &Path) -> Result<(), Error> {
        write_wav(&dir.join("mic.wav"), &self.mic)?;
        write_wav(&dir.join("played.wav"), &self.played)?;
        let order: Vec<String> = self.played_before.iter().map(usize::to_string).collect();
        std::fs::write(dir.join("order.txt"), order.join("\n"))?;
        Ok(())
    }

    fn load(dir: &Path) -> Result<Self, Error> {
        let floats = |name: &str| -> Result<Vec<f32>, Error> {
            let samples = hound::WavReader::open(dir.join(name))?.into_samples::<f32>();
            Ok(samples.collect::<Result<_, _>>()?)
        };
        let order = std::fs::read_to_string(dir.join("order.txt"))?;
        Ok(Self {
            mic: floats("mic.wav")?,
            played: floats("played.wav")?,
            played_before: order.lines().map(str::parse).collect::<Result<_, _>>()?,
        })
    }
}

/// 32-bit float, so a replay gets the very samples the first run had.
fn write_wav(path: &Path, samples: &[f32]) -> Result<(), Error> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in samples {
        writer.write_sample(*sample)?;
    }
    Ok(writer.finalize()?)
}

/// A 16-bit file as mono samples, and its rate.
fn read_speech(path: &Path) -> Result<(Vec<f32>, u32), Error> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err("the file has to be a 16-bit WAV".into());
    }
    let samples: Vec<i16> = reader.samples().collect::<Result<_, _>>()?;
    let mono = samples
        .chunks_exact(spec.channels.into())
        .map(|frame| frame.iter().map(|s| f32::from(*s)).sum::<f32>() / frame.len() as f32)
        .map(|s| s / 32_768.0)
        .collect();
    Ok((mono, spec.sample_rate))
}

enum Sound {
    Played(Vec<f32>),
    Heard(Vec<f32>),
}

/// Plays the speech, then silence for as long as it is asked, and reports
/// each 10 ms as the sound card takes it.
struct Tapped {
    speech: std::vec::IntoIter<f32>,
    rate: NonZero<u32>,
    block: Vec<f32>,
    to: Sender<Sound>,
}

impl Iterator for Tapped {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.speech.next().unwrap_or(0.0);
        self.block.push(sample);
        if self.block.len() >= self.rate.get() as usize / 100 {
            let _ = self.to.send(Sound::Played(std::mem::take(&mut self.block)));
        }
        Some(sample)
    }
}

impl rodio::Source for Tapped {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZero<u16> {
        NonZero::<u16>::MIN
    }
    fn sample_rate(&self) -> NonZero<u32> {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn name_of(device: &cpal::Device) -> String {
    match device.description() {
        Ok(d) => d.name().to_string(),
        Err(_) => "unknown".into(),
    }
}

/// The device called `name`, or `default` when no name was given.
fn pick(
    name: Option<&str>,
    default: Option<cpal::Device>,
    all: impl Iterator<Item = cpal::Device>,
) -> Result<cpal::Device, Error> {
    let Some(name) = name else {
        return default.ok_or("there is no default device".into());
    };
    let all: Vec<_> = all.collect();
    let names: Vec<_> = all.iter().map(name_of).collect();
    match names.iter().position(|n| n == name) {
        Some(i) => Ok(all[i].clone()),
        None => Err(format!("no device is called {name:?}; there are {names:?}").into()),
    }
}

fn listen(device: &cpal::Device, to: Sender<Sound>) -> Result<(cpal::Stream, u32), Error> {
    fn open<T: SizedSample>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        to: Sender<Sound>,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        f32: FromSample<T>,
    {
        let channels = usize::from(config.channels);
        device.build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mono = data.chunks_exact(channels).map(|frame| {
                    let sum: f32 = frame.iter().map(|s| f32::from_sample_(*s)).sum();
                    sum / channels as f32
                });
                let _ = to.send(Sound::Heard(mono.collect()));
            },
            |e| eprintln!("microphone: {e}"),
            None,
        )
    }

    let supported = device.default_input_config()?;
    let rate = supported.sample_rate();
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let stream = match format {
        SampleFormat::F32 => open::<f32>(device, config, to),
        SampleFormat::I16 => open::<i16>(device, config, to),
        SampleFormat::I24 => open::<cpal::I24>(device, config, to),
        SampleFormat::I32 => open::<i32>(device, config, to),
        other => return Err(format!("the microphone gives {other:?} samples").into()),
    }?;
    stream.play()?;
    Ok((stream, rate))
}

fn record(args: &Args) -> Result<Recording, Error> {
    let wav = args.wav.as_deref().ok_or("--wav <16-bit file> is needed")?;
    let (speech, speech_rate) = read_speech(wav)?;
    let host = cpal::default_host();
    let input = pick(
        args.input.as_deref(),
        host.default_input_device(),
        host.input_devices()?,
    )?;
    let output = pick(
        args.output.as_deref(),
        host.default_output_device(),
        host.output_devices()?,
    )?;

    let (to, sounds) = channel();
    let (_mic, mic_rate) = listen(&input, to.clone())?;
    let mut speakers = rodio::DeviceSinkBuilder::from_device(output.clone())?.open_stream()?;
    speakers.log_on_drop(false);
    println!("Microphone: {} at {mic_rate} Hz", name_of(&input));
    println!(
        "Speakers:   {} at {} Hz",
        name_of(&output),
        speakers.config().sample_rate()
    );

    let half = speech.len() / 2;
    let seconds = half / speech_rate as usize;
    let end = speech.len() * RATE as usize / speech_rate as usize + TRAILING;
    println!("\n>>> STAY QUIET for {seconds} seconds.");
    speakers.mixer().add(Tapped {
        speech: speech.into_iter(),
        rate: NonZero::new(speech_rate).ok_or("the file has no sample rate")?,
        block: Vec::new(),
        to,
    });

    let mut from_mic = SincResampler::new(mic_rate, RATE);
    let mut from_speech = SincResampler::new(speech_rate, RATE);
    let mut rec = Recording {
        mic: Vec::new(),
        played: Vec::new(),
        played_before: Vec::new(),
    };
    let mut taken = 0;
    while rec.played.len() < end {
        match sounds.recv_timeout(Duration::from_secs(5))? {
            Sound::Played(block) => {
                if taken < half && taken + block.len() >= half {
                    println!(">>> TALK NOW, over the speech, for {seconds} seconds.");
                }
                taken += block.len();
                from_speech.push(&block, &mut rec.played);
            }
            Sound::Heard(block) => {
                from_mic.push(&block, &mut rec.mic);
                let frames = rec.mic.len() / FRAME;
                rec.played_before.resize(frames, rec.played.len());
            }
        }
    }
    println!(">>> Done.\n");
    Ok(rec)
}

/// What came out of one half of the recording.
#[derive(Default)]
struct Half {
    mic: Vec<f32>,
    clean: Vec<f32>,
    likelihood: Vec<f32>,
    erle_db: Vec<f32>,
    delay_ms: i32,
    voiced: Vec<bool>,
}

impl Half {
    fn voiced_share(&self) -> f32 {
        let voiced = self.voiced.iter().filter(|v| **v).count();
        voiced as f32 / self.voiced.len().max(1) as f32
    }

    fn longest_run(&self) -> usize {
        let runs = self.voiced.split(|v| !v);
        runs.map(<[bool]>::len).max().unwrap_or(0)
    }

    fn report(&self, name: &str) {
        println!("{name} half, {:.0} s", self.mic.len() as f32 / RATE as f32);
        println!(
            "  level                {:.1} dB in, {:.1} dB out",
            level(&self.mic),
            level(&self.clean)
        );
        println!("  delay                {} ms", self.delay_ms);
        println!("  ERLE                 {:.1} dB", median(&self.erle_db));
        println!(
            "  voiced frames        {} of {} ({:.0}%), longest run {}",
            self.voiced.iter().filter(|v| **v).count(),
            self.voiced.len(),
            100.0 * self.voiced_share(),
            self.longest_run()
        );
        let sorted = sorted(&self.likelihood);
        println!(
            "  residual_likelihood  median {:.3}, from {:.3} to {:.3}",
            median(&self.likelihood),
            sorted.first().unwrap_or(&0.0),
            sorted.last().unwrap_or(&0.0)
        );
    }
}

fn level(samples: &[f32]) -> f32 {
    let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
    10.0 * (power + 1e-12).log10()
}

fn sorted(values: &[f32]) -> Vec<f32> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted
}

fn median(values: &[f32]) -> f32 {
    sorted(values)
        .get(values.len() / 2)
        .copied()
        .unwrap_or_default()
}

/// Runs the canceller over the recording; the clean microphone, and the
/// quiet and talking halves.
fn check(rec: &Recording, cancel: bool) -> (Vec<f32>, Half, Half) {
    let mut canceller = if cancel {
        EchoCanceller::new()
    } else {
        EchoCanceller::measure_only()
    };
    let mut detector = Detector::default_boxed();
    let middle = rec.played.len().saturating_sub(TRAILING) / 2;
    let (mut quiet, mut talking) = (Half::default(), Half::default());
    let mut clean = Vec::with_capacity(rec.mic.len());
    let mut strict = Vec::with_capacity(rec.mic.len());
    let mut rendered = 0;
    let mut scored = 0;
    for (frame, &played) in rec
        .mic
        .as_chunks::<FRAME>()
        .0
        .iter()
        .zip(&rec.played_before)
    {
        canceller.render(&rec.played[rendered..played]);
        rendered = played;
        let out = canceller.capture(frame);
        clean.extend(out.clean);
        strict.extend(out.strict);

        let half = if (SETTLING..middle).contains(&played) {
            Some(&mut quiet)
        } else if (middle + REACTION..middle * 2).contains(&played) {
            Some(&mut talking)
        } else {
            None
        };
        let mut voiced = None;
        if let Some(next) = strict.get(scored..scored + VOICE_FRAME) {
            voiced = Some(detector.predict_f32(next) >= VOICE_THRESHOLD);
            scored += VOICE_FRAME;
        }
        if let Some(half) = half {
            let stats = canceller.stats();
            half.mic.extend(frame);
            half.clean.extend(out.clean);
            half.likelihood.push(stats.residual_likelihood);
            half.erle_db.push(stats.erle_db);
            half.delay_ms = stats.delay_ms;
            half.voiced.extend(voiced);
        }
    }
    (clean, quiet, talking)
}

fn main() -> Result<(), Error> {
    let args = parse_args()?;
    let out = args.out.as_deref().ok_or("--out <dir> is needed")?;
    std::fs::create_dir_all(out)?;
    let rec = match &args.replay {
        Some(dir) => Recording::load(dir)?,
        None => {
            let rec = record(&args)?;
            rec.save(out)?;
            rec
        }
    };

    let (clean, quiet, talking) = check(&rec, args.cancel);
    write_wav(&out.join("clean.wav"), &clean)?;
    if !args.cancel {
        println!("The canceller was off.");
    }
    quiet.report("Quiet");
    talking.report("Talking");

    let verdict = |ok: bool| if ok { "pass" } else { "FAIL" };
    println!(
        "\nQuiet half:   {} (longest voiced run under {INTERRUPTS})",
        verdict(quiet.longest_run() < INTERRUPTS)
    );
    println!(
        "Talking half: {} (at least {:.0}% voiced)",
        verdict(talking.voiced_share() >= HEARD),
        100.0 * HEARD
    );
    println!("Recordings are in {}", out.display());
    Ok(())
}

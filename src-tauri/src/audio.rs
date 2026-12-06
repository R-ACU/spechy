//! Microphone capture through cpal, normalized to 16 kHz mono 16 bit PCM.
//!
//! The cpal stream is not Send, so it lives on its own thread; the Recorder
//! handle only holds the shared buffer and a stop channel and can therefore be
//! moved between threads by the pipeline.

use std::io::Cursor;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::FromSample;

use crate::model::MicDevice;

pub(crate) const TARGET_RATE: u32 = 16_000;
/// One level callback per 50 ms: about 20 per second.
const LEVEL_CHUNK: usize = (TARGET_RATE as usize) / 20;
/// How long opening the microphone may take before the start gives up.
const MIC_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

pub struct Recorder {
    buffer: Arc<Mutex<Vec<i16>>>,
    peak: Arc<AtomicU32>,
    /// Samples already handed out by `take_segment`, for the total duration.
    taken: AtomicU64,
    stop: Option<mpsc::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn start(
        device_name: &str,
        on_level: impl Fn(f32) + Send + 'static,
    ) -> Result<Recorder, String> {
        let buffer: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::with_capacity(
            TARGET_RATE as usize * 10,
        )));
        let peak = Arc::new(AtomicU32::new(0));

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let thread_buffer = Arc::clone(&buffer);
        let thread_peak = Arc::clone(&peak);
        let wanted = device_name.to_string();

        let handle = std::thread::spawn(move || {
            match build_stream(&wanted, thread_buffer, thread_peak, on_level) {
                Ok(stream) => {
                    if let Err(error) = stream.play() {
                        let _ = ready_tx.send(Err(format!("Could not start the microphone: {error}")));
                        return;
                    }
                    let _ = ready_tx.send(Ok(()));
                    // Block until stop() drops the sender or sends a signal.
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            }
        });

        // A device that never answers (a Bluetooth headset switching profiles,
        // a stuck audio driver) must not block the caller forever: the hotkey
        // worker calls this, and a hang there made every later hotkey dead.
        // On timeout `stop_tx` is dropped with this frame, so a stream that
        // opens late ends right away instead of recording in the background.
        match ready_rx.recv_timeout(MIC_OPEN_TIMEOUT) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err("The microphone did not respond. Check that it is connected and not used exclusively by another app.".to_string())
            }
            Ok(Ok(())) => Ok(Recorder {
                buffer,
                peak,
                taken: AtomicU64::new(0),
                stop: Some(stop_tx),
                handle: Some(handle),
            }),
            Ok(Err(error)) => Err(error),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("The microphone thread stopped unexpectedly.".to_string())
            }
        }
    }

    fn samples(&self) -> std::sync::MutexGuard<'_, Vec<i16>> {
        match self.buffer.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// WAV of at most the last `max_secs` seconds since the start or the last
    /// `take_segment`, for the live transcript. The flag says whether older
    /// audio was left out. Does not stop the recording.
    pub fn snapshot_tail_wav(&self, max_secs: u32) -> (Vec<u8>, bool) {
        let tail = {
            let samples = self.samples();
            let (from, cut) = tail_start(samples.len(), max_secs);
            (samples[from..].to_vec(), cut)
        };
        (encode_wav(&tail.0), tail.1)
    }

    /// Hands-free segments without a gap: returns everything since the start
    /// or the last call as WAV while the microphone keeps running. The cut
    /// lands in the quietest 30 ms within the last 2 s, so it falls between
    /// words; the audio after the cut stays for the next segment (or `stop`).
    pub fn take_segment(&self) -> Vec<u8> {
        let segment = split_segment(&mut self.samples());
        self.taken.fetch_add(segment.len() as u64, Ordering::Relaxed);
        encode_wav(&segment)
    }

    /// Stops the stream and returns the WAV since the last `take_segment` (the
    /// whole recording if there was none) plus the duration of the whole
    /// recording in ms, taken segments included.
    pub fn stop(mut self) -> (Vec<u8>, u64) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        let samples = self.samples().clone();
        let total = self.taken.load(Ordering::Relaxed) + samples.len() as u64;
        let duration_ms = (total * 1000) / TARGET_RATE as u64;
        (encode_wav(&samples), duration_ms)
    }

    /// Throw away everything recorded so far. The microphone preview keeps no
    /// audio at all, so its buffer must not grow while the meter is open.
    pub fn discard(&self) {
        self.samples().clear();
    }

    /// Highest RMS seen over the whole recording, taken segments included,
    /// for the silence check.
    pub fn peak_rms(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

// ------------------------------------------------------------------ silence

/// The speech gate never goes above this RMS: windows below it can count as
/// silence. Each recording gets its own gate from its noise floor (`levels`),
/// because a fixed 0.01 cut real words out of quiet microphones.
#[cfg(not(target_os = "linux"))]
const GATE_MAX: f32 = 0.01;
/// A USB microphone under PipeWire idles around 0.0003 and speaks around 0.005:
/// 0.01 dropped every dictation there as silence (same value as the old script).
#[cfg(target_os = "linux")]
const GATE_MAX: f32 = 0.002;
/// The gate never goes below this, so a perfectly silent recording (a mic with
/// noise suppression delivers exact zeros) still counts as silent.
const GATE_MIN: f32 = 0.0015;
/// The gate sits this far above the noise floor (about +10 dB).
const GATE_OVER_FLOOR: f32 = 3.2;
/// The noise floor is this percentile of the 50 ms window levels.
const FLOOR_PERCENTILE: f32 = 0.15;
/// Analysis window: 50 ms, same resolution as the level meter.
const SILENCE_WINDOW: usize = LEVEL_CHUNK;
/// Silence kept before the first and after the last speech window so word
/// edges are not clipped.
const EDGE_PAD: usize = 8;
/// An interior silence longer than this many windows (1.5 s) is compressed:
/// Whisper invents text on long quiet stretches.
const MAX_GAP: usize = 30;
/// What a compressed gap keeps on each side (400 ms).
const GAP_KEEP: usize = 8;

/// Decode a WAV we encoded ourselves back to 16 kHz mono samples.
pub fn decode_wav(wav: &[u8]) -> Vec<i16> {
    let cursor = Cursor::new(wav);
    let Ok(mut reader) = hound::WavReader::new(cursor) else {
        return Vec::new();
    };
    reader.samples::<i16>().map(|s| s.unwrap_or(0)).collect()
}

/// RMS of every 50 ms window in the buffer.
fn window_rms(samples: &[i16]) -> Vec<f32> {
    samples
        .chunks(SILENCE_WINDOW)
        .map(|window| {
            let sum: f64 = window
                .iter()
                .map(|&s| {
                    let v = f64::from(s) / 32768.0;
                    v * v
                })
                .sum();
            (sum / window.len() as f64).sqrt() as f32
        })
        .collect()
}

/// Level picture of one recording, from its 50 ms window RMS values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    /// Noise floor: a low percentile of the window levels.
    pub floor: f32,
    /// Windows at or above this count as speech.
    pub gate: f32,
    /// Loudest window.
    pub peak: f32,
    /// Share of windows at or above the gate.
    pub speech: f32,
}

/// Gate and floor for one recording. The gate follows the noise floor of this
/// very recording, between GATE_MIN and GATE_MAX: a quiet USB microphone keeps
/// its quiet words, a noisy room does not open the gate for its hum. A short
/// clip that is speech from end to end has a "floor" that is really quiet
/// speech; GATE_MAX caps the gate there at the old fixed value.
fn levels_of(rms: &[f32]) -> Levels {
    if rms.is_empty() {
        return Levels { floor: 0.0, gate: GATE_MAX, peak: 0.0, speech: 0.0 };
    }
    let mut sorted = rms.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let floor = sorted[((sorted.len() - 1) as f32 * FLOOR_PERCENTILE) as usize];
    let gate = (floor * GATE_OVER_FLOOR).clamp(GATE_MIN, GATE_MAX);
    let peak = *sorted.last().unwrap_or(&0.0);
    let speech = rms.iter().filter(|&&r| r >= gate).count() as f32 / rms.len() as f32;
    Levels { floor, gate, peak, speech }
}

/// Level picture of a WAV we encoded ourselves.
pub fn levels(wav: &[u8]) -> Levels {
    levels_of(&window_rms(&decode_wav(wav)))
}

/// Whether a recording holds anything worth transcribing: its loudest window
/// clearly stands out of its own noise floor. Never stricter than the old
/// fixed check (a window at GATE_MAX always counts).
pub fn has_speech(levels: &Levels) -> bool {
    levels.peak >= (levels.gate * 2.0).min(GATE_MAX)
}

/// Share of 50 ms windows holding speech-level audio. Low values mean the
/// recording is mostly silence or noise, where Whisper tends to hallucinate.
pub fn speech_fraction(wav: &[u8]) -> f32 {
    levels(wav).speech
}

/// Remove silence: the edges are trimmed and interior gaps longer than
/// MAX_GAP are compressed to GAP_KEEP on both sides. An empty result means
/// the recording holds nothing audible and must not reach the transcriber.
pub fn trim_silence(wav: &[u8]) -> Vec<u8> {
    let samples = decode_wav(wav);
    let rms = window_rms(&samples);
    let level = levels_of(&rms);
    if !has_speech(&level) {
        return Vec::new();
    }
    let gate = level.gate;
    let Some(first) = rms.iter().position(|&r| r >= gate) else {
        return Vec::new();
    };
    let last = rms.iter().rposition(|&r| r >= gate).unwrap();
    let start = first.saturating_sub(EDGE_PAD);
    let end = (last + EDGE_PAD + 1).min(rms.len());

    let mut keep = vec![false; rms.len()];
    let mut i = start;
    while i < end {
        if rms[i] >= gate {
            keep[i] = true;
            i += 1;
            continue;
        }
        let gap_start = i;
        while i < end && rms[i] < gate {
            i += 1;
        }
        let gap_end = i;
        if gap_end - gap_start <= MAX_GAP {
            for k in gap_start..gap_end {
                keep[k] = true;
            }
        } else {
            for k in gap_start..(gap_start + GAP_KEEP).min(gap_end) {
                keep[k] = true;
            }
            for k in gap_end.saturating_sub(GAP_KEEP).max(gap_start)..gap_end {
                keep[k] = true;
            }
        }
    }

    let mut kept: Vec<i16> = Vec::with_capacity(samples.len());
    for (window, chunk) in keep.iter().zip(samples.chunks(SILENCE_WINDOW)) {
        if *window {
            kept.extend_from_slice(chunk);
        }
    }
    if kept.is_empty() {
        return Vec::new();
    }
    encode_wav(&kept)
}

// ------------------------------------------------------------------ segments

/// Candidate window for a segment cut: 30 ms.
const CUT_WINDOW: usize = TARGET_RATE as usize * 30 / 1000;
/// Step between candidate windows: 10 ms.
const CUT_STEP: usize = TARGET_RATE as usize / 100;
/// How far back from the end of the buffer a segment cut may land: 2 s.
const CUT_SEARCH: usize = TARGET_RATE as usize * 2;

/// Where to cut a running recording: the middle of the quietest 30 ms window
/// between `search_from` and the end, so the cut falls into a pause or at
/// least a quiet consonant instead of the middle of a vowel. On a tie the
/// later window wins, so the current segment keeps as much as possible.
/// A search range shorter than one window cuts at the very end.
pub fn quiet_cut_index(samples: &[i16], search_from: usize) -> usize {
    let len = samples.len();
    let from = search_from.min(len);
    if len - from < CUT_WINDOW {
        return len;
    }
    let mut best_start = from;
    let mut best_energy = u64::MAX;
    let mut start = from;
    while start + CUT_WINDOW <= len {
        let energy: u64 = samples[start..start + CUT_WINDOW]
            .iter()
            .map(|&s| {
                let v = i64::from(s);
                (v * v) as u64
            })
            .sum();
        if energy <= best_energy {
            best_energy = energy;
            best_start = start;
        }
        start += CUT_STEP;
    }
    best_start + CUT_WINDOW / 2
}

/// Where the last `max_secs` seconds of a buffer of `len` samples begin, and
/// whether anything before them is left out.
fn tail_start(len: usize, max_secs: u32) -> (usize, bool) {
    let window = TARGET_RATE as usize * max_secs as usize;
    if len > window {
        (len - window, true)
    } else {
        (0, false)
    }
}

/// Remove and return the samples up to the quiet cut within the last
/// CUT_SEARCH samples; what follows the cut stays in `buffer`.
fn split_segment(buffer: &mut Vec<i16>) -> Vec<i16> {
    let cut = quiet_cut_index(buffer, buffer.len().saturating_sub(CUT_SEARCH));
    buffer.drain(..cut).collect()
}

/// Sample ranges that split a finished recording into pieces of at most
/// `max_len` samples, each cut at the quietest spot within the last `search`
/// samples of its piece (`quiet_cut_index`). Recordings up to `whole_up_to`
/// samples stay one range, and the last piece may run up to `whole_up_to`, so
/// a part only a little over the limit is not split into a stub. The ranges
/// are back to back and cover every sample exactly once.
pub fn piece_ranges(samples: &[i16], max_len: usize, whole_up_to: usize, search: usize) -> Vec<std::ops::Range<usize>> {
    let len = samples.len();
    let max_len = max_len.max(1);
    let whole_up_to = whole_up_to.max(max_len);
    let search = search.min(max_len - 1);
    let mut ranges = Vec::new();
    let mut start = 0;
    while len - start > whole_up_to {
        let window = &samples[start..start + max_len];
        // At least one sample per piece, so the loop always moves on.
        let cut = quiet_cut_index(window, max_len - search).clamp(1, max_len);
        ranges.push(start..start + cut);
        start += cut;
    }
    ranges.push(start..len);
    ranges
}

// ------------------------------------------------------------------ encoding

/// 16 kHz mono 16 bit WAV, the format every transcriber gets.
pub fn encode_wav(samples: &[i16]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: TARGET_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::<u8>::new());
    {
        let mut writer = match hound::WavWriter::new(&mut cursor, spec) {
            Ok(writer) => writer,
            Err(_) => return Vec::new(),
        };
        for sample in samples {
            if writer.write_sample(*sample).is_err() {
                break;
            }
        }
        let _ = writer.finalize();
    }
    cursor.into_inner()
}

// ------------------------------------------------------------------ capture

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

fn pick_device(wanted: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if !wanted.is_empty() {
        if let Ok(devices) = host.input_devices() {
            for device in devices {
                if device_name(&device).as_deref() == Some(wanted) {
                    return Ok(device);
                }
            }
        }
        log::warn!("chosen microphone \"{wanted}\" not found, using the system default");
    }
    host.default_input_device()
        .ok_or_else(|| "No microphone found.".to_string())
}

/// Rank for fallback formats: float first, then the common integer widths.
fn format_rank(format: cpal::SampleFormat) -> u8 {
    use cpal::SampleFormat::*;
    match format {
        F32 => 0,
        I16 => 1,
        I24 => 2,
        I32 => 3,
        F64 => 4,
        _ => 9,
    }
}

/// The format tried first: the device's own default (the Windows mix format).
fn default_candidate(device: &cpal::Device) -> Option<cpal::SupportedStreamConfig> {
    match device.default_input_config() {
        Ok(config) => Some(config),
        Err(error) => {
            log::warn!("microphone default config unavailable: {error}");
            None
        }
    }
}

/// Every other format the driver reports as supported, best first. Some
/// devices reject their default format in shared mode with "invalid parameter"
/// (0x80070057); one of these usually opens.
///
/// Only ask for this after the default format failed: the query probes the
/// driver format by format and can take several seconds, which would sit
/// between the hotkey and the start of every single dictation.
fn fallback_candidates(
    device: &cpal::Device,
    tried: Option<&cpal::SupportedStreamConfig>,
) -> Vec<cpal::SupportedStreamConfig> {
    let mut out: Vec<cpal::SupportedStreamConfig> = Vec::new();
    if let Ok(ranges) = device.supported_input_configs() {
        let mut ranges: Vec<_> = ranges.collect();
        ranges.sort_by_key(|range| (format_rank(range.sample_format()), range.channels()));
        for range in ranges {
            let rate = [48_000, 44_100, TARGET_RATE]
                .into_iter()
                .find(|rate| range.contains_rate(*rate))
                .unwrap_or_else(|| range.max_sample_rate());
            let config = range.with_sample_rate(rate);
            let duplicate = tried.into_iter().chain(out.iter()).any(|known| {
                known.sample_format() == config.sample_format()
                    && known.channels() == config.channels()
                    && known.sample_rate() == config.sample_rate()
            });
            if !duplicate {
                out.push(config);
            }
        }
    }
    out
}

fn build_stream(
    wanted: &str,
    buffer: Arc<Mutex<Vec<i16>>>,
    peak: Arc<AtomicU32>,
    on_level: impl Fn(f32) + Send + 'static,
) -> Result<cpal::Stream, String> {
    // Shared so every format attempt can get its own callback.
    let on_level = Arc::new(Mutex::new(on_level));
    let device = pick_device(wanted)?;
    match open_device(&device, &buffer, &peak, &on_level) {
        Ok(stream) => Ok(stream),
        Err(error) => {
            // A chosen microphone that will not open: fall back to the system default.
            let default = cpal::default_host().default_input_device();
            match default {
                Some(default) if default != device => {
                    log::warn!("chosen microphone failed ({error}), trying the system default");
                    open_device(&default, &buffer, &peak, &on_level).map_err(|_| error)
                }
                _ => Err(error),
            }
        }
    }
}

fn open_device<L: Fn(f32) + Send + 'static>(
    device: &cpal::Device,
    buffer: &Arc<Mutex<Vec<i16>>>,
    peak: &Arc<AtomicU32>,
    on_level: &Arc<Mutex<L>>,
) -> Result<cpal::Stream, String> {
    let try_config = |config: &cpal::SupportedStreamConfig| {
        run_format(
            config.sample_format(),
            device,
            config.config(),
            Arc::clone(buffer),
            Arc::clone(peak),
            {
                let on_level = Arc::clone(on_level);
                move |level: f32| {
                    if let Ok(callback) = on_level.lock() {
                        callback(level);
                    }
                }
            },
        )
    };
    let describe = |config: &cpal::SupportedStreamConfig| {
        format!("{} {} ch {} Hz", config.sample_format(), config.channels(), config.sample_rate())
    };

    // The normal case: the default format opens, and nothing else is asked of
    // the driver.
    let default = default_candidate(device);
    let mut first_error: Option<String> = None;
    if let Some(config) = &default {
        match try_config(config) {
            Ok(stream) => {
                log::info!(
                    "microphone opened: {} ({})",
                    device_name(device).unwrap_or_default(),
                    describe(config)
                );
                return Ok(stream);
            }
            Err(error) => {
                log::warn!("microphone format {} failed: {error}", describe(config));
                first_error = Some(error);
            }
        }
    }

    let fallbacks = fallback_candidates(device, default.as_ref());
    if default.is_none() && fallbacks.is_empty() {
        return Err("Microphone config unavailable.".to_string());
    }
    for config in &fallbacks {
        match try_config(config) {
            Ok(stream) => {
                log::info!(
                    "microphone opened with fallback format: {} ({})",
                    device_name(device).unwrap_or_default(),
                    describe(config)
                );
                return Ok(stream);
            }
            Err(error) => {
                log::warn!("microphone format {} failed: {error}", describe(config));
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.unwrap_or_else(|| "Could not open the microphone.".to_string()))
}

fn run_format(
    sample_format: cpal::SampleFormat,
    device: &cpal::Device,
    config: cpal::StreamConfig,
    buffer: Arc<Mutex<Vec<i16>>>,
    peak: Arc<AtomicU32>,
    on_level: impl Fn(f32) + Send + 'static,
) -> Result<cpal::Stream, String> {
    use cpal::SampleFormat as F;
    match sample_format {
        F::F32 => run::<f32>(device, config, buffer, peak, on_level),
        F::F64 => run::<f64>(device, config, buffer, peak, on_level),
        F::I16 => run::<i16>(device, config, buffer, peak, on_level),
        F::U16 => run::<u16>(device, config, buffer, peak, on_level),
        F::I24 => run::<cpal::I24>(device, config, buffer, peak, on_level),
        F::I32 => run::<i32>(device, config, buffer, peak, on_level),
        F::U32 => run::<u32>(device, config, buffer, peak, on_level),
        F::I8 => run::<i8>(device, config, buffer, peak, on_level),
        F::U8 => run::<u8>(device, config, buffer, peak, on_level),
        other => Err(format!("Unsupported microphone sample format: {other}")),
    }
}

/// Level curve: raw RMS is tiny for normal speech, so lift it with a soft knee.
fn level_from_rms(rms: f32) -> f32 {
    let lifted = ((rms - 0.002).max(0.0) * 15.0).clamp(0.0, 1.0);
    lifted.powf(0.7)
}

/// -6 dB point of the anti-alias low-pass. Whisper looks at 0 to 8 kHz; the
/// filter is down by over 70 dB from about 8.4 kHz, so nothing above 8 kHz
/// folds back into the band Whisper hears.
const LOWPASS_CUTOFF_HZ: f64 = 7_600.0;
/// Width of the filter's transition band; sets the tap count per source rate.
const LOWPASS_TRANSITION_HZ: f64 = 1_600.0;

/// Windowed-sinc low-pass (Blackman window) for `source_rate`, unity gain.
fn lowpass_taps(source_rate: u32) -> Vec<f32> {
    let rate = f64::from(source_rate);
    // Blackman: transition width about 5.5 * rate / taps.
    let mut count = (5.5 * rate / LOWPASS_TRANSITION_HZ).ceil() as usize;
    if count % 2 == 0 {
        count += 1;
    }
    let fc = LOWPASS_CUTOFF_HZ / rate;
    let middle = (count - 1) as f64 / 2.0;
    let mut taps: Vec<f64> = (0..count)
        .map(|k| {
            let x = k as f64 - middle;
            let sinc = if x == 0.0 {
                2.0 * fc
            } else {
                (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x)
            };
            let phase = 2.0 * std::f64::consts::PI * k as f64 / (count - 1) as f64;
            let window = 0.42 - 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos();
            sinc * window
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    for tap in &mut taps {
        *tap /= sum;
    }
    taps.into_iter().map(|t| t as f32).collect()
}

/// Mono stream at the device rate in, 16 kHz out. A microphone at 48 kHz
/// delivers sound up to 24 kHz; picking every third sample without a filter
/// folded hiss and sibilants above 8 kHz back into the speech band (a USB
/// mic made Whisper worse than the laptop's own 16 kHz array). So a low-pass
/// runs at the source rate first, then linear interpolation picks the
/// output samples. Sources at or below 16 kHz skip the filter.
struct Resampler {
    ratio: f64,
    taps: Vec<f32>,
    /// The last `taps.len()` inputs, stored twice so one window is contiguous.
    history: Vec<f32>,
    pos: usize,
    frame_index: f64,
    next_out: f64,
    previous: f32,
}

impl Resampler {
    fn new(source_rate: u32) -> Resampler {
        let source_rate = source_rate.max(1);
        let taps = if source_rate > TARGET_RATE { lowpass_taps(source_rate) } else { Vec::new() };
        let history = vec![0.0; taps.len() * 2];
        Resampler {
            ratio: f64::from(source_rate) / f64::from(TARGET_RATE),
            taps,
            history,
            pos: 0,
            frame_index: 0.0,
            next_out: 0.0,
            previous: 0.0,
        }
    }

    fn filter(&mut self, sample: f32) -> f32 {
        let n = self.taps.len();
        if n == 0 {
            return sample;
        }
        self.history[self.pos] = sample;
        self.history[self.pos + n] = sample;
        self.pos = (self.pos + 1) % n;
        // Oldest to newest; the taps are symmetric.
        self.history[self.pos..self.pos + n]
            .iter()
            .zip(&self.taps)
            .map(|(x, t)| x * t)
            .sum()
    }

    /// Feed one input frame; `emit` gets every 16 kHz sample that falls
    /// between the previous and this frame.
    fn push(&mut self, sample: f32, mut emit: impl FnMut(f32)) {
        let current = self.filter(sample);
        while self.next_out <= self.frame_index {
            let t = (self.next_out - (self.frame_index - 1.0)).clamp(0.0, 1.0) as f32;
            emit(self.previous + (current - self.previous) * t);
            self.next_out += self.ratio;
        }
        self.previous = current;
        self.frame_index += 1.0;
    }
}

/// cpal 0.18 flags the first packet after a start as a discontinuity, although
/// it arrives whole (measured 240 to 260 ms after the stream is built). Errors
/// this early are noise; later ones are real drops.
const STARTUP_ERROR_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

fn run<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    buffer: Arc<Mutex<Vec<i16>>>,
    peak: Arc<AtomicU32>,
    on_level: impl Fn(f32) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let mut resampler = Resampler::new(config.sample_rate);
    // Level accumulator.
    let mut square_sum: f64 = 0.0;
    let mut square_count: usize = 0;
    // Per-channel level over the first second, logged once: a stereo USB mic
    // with one dead channel halves its level in the mono mix.
    let probe_frames = config.sample_rate.max(1) as usize;
    let mut probe_seen: usize = 0;
    let mut probe_sums: Vec<f64> = vec![0.0; channels];

    let mut converted: Vec<i16> = Vec::with_capacity(4096);

    let opened = std::time::Instant::now();
    let error_callback = move |error| {
        let after = opened.elapsed();
        if after < STARTUP_ERROR_GRACE {
            log::debug!("microphone stream error at start (ignored): {error}");
        } else {
            log::warn!("microphone stream error after {} ms: {error}", after.as_millis());
        }
    };

    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                converted.clear();
                for frame in data.chunks(channels) {
                    let mut mono = 0.0f32;
                    for (channel, sample) in frame.iter().enumerate() {
                        let value = f32::from_sample_(*sample);
                        mono += value;
                        if probe_seen < probe_frames {
                            probe_sums[channel] += f64::from(value * value);
                        }
                    }
                    mono /= frame.len().max(1) as f32;
                    if probe_seen < probe_frames {
                        probe_seen += 1;
                        if probe_seen == probe_frames {
                            let levels: Vec<String> = probe_sums
                                .iter()
                                .map(|sum| format!("{:.4}", (sum / probe_frames as f64).sqrt()))
                                .collect();
                            log::info!("microphone channel levels (first second): {}", levels.join(" / "));
                        }
                    }

                    resampler.push(mono, |value| {
                        converted.push((value.clamp(-1.0, 1.0) * 32767.0) as i16);
                        square_sum += f64::from(value * value);
                        square_count += 1;
                    });
                }

                if !converted.is_empty() {
                    if let Ok(mut guard) = buffer.lock() {
                        guard.extend_from_slice(&converted);
                    }
                }

                while square_count >= LEVEL_CHUNK {
                    let rms = (square_sum / square_count as f64).sqrt() as f32;
                    square_sum = 0.0;
                    square_count = 0;
                    let previous_peak = f32::from_bits(peak.load(Ordering::Relaxed));
                    if rms > previous_peak {
                        peak.store(rms.to_bits(), Ordering::Relaxed);
                    }
                    on_level(level_from_rms(rms));
                }
            },
            error_callback,
            None,
        )
        .map_err(|error| format!("Could not open the microphone: {error}"))?;

    Ok(stream)
}

// ------------------------------------------------------------------ devices

pub fn list_devices() -> Vec<MicDevice> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|device| device_name(&device))
        .unwrap_or_default();

    let mut out = Vec::new();
    if let Ok(devices) = host.input_devices() {
        for device in devices {
            if let Some(name) = device_name(&device) {
                let is_default = name == default_name;
                if !out.iter().any(|d: &MicDevice| d.name == name) {
                    out.push(MicDevice { name, is_default });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loud_samples(count: usize) -> Vec<i16> {
        vec![16_000; count]
    }

    #[test]
    fn trim_silence_drops_a_recording_without_speech() {
        let silence = encode_wav(&vec![0; TARGET_RATE as usize]);
        assert!(trim_silence(&silence).is_empty());
    }

    #[test]
    fn trim_silence_cuts_the_quiet_tail() {
        // Half a second of signal, then two seconds of silence.
        let mut samples = loud_samples(8000);
        samples.extend_from_slice(&vec![0; (TARGET_RATE as usize) * 2]);
        let decoded = decode_wav(&trim_silence(&encode_wav(&samples)));
        assert!(decoded.len() >= 8000);
        // Speech plus at most the edge pad and one window of slack.
        assert!(decoded.len() <= 8000 + (EDGE_PAD + 1) * SILENCE_WINDOW);
    }

    #[test]
    fn trim_silence_keeps_short_pauses_and_compresses_long_ones() {
        // 0.5 s speech, 0.5 s pause, 0.5 s speech, 4 s pause, 0.5 s speech.
        let mut samples = loud_samples(8000);
        samples.extend_from_slice(&vec![0; 8000]);
        samples.extend_from_slice(&loud_samples(8000));
        samples.extend_from_slice(&vec![0; (TARGET_RATE as usize) * 4]);
        samples.extend_from_slice(&loud_samples(8000));
        let decoded = decode_wav(&trim_silence(&encode_wav(&samples)));
        // The 0.5 s pause survives whole, the 4 s pause shrinks to 2 * GAP_KEEP.
        assert!(decoded.len() <= 8000 * 3 + (EDGE_PAD + GAP_KEEP * 2 + 2) * SILENCE_WINDOW);
        assert!(decoded.len() >= 8000 * 3 + 8000);
    }

    /// RMS of a sine at `freq` after the resampler, skipping the filter's warm-up.
    fn resampled_sine_rms(source_rate: u32, freq: f64, amplitude: f32) -> (f32, usize) {
        let mut resampler = Resampler::new(source_rate);
        let mut out: Vec<f32> = Vec::new();
        for n in 0..source_rate as usize {
            let x = amplitude * (2.0 * std::f64::consts::PI * freq * n as f64 / f64::from(source_rate)).sin() as f32;
            resampler.push(x, |y| out.push(y));
        }
        let count = out.len();
        let tail = &out[400..];
        let rms = (tail.iter().map(|y| y * y).sum::<f32>() / tail.len() as f32).sqrt();
        (rms, count)
    }

    fn db(ratio: f32) -> f32 {
        20.0 * ratio.log10()
    }

    #[test]
    fn resampler_keeps_the_speech_band() {
        let input_rms = 0.5 / 2f32.sqrt();
        for rate in [48_000, 44_100, 96_000] {
            for freq in [300.0, 1_000.0, 3_000.0, 5_000.0] {
                let (rms, _) = resampled_sine_rms(rate, freq, 0.5);
                let change = db(rms / input_rms);
                assert!(change.abs() < 1.0, "{rate} Hz source, {freq} Hz tone changed by {change:.2} dB");
            }
        }
    }

    #[test]
    fn resampler_stops_sound_above_8khz_from_folding_back() {
        // Without the low-pass these came out at full level as 6, 4 and 4.1 kHz.
        let input_rms = 0.5 / 2f32.sqrt();
        for (rate, freq) in [(48_000, 10_000.0), (48_000, 12_000.0), (44_100, 12_000.0), (48_000, 18_000.0)] {
            let (rms, _) = resampled_sine_rms(rate, freq, 0.5);
            let change = db(rms.max(1e-9) / input_rms);
            assert!(change < -50.0, "{rate} Hz source, {freq} Hz tone only down {change:.1} dB");
        }
    }

    #[test]
    fn resampler_delivers_16khz() {
        for rate in [16_000u32, 44_100, 48_000] {
            let (_, count) = resampled_sine_rms(rate, 1_000.0, 0.1);
            assert!((15_999..=16_001).contains(&count), "{rate} Hz source gave {count} samples per second");
        }
        // A 16 kHz source passes through unchanged.
        let mut resampler = Resampler::new(16_000);
        let mut out = Vec::new();
        let input = [0.1f32, -0.2, 0.3];
        for x in input {
            resampler.push(x, |y| out.push(y));
        }
        assert_eq!(out.len(), input.len());
        for (got, want) in out.iter().zip(input) {
            assert!((got - want).abs() < 1e-6, "{got} != {want}");
        }
    }

    /// Deterministic noise with roughly the given RMS.
    fn noise(count: usize, rms: f32, seed: &mut u32) -> Vec<i16> {
        (0..count)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let uniform = (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                (uniform * rms * 3f32.sqrt() * 32767.0) as i16
            })
            .collect()
    }

    #[test]
    fn trim_silence_keeps_quiet_speech_of_a_quiet_microphone() {
        // A USB mic that idles at 0.0003 and speaks at 0.005, with a softer
        // stretch at 0.003: the old fixed 0.01 threw all of it away.
        let mut seed = 7;
        let mut samples = noise(8_000, 0.0003, &mut seed);
        samples.extend(noise(16_000, 0.005, &mut seed));
        samples.extend(noise(9_600, 0.003, &mut seed));
        samples.extend(noise(16_000, 0.005, &mut seed));
        samples.extend(noise(8_000, 0.0003, &mut seed));
        let wav = encode_wav(&samples);
        let level = levels(&wav);
        assert!(level.gate < 0.003, "gate {} would cut the soft stretch", level.gate);
        let kept = decode_wav(&trim_silence(&wav)).len();
        assert!(kept >= 16_000 + 9_600 + 16_000, "only {kept} samples kept");
    }

    #[test]
    fn steady_noise_without_speech_stays_silent() {
        let mut seed = 11;
        // Relative to the cap, so the test holds for the Linux cap (0.002) too.
        for rms in [GATE_MAX * 0.05, GATE_MAX * 0.2, GATE_MAX * 0.4] {
            let wav = encode_wav(&noise(32_000, rms, &mut seed));
            assert!(trim_silence(&wav).is_empty(), "noise at {rms} counted as speech");
            assert!(!has_speech(&levels(&wav)));
        }
    }

    #[test]
    fn the_gate_never_rises_above_the_old_fixed_value() {
        // Speech from end to end: the "floor" is quiet speech, the gate stays capped.
        let mut seed = 3;
        let wav = encode_wav(&noise(32_000, 0.05, &mut seed));
        let level = levels(&wav);
        assert!(level.gate <= GATE_MAX);
        assert!(has_speech(&level));
        assert_eq!(decode_wav(&trim_silence(&wav)).len(), 32_000);
    }

    #[test]
    fn speech_fraction_counts_loud_windows() {
        let mut samples = loud_samples(8000);
        samples.extend_from_slice(&vec![0; 8000]);
        assert_eq!(speech_fraction(&encode_wav(&samples)), 0.5);
    }

    #[test]
    fn quiet_cut_index_finds_the_pause() {
        // 1 s speech, 100 ms pause, 1 s speech: the cut lands inside the pause.
        let mut samples = loud_samples(16_000);
        samples.extend_from_slice(&vec![0; 1600]);
        samples.extend_from_slice(&loud_samples(16_000));
        let cut = quiet_cut_index(&samples, 0);
        assert!((16_000..16_000 + 1600).contains(&cut), "cut at {cut}");
    }

    #[test]
    fn quiet_cut_index_prefers_the_quieter_spot_and_the_later_tie() {
        // Loud, a soft stretch, loud, a silent stretch, loud.
        let mut samples = loud_samples(4800);
        samples.extend_from_slice(&vec![2000; 1600]);
        samples.extend_from_slice(&loud_samples(4800));
        samples.extend_from_slice(&vec![0; 1600]);
        samples.extend_from_slice(&loud_samples(4800));
        let cut = quiet_cut_index(&samples, 0);
        assert!((11_200..12_800).contains(&cut), "cut at {cut}");

        // All silent: the latest window wins.
        let silent = vec![0i16; 16_000];
        let cut = quiet_cut_index(&silent, 0);
        assert!(cut >= 16_000 - CUT_WINDOW - CUT_STEP, "cut at {cut}");
    }

    #[test]
    fn quiet_cut_index_respects_search_from_and_short_ranges() {
        // A pause before search_from is ignored.
        let mut samples = vec![0; 1600];
        samples.extend_from_slice(&loud_samples(16_000));
        assert!(quiet_cut_index(&samples, 8000) >= 8000);
        // Nothing (or less than one window) to search: cut at the end.
        assert_eq!(quiet_cut_index(&samples, samples.len()), samples.len());
        assert_eq!(quiet_cut_index(&samples, samples.len() + 10), samples.len());
        assert_eq!(quiet_cut_index(&samples, samples.len() - 10), samples.len());
        assert_eq!(quiet_cut_index(&[], 0), 0);
    }

    #[test]
    fn piece_ranges_cut_a_long_recording_at_its_pauses() {
        let rate = TARGET_RATE as usize;
        // 200 s of speech with short pauses at 55 s, 112 s and 170 s.
        let mut samples = loud_samples(200 * rate);
        let pauses = [55 * rate, 112 * rate, 170 * rate];
        for &at in &pauses {
            samples[at..at + rate * 3 / 10].iter_mut().for_each(|s| *s = 0);
        }
        let (max, whole, search) = (60 * rate, 62 * rate, 10 * rate);
        let ranges = piece_ranges(&samples, max, whole, search);
        assert_eq!(ranges.len(), 4);
        // Back to back from the first to the last sample: nothing lost, nothing twice.
        assert_eq!(ranges[0].start, 0);
        assert_eq!(ranges.last().unwrap().end, samples.len());
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        assert_eq!(ranges.iter().map(|r| r.len()).sum::<usize>(), samples.len());
        for range in &ranges[..ranges.len() - 1] {
            assert!(range.len() <= max, "piece of {} samples", range.len());
        }
        assert!(ranges.last().unwrap().len() <= whole);
        // Every cut lands inside a pause.
        for (range, &at) in ranges.iter().zip(&pauses) {
            assert!(range.end > at && range.end < at + rate * 3 / 10, "cut at {} not in the pause at {at}", range.end);
        }
    }

    #[test]
    fn piece_ranges_keep_a_short_recording_whole() {
        let rate = TARGET_RATE as usize;
        let samples = loud_samples(61 * rate);
        assert_eq!(piece_ranges(&samples, 60 * rate, 62 * rate, 10 * rate), vec![0..samples.len()]);
        assert_eq!(piece_ranges(&[], 60 * rate, 62 * rate, 10 * rate), vec![0..0]);
        // Without any pause the cut still happens within the limit.
        let long = loud_samples(130 * rate);
        let ranges = piece_ranges(&long, 60 * rate, 62 * rate, 10 * rate);
        assert_eq!(ranges.len(), 3);
        assert!(ranges.iter().take(2).all(|r| r.len() <= 60 * rate && r.len() >= 50 * rate));
        assert_eq!(ranges.iter().map(|r| r.len()).sum::<usize>(), long.len());
    }

    #[test]
    fn tail_start_keeps_only_the_last_seconds() {
        let rate = TARGET_RATE as usize;
        assert_eq!(tail_start(0, 20), (0, false));
        assert_eq!(tail_start(rate * 20, 20), (0, false));
        assert_eq!(tail_start(rate * 20 + 1, 20), (1, true));
        assert_eq!(tail_start(rate * 55, 20), (rate * 35, true));
    }

    #[test]
    fn split_segment_loses_no_sample() {
        // 60 s of speech bursts with short, slightly noisy pauses of varying length.
        let mut buffer: Vec<i16> = Vec::new();
        for i in 0..60usize {
            let loud = 14_400 + (i * 37) % 800;
            buffer.extend((0..loud).map(|k| if k % 2 == 0 { 12_000 } else { -12_000 }));
            buffer.extend(std::iter::repeat(3).take(16_000 - loud));
        }
        let original = buffer.clone();
        let first = split_segment(&mut buffer);
        // The cut lands within the last 2 s, in one of the pauses.
        assert!(first.len() >= original.len() - CUT_SEARCH);
        assert!(original[first.len()].abs() < 100);
        // More audio arrives, a second segment is taken, the rest stays.
        buffer.extend_from_slice(&loud_samples(20_000));
        let second = split_segment(&mut buffer);
        let mut joined = first.clone();
        joined.extend_from_slice(&second);
        joined.extend_from_slice(&buffer);
        let mut expected = original.clone();
        expected.extend_from_slice(&loud_samples(20_000));
        assert_eq!(joined, expected);
    }
}

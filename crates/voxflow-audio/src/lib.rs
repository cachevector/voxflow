use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream, StreamConfig};
use parking_lot::{Condvar, Mutex};
use rubato::{FftFixedInOut, Resampler};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tracing::warn;
use voxflow_vad::IncrementalVoiceActivityDetector;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
pub const PRE_ROLL: Duration = Duration::from_millis(120);
pub const CALLBACK_BARRIER_TIMEOUT: Duration = Duration::from_millis(50);
const CALLBACK_FRESHNESS: Duration = Duration::from_secs(2);
const PROCESSOR_QUEUE_CAPACITY: usize = 128;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("no input device available")]
    NoInputDevice,
    #[error("no supported config for device")]
    NoSupportedConfig,
    #[error("stream error: {0}")]
    Stream(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CaptureOutcome {
    pub pcm_i16: Vec<i16>,
    pub dropped_audio: bool,
    pub barrier_timed_out: bool,
}

pub type ProcessedAudioSink = Arc<dyn Fn(&[i16]) + Send + Sync>;

enum AudioCommand {
    Shutdown,
}

enum ProcessorMessage {
    Input(Vec<f32>),
    Begin(mpsc::SyncSender<()>),
    Finish(mpsc::SyncSender<CaptureOutcome>),
    Cancel,
    SetSink(Option<ProcessedAudioSink>),
    Shutdown,
}

struct ProcessorState {
    sample_rate: u32,
    channels: usize,
    pre_roll: VecDeque<f32>,
    recording: bool,
    native_samples: usize,
    resampler: StreamingResampler,
    output: Vec<i16>,
    sink: Option<ProcessedAudioSink>,
    dropped: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    vad: IncrementalVoiceActivityDetector,
}

impl ProcessorState {
    fn new(
        sample_rate: u32,
        channels: usize,
        dropped: Arc<AtomicBool>,
        level_bits: Arc<AtomicU32>,
    ) -> Self {
        Self {
            sample_rate,
            channels,
            pre_roll: VecDeque::with_capacity(pre_roll_samples(sample_rate)),
            recording: false,
            native_samples: 0,
            resampler: StreamingResampler::new(sample_rate),
            output: Vec::new(),
            sink: None,
            dropped,
            level_bits,
            vad: IncrementalVoiceActivityDetector::default(),
        }
    }

    fn input(&mut self, interleaved: &[f32]) {
        let mono = downmix_interleaved(interleaved, self.channels);
        self.level_bits
            .store(level(&mono).to_bits(), Ordering::Relaxed);
        if self.recording {
            self.native_samples += mono.len();
            self.emit_resampled(&mono, false);
        } else {
            let capacity = pre_roll_samples(self.sample_rate);
            self.pre_roll.extend(mono);
            while self.pre_roll.len() > capacity {
                self.pre_roll.pop_front();
            }
        }
    }

    fn begin(&mut self) {
        self.recording = true;
        self.dropped.store(false, Ordering::SeqCst);
        self.output.clear();
        self.resampler = StreamingResampler::new(self.sample_rate);
        self.vad = IncrementalVoiceActivityDetector::default();
        let pre_roll: Vec<f32> = self.pre_roll.iter().copied().collect();
        self.native_samples = pre_roll.len();
        self.emit_resampled(&pre_roll, false);
    }

    fn finish(&mut self, barrier_timed_out: bool) -> CaptureOutcome {
        self.emit_resampled(&[], true);
        let tail = self.vad.finish();
        self.emit_pcm(tail);
        let expected = (self.native_samples as u64 * TARGET_SAMPLE_RATE as u64)
            .div_ceil(self.sample_rate as u64) as usize;
        self.output.truncate(expected);
        self.recording = false;
        self.native_samples = 0;
        self.pre_roll.clear();
        self.level_bits.store(0, Ordering::Relaxed);
        CaptureOutcome {
            pcm_i16: std::mem::take(&mut self.output),
            dropped_audio: self.dropped.swap(false, Ordering::SeqCst),
            barrier_timed_out,
        }
    }

    fn cancel(&mut self) {
        self.recording = false;
        self.native_samples = 0;
        self.output.clear();
        self.pre_roll.clear();
        self.resampler = StreamingResampler::new(self.sample_rate);
        self.vad = IncrementalVoiceActivityDetector::default();
        self.level_bits.store(0, Ordering::Relaxed);
    }

    fn emit_resampled(&mut self, input: &[f32], finish: bool) {
        let frames = self.resampler.push(input, finish);
        if frames.is_empty() {
            return;
        }
        let pcm: Vec<i16> = frames
            .into_iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .collect();
        match self.vad.push(&pcm) {
            Ok(accepted) => self.emit_pcm(accepted),
            Err(_) => {
                self.dropped.store(true, Ordering::SeqCst);
                self.emit_pcm(pcm);
            }
        }
    }

    fn emit_pcm(&mut self, pcm: Vec<i16>) {
        if pcm.is_empty() {
            return;
        }
        if let Some(sink) = &self.sink {
            sink(&pcm);
        }
        self.output.extend_from_slice(&pcm);
    }
}

struct StreamingResampler {
    passthrough: bool,
    inner: Option<FftFixedInOut<f32>>,
    pending: Vec<f32>,
}

impl StreamingResampler {
    fn new(sample_rate: u32) -> Self {
        if sample_rate == TARGET_SAMPLE_RATE {
            return Self {
                passthrough: true,
                inner: None,
                pending: Vec::new(),
            };
        }
        let inner = FftFixedInOut::<f32>::new(
            sample_rate as usize,
            TARGET_SAMPLE_RATE as usize,
            (sample_rate as usize / 50).max(1),
            1,
        )
        .expect("valid audio sample rates");
        Self {
            passthrough: false,
            inner: Some(inner),
            pending: Vec::new(),
        }
    }

    fn push(&mut self, input: &[f32], finish: bool) -> Vec<f32> {
        if self.passthrough {
            return input.to_vec();
        }
        self.pending.extend_from_slice(input);
        let resampler = self.inner.as_mut().expect("resampler exists");
        let chunk_size = resampler.input_frames_next();
        let mut output = Vec::new();
        while self.pending.len() >= chunk_size {
            let chunk: Vec<f32> = self.pending.drain(..chunk_size).collect();
            if let Ok(mut channels) = resampler.process(&[chunk], None) {
                output.append(&mut channels[0]);
            }
        }
        if finish && !self.pending.is_empty() {
            let chunk = std::mem::take(&mut self.pending);
            if let Ok(mut channels) = resampler.process_partial(Some(&[chunk]), None) {
                output.append(&mut channels[0]);
            }
        }
        output
    }
}

pub struct AudioCapture {
    healthy: Arc<AtomicBool>,
    last_callback_ms: Arc<AtomicU64>,
    callback_sequence: Arc<AtomicU64>,
    callback_signal: Arc<(Mutex<()>, Condvar)>,
    dropped: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    sample_rate: u32,
    processor_tx: mpsc::SyncSender<ProcessorMessage>,
    _stream_thread: JoinHandle<()>,
    _processor_thread: JoinHandle<()>,
    cmd_tx: mpsc::Sender<AudioCommand>,
}

impl AudioCapture {
    pub fn list_devices() -> Result<Vec<AudioDeviceInfo>> {
        let host = cpal::default_host();
        let default_name = host
            .default_input_device()
            .and_then(|device| device.name().ok());
        Ok(host
            .input_devices()
            .context("failed to enumerate input devices")?
            .filter_map(|device| {
                let name = device.name().ok()?;
                Some(AudioDeviceInfo {
                    id: name.clone(),
                    is_default: default_name.as_ref() == Some(&name),
                    name,
                })
            })
            .collect())
    }

    pub fn open(device_id: Option<&str>) -> Result<Self> {
        let host = cpal::default_host();
        let device = if let Some(id) = device_id {
            host.input_devices()?
                .find(|device| device.name().is_ok_and(|name| name == id))
                .context("device not found")?
        } else {
            host.default_input_device()
                .context(AudioError::NoInputDevice)?
        };
        let supported = device
            .default_input_config()
            .context(AudioError::NoSupportedConfig)?;
        let sample_rate = supported.sample_rate().0;
        let sample_format = supported.sample_format();
        let stream_config: StreamConfig = supported.into();
        let channels = stream_config.channels as usize;

        let healthy = Arc::new(AtomicBool::new(false));
        let last_callback_ms = Arc::new(AtomicU64::new(0));
        let callback_sequence = Arc::new(AtomicU64::new(0));
        let callback_signal = Arc::new((Mutex::new(()), Condvar::new()));
        let dropped = Arc::new(AtomicBool::new(false));
        let level_bits = Arc::new(AtomicU32::new(0));
        let (processor_tx, processor_rx) = mpsc::sync_channel(PROCESSOR_QUEUE_CAPACITY);

        let processor_dropped = dropped.clone();
        let processor_level = level_bits.clone();
        let processor_thread = thread::spawn(move || {
            let mut state =
                ProcessorState::new(sample_rate, channels, processor_dropped, processor_level);
            while let Ok(message) = processor_rx.recv() {
                match message {
                    ProcessorMessage::Input(samples) => state.input(&samples),
                    ProcessorMessage::Begin(reply) => {
                        state.begin();
                        let _ = reply.send(());
                    }
                    ProcessorMessage::Finish(reply) => {
                        let _ = reply.send(state.finish(false));
                    }
                    ProcessorMessage::Cancel => state.cancel(),
                    ProcessorMessage::SetSink(sink) => state.sink = sink,
                    ProcessorMessage::Shutdown => break,
                }
            }
            state.cancel();
        });

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let stream_healthy = healthy.clone();
        let stream_last_callback = last_callback_ms.clone();
        let stream_sequence = callback_sequence.clone();
        let stream_signal = callback_signal.clone();
        let stream_dropped = dropped.clone();
        let stream_processor = processor_tx.clone();
        let stream_thread = thread::spawn(move || {
            let stream = build_stream(
                &device,
                &stream_config,
                sample_format,
                stream_processor,
                stream_healthy.clone(),
                stream_last_callback,
                stream_sequence,
                stream_signal,
                stream_dropped,
            );
            let stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = ready_tx.send(Err(error.to_string()));
                    return;
                }
            };
            stream_healthy.store(true, Ordering::SeqCst);
            if let Err(error) = stream.play() {
                stream_healthy.store(false, Ordering::SeqCst);
                let _ = ready_tx.send(Err(error.to_string()));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            while !matches!(
                cmd_rx.recv_timeout(Duration::from_millis(100)),
                Ok(AudioCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected)
            ) {}
            stream_healthy.store(false, Ordering::SeqCst);
        });

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(AudioError::Stream(error).into()),
            Err(error) => {
                return Err(
                    AudioError::Stream(format!("timed out starting input stream: {error}")).into(),
                )
            }
        }
        Ok(Self {
            healthy,
            last_callback_ms,
            callback_sequence,
            callback_signal,
            dropped,
            level_bits,
            sample_rate,
            processor_tx,
            _stream_thread: stream_thread,
            _processor_thread: processor_thread,
            cmd_tx,
        })
    }

    pub fn prewarm(device_id: Option<&str>) -> Result<Self> {
        Self::open(device_id)
    }
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    pub fn is_healthy(&self) -> bool {
        let last = self.last_callback_ms.load(Ordering::SeqCst);
        self.healthy.load(Ordering::SeqCst)
            && last != 0
            && unix_time_millis().saturating_sub(last) <= CALLBACK_FRESHNESS.as_millis() as u64
    }
    pub fn set_processed_audio_sink(&self, sink: Option<ProcessedAudioSink>) {
        let _ = self.processor_tx.send(ProcessorMessage::SetSink(sink));
    }
    pub fn begin_utterance(&self) {
        let (tx, rx) = mpsc::sync_channel(1);
        let _ = self.processor_tx.send(ProcessorMessage::Begin(tx));
        let _ = rx.recv_timeout(Duration::from_millis(100));
    }
    pub fn cancel_utterance(&self) {
        let _ = self.processor_tx.send(ProcessorMessage::Cancel);
    }
    pub fn current_level(&self) -> f32 {
        f32::from_bits(self.level_bits.load(Ordering::Relaxed))
    }

    pub fn finish_utterance(&self) -> CaptureOutcome {
        let timed_out = wait_for_next_callback(
            &self.callback_sequence,
            &self.callback_signal,
            CALLBACK_BARRIER_TIMEOUT,
        );
        let (tx, rx) = mpsc::sync_channel(1);
        if self
            .processor_tx
            .send(ProcessorMessage::Finish(tx))
            .is_err()
        {
            return CaptureOutcome {
                dropped_audio: true,
                barrier_timed_out: timed_out,
                ..Default::default()
            };
        }
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(mut outcome) => {
                outcome.barrier_timed_out = timed_out;
                outcome.dropped_audio |= self.dropped.load(Ordering::SeqCst);
                outcome
            }
            Err(_) => CaptureOutcome {
                dropped_audio: true,
                barrier_timed_out: timed_out,
                ..Default::default()
            },
        }
    }
    pub fn take_utterance_pcm_i16_after_flush(&self) -> Vec<i16> {
        self.finish_utterance().pcm_i16
    }
    pub fn take_utterance_pcm_i16(&self) -> Vec<i16> {
        self.finish_utterance().pcm_i16
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(AudioCommand::Shutdown);
        let _ = self.processor_tx.send(ProcessorMessage::Shutdown);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_stream(
    device: &Device,
    config: &StreamConfig,
    format: SampleFormat,
    processor: mpsc::SyncSender<ProcessorMessage>,
    healthy: Arc<AtomicBool>,
    last_callback: Arc<AtomicU64>,
    sequence: Arc<AtomicU64>,
    signal: Arc<(Mutex<()>, Condvar)>,
    dropped: Arc<AtomicBool>,
) -> Result<Stream> {
    macro_rules! callback {
        ($convert:expr) => {{
            let processor = processor.clone();
            let last_callback = last_callback.clone();
            let sequence = sequence.clone();
            let signal = signal.clone();
            let dropped = dropped.clone();
            move |data, _| {
                last_callback.store(unix_time_millis(), Ordering::SeqCst);
                let samples: Vec<f32> = $convert(data);
                if processor
                    .try_send(ProcessorMessage::Input(samples))
                    .is_err()
                {
                    dropped.store(true, Ordering::SeqCst);
                }
                sequence.fetch_add(1, Ordering::SeqCst);
                signal.1.notify_all();
            }
        }};
    }
    let healthy_for_error = healthy.clone();
    let error = move |error| {
        healthy_for_error.store(false, Ordering::SeqCst);
        warn!("audio stream error: {error}");
    };
    match format {
        SampleFormat::F32 => {
            device.build_input_stream(config, callback!(|data: &[f32]| data.to_vec()), error, None)
        }
        SampleFormat::I16 => device.build_input_stream(
            config,
            callback!(|data: &[i16]| data
                .iter()
                .map(|&sample| sample as f32 / i16::MAX as f32)
                .collect()),
            error,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            config,
            callback!(|data: &[u16]| data
                .iter()
                .map(|&sample| sample as f32 / u16::MAX as f32 * 2.0 - 1.0)
                .collect()),
            error,
            None,
        ),
        _ => anyhow::bail!("unsupported sample format"),
    }
    .context("build stream")
}

pub fn downmix_interleaved(samples: &[f32], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

fn pre_roll_samples(sample_rate: u32) -> usize {
    (sample_rate as u64 * PRE_ROLL.as_millis() as u64 / 1_000) as usize
}
fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        0.0
    } else {
        ((samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
            * 3.5)
            .clamp(0.0, 1.0)
    }
}
fn unix_time_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn wait_for_next_callback(
    sequence: &AtomicU64,
    signal: &(Mutex<()>, Condvar),
    timeout: Duration,
) -> bool {
    let observed = sequence.load(Ordering::SeqCst);
    let mut guard = signal.0.lock();
    signal.1.wait_for(&mut guard, timeout).timed_out()
        && sequence.load(Ordering::SeqCst) == observed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stereo_is_averaged_to_mono() {
        assert_eq!(
            downmix_interleaved(&[1.0, -1.0, 0.5, 0.25], 2),
            vec![0.0, 0.375]
        );
    }
    #[test]
    fn pre_roll_is_120_ms() {
        assert_eq!(pre_roll_samples(48_000), 5_760);
    }
    #[test]
    fn band_limited_resampling_preserves_duration() {
        let input = vec![0.2; 48_000];
        let mut resampler = StreamingResampler::new(48_000);
        let output = resampler.push(&input, true);
        assert!((output.len() as isize - 16_000).abs() < 500);
    }
    #[test]
    fn band_limited_resampling_suppresses_above_nyquist_audio() {
        let input: Vec<f32> = (0..48_000)
            .map(|index| (2.0 * std::f32::consts::PI * 12_000.0 * index as f32 / 48_000.0).sin())
            .collect();
        let mut resampler = StreamingResampler::new(48_000);
        let output = resampler.push(&input, true);
        let rms = (output.iter().map(|sample| sample * sample).sum::<f32>()
            / output.len().max(1) as f32)
            .sqrt();
        assert!(rms < 0.08, "aliased RMS was {rms}");
    }
    #[test]
    fn cancellation_clears_audio_buffer() {
        let dropped = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(0));
        let mut state = ProcessorState::new(16_000, 1, dropped, level);
        state.begin();
        state.input(&[0.2; 1_000]);
        state.cancel();
        assert!(state.output.is_empty());
        assert!(!state.recording);
    }
    #[test]
    fn callback_barrier_records_timeout() {
        let sequence = AtomicU64::new(0);
        let signal = (Mutex::new(()), Condvar::new());
        assert!(wait_for_next_callback(
            &sequence,
            &signal,
            Duration::from_millis(1)
        ));
    }
}

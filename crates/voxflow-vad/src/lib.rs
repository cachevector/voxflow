use thiserror::Error;
use webrtc_vad::{SampleRate, Vad, VadMode};

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_MS: u32 = 30;
pub const FRAME_SAMPLES: usize = (SAMPLE_RATE as usize * FRAME_MS as usize) / 1000;
const PRE_ROLL_FRAMES: usize = 5; // 150 ms
const POST_ROLL_FRAMES: usize = 10; // 300 ms

#[derive(Debug, Error)]
pub enum VadError {
    #[error("invalid frame size: expected {FRAME_SAMPLES} samples")]
    InvalidFrameSize,
}

pub struct VoiceActivityDetector {
    vad: Vad,
}

/// Incremental 30 ms VAD gate. It delays output until speech is detected, then
/// releases the retained pre-roll and one continuous span. If VAD never fires,
/// it returns the complete input at finish so a false negative cannot erase a
/// short utterance.
pub struct IncrementalVoiceActivityDetector {
    detector: VoiceActivityDetector,
    pending: Vec<i16>,
    before_speech: Vec<i16>,
    speech_started: bool,
}

impl Default for IncrementalVoiceActivityDetector {
    fn default() -> Self {
        Self {
            detector: VoiceActivityDetector::default_detector(),
            pending: Vec::new(),
            before_speech: Vec::new(),
            speech_started: false,
        }
    }
}

impl IncrementalVoiceActivityDetector {
    pub fn push(&mut self, pcm: &[i16]) -> Result<Vec<i16>, VadError> {
        self.pending.extend_from_slice(pcm);
        let mut accepted = Vec::new();
        while self.pending.len() >= FRAME_SAMPLES {
            let frame: Vec<i16> = self.pending.drain(..FRAME_SAMPLES).collect();
            if self.speech_started {
                accepted.extend(frame);
            } else {
                self.before_speech.extend_from_slice(&frame);
                if self.detector.is_speech_frame(&frame)? {
                    self.speech_started = true;
                    let keep = PRE_ROLL_FRAMES * FRAME_SAMPLES;
                    let start = self.before_speech.len().saturating_sub(keep);
                    accepted.extend_from_slice(&self.before_speech[start..]);
                    self.before_speech.clear();
                }
            }
        }
        Ok(accepted)
    }

    pub fn finish(&mut self) -> Vec<i16> {
        if self.speech_started {
            std::mem::take(&mut self.pending)
        } else {
            let mut all = std::mem::take(&mut self.before_speech);
            all.append(&mut self.pending);
            all
        }
    }
}

impl VoiceActivityDetector {
    pub fn new(aggressiveness: u8) -> Self {
        let mode = match aggressiveness {
            0 => VadMode::Quality,
            1 => VadMode::LowBitrate,
            2 => VadMode::Aggressive,
            _ => VadMode::VeryAggressive,
        };
        Self {
            vad: Vad::new_with_rate_and_mode(SampleRate::Rate16kHz, mode),
        }
    }

    pub fn default_detector() -> Self {
        Self::new(2)
    }

    pub fn is_speech_frame(&mut self, frame: &[i16]) -> Result<bool, VadError> {
        if frame.len() != FRAME_SAMPLES {
            return Err(VadError::InvalidFrameSize);
        }
        self.vad
            .is_voice_segment(frame)
            .map_err(|_| VadError::InvalidFrameSize)
    }

    pub fn trim_silence(&mut self, pcm: &[i16]) -> Result<TrimResult, VadError> {
        if pcm.is_empty() {
            return Ok(TrimResult {
                trimmed: Vec::new(),
                raw_duration_secs: 0.0,
                trimmed_duration_secs: 0.0,
            });
        }

        let raw_duration_secs = pcm.len() as f32 / SAMPLE_RATE as f32;
        let mut speech_frame_indices = Vec::new();

        for (index, chunk) in pcm.chunks(FRAME_SAMPLES).enumerate() {
            if chunk.len() < FRAME_SAMPLES {
                break;
            }
            let speech = self.is_speech_frame(chunk)?;
            if speech {
                speech_frame_indices.push(index);
            }
        }

        let trimmed = contiguous_speech_span(pcm, &speech_frame_indices);

        Ok(TrimResult {
            trimmed_duration_secs: trimmed.len() as f32 / SAMPLE_RATE as f32,
            raw_duration_secs,
            trimmed,
        })
    }
}

/// Keep one continuous region around detected speech. Concatenating only the
/// positive VAD frames removes unvoiced consonants and destroys timing, which
/// is especially harmful for a single short word.
fn contiguous_speech_span(pcm: &[i16], speech_frames: &[usize]) -> Vec<i16> {
    let (Some(&first), Some(&last)) = (speech_frames.first(), speech_frames.last()) else {
        return pcm.to_vec();
    };
    let start = first.saturating_sub(PRE_ROLL_FRAMES) * FRAME_SAMPLES;
    let end = ((last + 1 + POST_ROLL_FRAMES) * FRAME_SAMPLES).min(pcm.len());
    pcm[start..end].to_vec()
}

#[derive(Debug, Clone)]
pub struct TrimResult {
    pub trimmed: Vec<i16>,
    pub raw_duration_secs: f32,
    pub trimmed_duration_secs: f32,
}

pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_empty() {
        let mut vad = VoiceActivityDetector::default_detector();
        let result = vad.trim_silence(&[]).unwrap();
        assert!(result.trimmed.is_empty());
    }

    #[test]
    fn trimming_preserves_contiguous_context_and_gaps() {
        let pcm: Vec<i16> = (0..30 * FRAME_SAMPLES).map(|i| i as i16).collect();
        let trimmed = contiguous_speech_span(&pcm, &[10, 12]);
        assert_eq!(trimmed.first(), pcm.get(5 * FRAME_SAMPLES));
        assert_eq!(trimmed.len(), 18 * FRAME_SAMPLES);
        assert!(trimmed.contains(&((11 * FRAME_SAMPLES) as i16)));
    }

    #[test]
    fn trailing_partial_frame_is_retained_inside_post_roll() {
        let pcm = vec![1_i16; 4 * FRAME_SAMPLES + 123];
        let trimmed = contiguous_speech_span(&pcm, &[3]);
        assert_eq!(trimmed.len(), pcm.len());
    }

    #[test]
    fn no_detected_speech_keeps_full_recording() {
        let pcm = vec![1_i16; 2 * FRAME_SAMPLES + 17];
        assert_eq!(contiguous_speech_span(&pcm, &[]), pcm);
    }

    #[test]
    fn incremental_vad_never_discards_an_unclassified_utterance() {
        let input = vec![0_i16; FRAME_SAMPLES * 2 + 17];
        let mut vad = IncrementalVoiceActivityDetector::default();
        let mut output = vad.push(&input).unwrap();
        output.extend(vad.finish());
        assert_eq!(output, input);
    }
}

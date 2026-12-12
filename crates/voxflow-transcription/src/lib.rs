use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionEngine {
    Apple,
    Whisper,
    #[serde(rename = "whisperkit")]
    WhisperKit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    AppleUnavailable,
    AppleError,
    EmptyResult,
    FinalizationTimeout,
    DroppedAudio,
    LowMeanConfidence,
    TooManyLowConfidenceWords,
    ForcedWhisper,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageTimings {
    pub capture_ms: u64,
    pub first_sample_ms: Option<u64>,
    pub first_signal_ms: Option<u64>,
    pub native_sample_rate: Option<u32>,
    pub vad_ms: u64,
    pub apple_finalize_ms: Option<u64>,
    pub whisper_greedy_ms: Option<u64>,
    pub whisper_beam_ms: Option<u64>,
    pub local_cleanup_ms: u64,
    pub cloud_cleanup_ms: Option<u64>,
    pub insertion_ms: u64,
    /// Breakdown of `insertion_ms`. Focus check: the Accessibility snapshot of
    /// the focused field, including the wait for the main thread.
    pub insert_focus_ms: Option<u64>,
    /// Clipboard write + Cmd+V dispatch, excluding the completion callback.
    pub insert_paste_ms: Option<u64>,
    /// Completion callback run after dispatch (state emit + overlay hide).
    pub insert_callback_ms: Option<u64>,
    pub total_after_key_up_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptionResult {
    pub text: String,
    pub engine: TranscriptionEngine,
    pub model: String,
    pub locale: String,
    pub confidence: Option<f32>,
    #[serde(default)]
    pub word_confidences: Vec<f32>,
    pub fallback_reason: Option<FallbackReason>,
    pub dropped_audio: bool,
    #[serde(default)]
    pub timings: StageTimings,
}

impl TranscriptionResult {
    pub fn requires_fallback(&self) -> Option<FallbackReason> {
        if self.text.trim().is_empty() {
            return Some(FallbackReason::EmptyResult);
        }
        if self.dropped_audio {
            return Some(FallbackReason::DroppedAudio);
        }
        if self.confidence.is_some_and(|value| value < 0.78) {
            return Some(FallbackReason::LowMeanConfidence);
        }
        let scored = self.word_confidences.len();
        if scored > 0 {
            let low = self
                .word_confidences
                .iter()
                .filter(|&&confidence| confidence < 0.55)
                .count();
            if low as f32 / scored as f32 > 0.20 {
                return Some(FallbackReason::TooManyLowConfidenceWords);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> TranscriptionResult {
        TranscriptionResult {
            text: "hello".into(),
            engine: TranscriptionEngine::Apple,
            model: "DictationTranscriber".into(),
            locale: "en-US".into(),
            confidence: Some(0.9),
            word_confidences: vec![0.9],
            fallback_reason: None,
            dropped_audio: false,
            timings: StageTimings::default(),
        }
    }

    #[test]
    fn applies_routing_thresholds() {
        let mut candidate = result();
        assert_eq!(candidate.requires_fallback(), None);
        candidate.confidence = Some(0.779);
        assert_eq!(
            candidate.requires_fallback(),
            Some(FallbackReason::LowMeanConfidence)
        );
        candidate.confidence = Some(0.9);
        candidate.word_confidences = vec![0.9, 0.9, 0.4, 0.4, 0.9];
        assert_eq!(
            candidate.requires_fallback(),
            Some(FallbackReason::TooManyLowConfidenceWords)
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("voxflow-benchmark requires macOS 26 or later");
}

#[cfg(target_os = "macos")]
mod macos {
    use anyhow::{Context, Result};
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use voxflow_apple_speech::AppleSpeechEngine;
    use voxflow_transcription::{FallbackReason, TranscriptionEngine, TranscriptionResult};
    use voxflow_whisper::WhisperEngine;

    #[derive(Deserialize)]
    struct Fixture {
        wav: PathBuf,
        reference: String,
        #[serde(default)]
        dictionary_terms: Vec<String>,
        #[serde(default)]
        noisy: bool,
        #[serde(default = "default_locale")]
        locale: String,
    }
    fn default_locale() -> String {
        "en-US".into()
    }

    #[derive(Serialize)]
    struct Report {
        fixtures: usize,
        model: String,
        wer: f32,
        dictionary_exact_accuracy: f32,
        fallback_rate: f32,
        clean_fallback_rate: f32,
        noisy_fallback_rate: f32,
        latency_p50_ms: u64,
        latency_p95_ms: u64,
    }

    pub async fn run() -> Result<()> {
        let args: Vec<String> = std::env::args().collect();
        let manifest = args
            .get(1)
            .context("usage: voxflow-benchmark FIXTURES.jsonl [--model MODEL]")?;
        let model = args
            .windows(2)
            .find(|pair| pair[0] == "--model")
            .map(|pair| pair[1].clone())
            .unwrap_or_else(|| "large-v3-turbo-q5_0".into());
        let fixtures = read_fixtures(Path::new(manifest))?;
        let whisper = WhisperEngine::new(&model);
        whisper.prewarm().await.context("prepare benchmark model")?;
        let mut edits = 0usize;
        let mut words = 0usize;
        let mut dictionary_hits = 0usize;
        let mut dictionary_total = 0usize;
        let mut fallbacks = 0usize;
        let mut clean_fallbacks = 0usize;
        let mut clean_total = 0usize;
        let mut noisy_fallbacks = 0usize;
        let mut noisy_total = 0usize;
        let mut latencies = Vec::new();
        for fixture in &fixtures {
            let pcm = read_wav(&fixture.wav)?;
            let started = Instant::now();
            let (result, fell_back) = automatic_transcribe(&whisper, fixture, &pcm).await?;
            latencies.push(started.elapsed().as_millis() as u64);
            let (distance, count) = word_error_counts(&fixture.reference, &result.text);
            edits += distance;
            words += count;
            fallbacks += usize::from(fell_back);
            if fixture.noisy {
                noisy_total += 1;
                noisy_fallbacks += usize::from(fell_back);
            } else {
                clean_total += 1;
                clean_fallbacks += usize::from(fell_back);
            }
            for term in &fixture.dictionary_terms {
                dictionary_total += 1;
                dictionary_hits += usize::from(result.text.contains(term));
            }
        }
        latencies.sort_unstable();
        let report = Report {
            fixtures: fixtures.len(),
            model,
            wer: ratio(edits, words),
            dictionary_exact_accuracy: ratio(dictionary_hits, dictionary_total),
            fallback_rate: ratio(fallbacks, fixtures.len()),
            clean_fallback_rate: ratio(clean_fallbacks, clean_total),
            noisy_fallback_rate: ratio(noisy_fallbacks, noisy_total),
            latency_p50_ms: percentile(&latencies, 0.50),
            latency_p95_ms: percentile(&latencies, 0.95),
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        Ok(())
    }

    async fn automatic_transcribe(
        whisper: &WhisperEngine,
        fixture: &Fixture,
        pcm: &[i16],
    ) -> Result<(TranscriptionResult, bool)> {
        let apple = AppleSpeechEngine::new(&fixture.locale, &fixture.dictionary_terms).ok();
        let mut apple_result = None;
        let mut reason = Some(FallbackReason::AppleUnavailable);
        if let Some(engine) = apple {
            if engine.start().is_ok() {
                for chunk in pcm.chunks(480) {
                    engine.push_pcm(chunk)?;
                }
                match tokio::time::timeout(Duration::from_millis(450), engine.finish()).await {
                    Ok(Ok(result)) => {
                        reason = result.requires_fallback();
                        apple_result = Some(result);
                    }
                    Ok(Err(_)) => reason = Some(FallbackReason::AppleError),
                    Err(_) => reason = Some(FallbackReason::FinalizationTimeout),
                }
            }
        }
        if reason.is_none() {
            return Ok((apple_result.expect("accepted Apple result"), false));
        }
        let output = whisper
            .transcribe_pcm_i16_detailed(pcm, 16_000, Some(&fixture.dictionary_terms.join(", ")))
            .await?;
        let valid = !output.text.is_empty() && output.mean_token_probability.unwrap_or(1.0) >= 0.55;
        if !valid
            && apple_result
                .as_ref()
                .is_some_and(|result| !result.text.is_empty())
        {
            return Ok((apple_result.unwrap(), true));
        }
        Ok((
            TranscriptionResult {
                text: output.text,
                engine: TranscriptionEngine::Whisper,
                model: whisper.model_id().into(),
                locale: "en".into(),
                confidence: output.mean_token_probability,
                word_confidences: vec![],
                fallback_reason: reason,
                dropped_audio: false,
                timings: Default::default(),
            },
            true,
        ))
    }

    fn read_fixtures(path: &Path) -> Result<Vec<Fixture>> {
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::read_to_string(path)?
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let mut fixture: Fixture = serde_json::from_str(line)?;
                if fixture.wav.is_relative() {
                    fixture.wav = base.join(&fixture.wav);
                }
                Ok(fixture)
            })
            .collect()
    }
    fn read_wav(path: &Path) -> Result<Vec<i16>> {
        let mut reader = hound::WavReader::open(path)?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.sample_rate == 16_000
                && spec.channels == 1
                && spec.sample_format == hound::SampleFormat::Int
                && spec.bits_per_sample == 16,
            "{} must be 16 kHz mono PCM16",
            path.display()
        );
        Ok(reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?)
    }
    fn words(text: &str) -> Vec<String> {
        text.split_whitespace()
            .map(|word| {
                word.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|word| !word.is_empty())
            .collect()
    }
    fn word_error_counts(reference: &str, hypothesis: &str) -> (usize, usize) {
        let a = words(reference);
        let b = words(hypothesis);
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, left) in a.iter().enumerate() {
            let mut next = vec![i + 1; b.len() + 1];
            for (j, right) in b.iter().enumerate() {
                next[j + 1] = (row[j + 1] + 1)
                    .min(next[j] + 1)
                    .min(row[j] + usize::from(left != right));
            }
            row = next;
        }
        (row[b.len()], a.len())
    }
    fn ratio(value: usize, total: usize) -> f32 {
        if total == 0 {
            0.0
        } else {
            value as f32 / total as f32
        }
    }
    fn percentile(values: &[u64], percentile: f32) -> u64 {
        if values.is_empty() {
            return 0;
        }
        values[((values.len() - 1) as f32 * percentile).ceil() as usize]
    }
}

#[cfg(target_os = "macos")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    macos::run().await
}

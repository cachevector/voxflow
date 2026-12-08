use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use voxflow_core::speech::{LocalSpeechSession, SpeechBackend, SpeechContext};
use voxflow_provider::{apply_dictionary, finalize_text};
use voxflow_whisper::WhisperEngine;

#[derive(Deserialize)]
struct Fixture {
    wav: PathBuf,
    reference: String,
    #[serde(default)]
    dictionary_terms: Vec<String>,
    #[serde(default)]
    noisy: bool,
    #[serde(default = "held_out")]
    split: String,
}
fn held_out() -> String {
    "heldout".into()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CorpusContext {
    locale: String,
    example_sentence: String,
    dictionary: Vec<voxflow_config::DictionaryEntry>,
}
#[derive(Serialize)]
struct Row {
    recording: String,
    audio_ms: u64,
    total_ms: u64,
    finalization_ms: u64,
    raw_edits: usize,
    final_edits: usize,
    reference_words: usize,
    noisy: bool,
    failed: bool,
    timings: voxflow_transcription::StageTimings,
}
#[derive(Serialize)]
struct Report {
    schema_version: u32,
    engine: SpeechBackend,
    model: String,
    mode: String,
    split: String,
    architecture: &'static str,
    os: String,
    chip: String,
    idle_ms: u64,
    fixtures: usize,
    failures: usize,
    raw_wer: f64,
    final_wer: f64,
    clean_wer: Option<f64>,
    noisy_wer: Option<f64>,
    dictionary_exact_accuracy: Option<f64>,
    finalization_p50_ms: Option<u64>,
    finalization_p95_ms: Option<u64>,
    rows: Vec<Row>,
}
fn argument(args: &[String], key: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == key)
        .map(|pair| pair[1].clone())
}
fn system_value(command: &str, args: &[&str]) -> String {
    std::process::Command::new(command)
        .args(args)
        .output()
        .ok()
        .filter(|v| v.status.success())
        .and_then(|v| String::from_utf8(v.stdout).ok())
        .unwrap_or_else(|| "unavailable".into())
        .trim()
        .to_string()
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let manifest = args.first().filter(|s| !s.starts_with('-')).context(
        "usage: voxflow-benchmark MANIFEST --engine apple|whisper|whisperkit [--mode file|stream] [--context CONTEXT.json] [--model MODEL] [--split heldout|tuning] [--idle-ms N] [--install-model]")?;
    let engine = match argument(&args, "--engine").as_deref() {
        Some("apple") => SpeechBackend::Apple,
        Some("whisper") => SpeechBackend::Whisper,
        Some("whisperkit") => SpeechBackend::WhisperKit,
        _ => bail!("Choose an explicit engine; comparisons must not silently fall back"),
    };
    let mode = argument(&args, "--mode").unwrap_or_else(|| "file".into());
    anyhow::ensure!(
        mode == "file" || mode == "stream",
        "mode must be file or stream"
    );
    let split = argument(&args, "--split").unwrap_or_else(held_out);
    let idle_ms: u64 = argument(&args, "--idle-ms")
        .unwrap_or_else(|| "0".into())
        .parse()?;
    let model = argument(&args, "--model").unwrap_or_else(|| {
        if engine == SpeechBackend::WhisperKit {
            "openai_whisper-large-v3-v20240930_turbo".into()
        } else {
            "large-v3-turbo-q5_0".into()
        }
    });
    let context: CorpusContext = match argument(&args, "--context") {
        Some(path) => serde_json::from_str(&std::fs::read_to_string(path)?)?,
        None => CorpusContext::default(),
    };
    let locale = if context.locale.is_empty() {
        "en-US"
    } else {
        &context.locale
    };
    let speech_context = SpeechContext {
        locale: locale.into(),
        prompt: context.example_sentence,
        vocabulary: context
            .dictionary
            .iter()
            .map(|e| e.replacement.clone().unwrap_or_else(|| e.term.clone()))
            .collect(),
        whisperkit_model: model.clone(),
    };
    let whisper = Arc::new(WhisperEngine::new(if engine == SpeechBackend::WhisperKit {
        "large-v3-turbo-q5_0"
    } else {
        &model
    }));
    let install = args.iter().any(|s| s == "--install-model");
    match engine {
        SpeechBackend::Whisper => {
            if install {
                voxflow_whisper::ensure_model_downloaded(&model).await?;
            }
            whisper.prewarm().await?;
        }
        SpeechBackend::Apple => {
            if install {
                voxflow_apple_speech::AppleSpeechEngine::prepare(locale, |_| {}).await?;
            }
        }
        SpeechBackend::WhisperKit => {
            #[cfg(all(feature = "whisperkit", target_os = "macos"))]
            voxflow_apple_speech::whisperkit::prepare(&model, install).await?;
            #[cfg(not(all(feature = "whisperkit", target_os = "macos")))]
            bail!("WhisperKit requires macOS and --features whisperkit");
        }
        SpeechBackend::Automatic => unreachable!(),
    }
    let fixtures = read_fixtures(Path::new(manifest))?
        .into_iter()
        .filter(|f| f.split == split)
        .collect::<Vec<_>>();
    anyhow::ensure!(!fixtures.is_empty(), "No recordings in the requested split");
    let mut rows = Vec::new();
    let (mut term_hits, mut term_total) = (0, 0);
    for fixture in fixtures {
        let pcm = read_wav(&fixture.wav)?;
        if idle_ms > 0 {
            tokio::time::sleep(Duration::from_millis(idle_ms)).await;
        }
        let started = Instant::now();
        let session = LocalSpeechSession::start(engine, speech_context.clone(), whisper.clone())?;
        let feed_started = tokio::time::Instant::now();
        let mut fed = 0;
        for chunk in pcm.chunks(480) {
            fed += chunk.len();
            if mode == "stream" {
                tokio::time::sleep_until(
                    feed_started + Duration::from_secs_f64(fed as f64 / 16_000.0),
                )
                .await;
            }
            session.push_audio(chunk)?;
        }
        let finalizing = Instant::now();
        let outcome = session.finish(&pcm).await;
        let finalization_ms = finalizing.elapsed().as_millis() as u64;
        let total_ms = started.elapsed().as_millis() as u64;
        session.cancel();
        let failed = outcome.is_err();
        let (raw, timings) = outcome.map(|v| (v.text, v.timings)).unwrap_or_default();
        let final_text = finalize_text(
            &apply_dictionary(&raw, &context.dictionary),
            voxflow_config::OutputMode::Balanced,
        );
        let (raw_edits, reference_words) = word_error_counts(&fixture.reference, &raw);
        let (final_edits, _) = word_error_counts(&fixture.reference, &final_text);
        for term in &fixture.dictionary_terms {
            term_total += 1;
            term_hits += usize::from(contains_term(&final_text, term));
        }
        rows.push(Row {
            recording: fixture
                .wav
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            audio_ms: pcm.len() as u64 * 1000 / 16_000,
            total_ms,
            finalization_ms,
            raw_edits,
            final_edits,
            reference_words,
            noisy: fixture.noisy,
            failed,
            timings,
        });
    }
    let score = |filter: Option<bool>| {
        let subset = rows
            .iter()
            .filter(|row| filter.is_none_or(|noisy| row.noisy == noisy))
            .collect::<Vec<_>>();
        ratio(
            subset.iter().map(|r| r.final_edits).sum(),
            subset.iter().map(|r| r.reference_words).sum(),
        )
    };
    let mut latencies = rows
        .iter()
        .filter(|r| !r.failed)
        .map(|r| r.finalization_ms)
        .collect::<Vec<_>>();
    latencies.sort_unstable();
    let report = Report {
        schema_version: 1,
        engine,
        model,
        mode,
        split,
        architecture: std::env::consts::ARCH,
        os: system_value("sw_vers", &["-productVersion"]),
        chip: system_value("sysctl", &["-n", "machdep.cpu.brand_string"]),
        idle_ms,
        fixtures: rows.len(),
        failures: rows.iter().filter(|r| r.failed).count(),
        raw_wer: ratio(
            rows.iter().map(|r| r.raw_edits).sum(),
            rows.iter().map(|r| r.reference_words).sum(),
        )
        .unwrap_or(0.0),
        final_wer: score(None).unwrap_or(0.0),
        clean_wer: score(Some(false)),
        noisy_wer: score(Some(true)),
        dictionary_exact_accuracy: ratio(term_hits, term_total),
        finalization_p50_ms: percentile(&latencies, 0.5),
        finalization_p95_ms: percentile(&latencies, 0.95),
        rows,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    anyhow::ensure!(
        report.failures == 0,
        "{} recordings failed recognition; see report",
        report.failures
    );
    Ok(())
}
fn read_fixtures(path: &Path) -> Result<Vec<Fixture>> {
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut fixture: Fixture = serde_json::from_str(line)?;
            if fixture.wav.is_relative() {
                fixture.wav = base.join(fixture.wav);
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
        "Input must be 16 kHz mono PCM16"
    );
    let samples = reader
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    anyhow::ensure!(
        !samples.is_empty() && samples.len() <= 120 * 16_000,
        "Recording must contain 1–1920000 samples"
    );
    Ok(samples)
}
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}
fn contains_term(text: &str, term: &str) -> bool {
    let Some(start) = text.find(term) else {
        return false;
    };
    !text[..start]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
        && !text[start + term.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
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
fn ratio(value: usize, total: usize) -> Option<f64> {
    (total > 0).then(|| value as f64 / total as f64)
}
fn percentile(values: &[u64], fraction: f64) -> Option<u64> {
    (!values.is_empty()).then(|| values[((values.len() - 1) as f64 * fraction).ceil() as usize])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoring_counts_insertions_deletions_and_substitutions() {
        assert_eq!(
            word_error_counts("do not deploy 42", "do deploy 43 now"),
            (3, 4)
        );
        assert_eq!(word_error_counts("Hello world.", "hello world"), (0, 2));
        assert_eq!(ratio(0, 0), None);
        assert_eq!(percentile(&[], 0.95), None);
        assert!(!contains_term("rapid", "api"));
        assert!(contains_term("Ship VoxFlow.", "VoxFlow"));
    }
}

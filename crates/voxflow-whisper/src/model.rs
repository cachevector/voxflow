use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use voxflow_config::data_dir;

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("model installation cancelled; partial download retained")]
    Cancelled,
    #[error("no app data directory")]
    NoDataDir,
    #[error("download failed: {0}")]
    Download(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("model verification failed: {0}")]
    Verification(String),
}

const HF_BASE: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1";
pub const TURBO_MODEL_ID: &str = "large-v3-turbo-q5_0";
pub const TURBO_MODEL_BYTES: u64 = 574_041_195;
pub const TURBO_MODEL_SHA256: &str =
    "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2";

pub type DownloadProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

pub fn default_model_filename(model_id: &str) -> String {
    format!("ggml-{model_id}.bin")
}

pub fn model_path_for_id(model_id: &str) -> Result<PathBuf, ModelError> {
    if model_id.is_empty()
        || !model_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || model_id.contains("..")
    {
        return Err(ModelError::Verification("invalid model identifier".into()));
    }
    let data = data_dir().ok_or(ModelError::NoDataDir)?;
    Ok(data.join("models").join(default_model_filename(model_id)))
}

pub fn model_download_url(model_id: &str) -> String {
    format!("{HF_BASE}/{}", default_model_filename(model_id))
}

pub async fn ensure_model_downloaded(model_id: &str) -> Result<PathBuf, ModelError> {
    ensure_model_downloaded_with_progress(model_id, None).await
}

pub async fn ensure_model_downloaded_with_progress(
    model_id: &str,
    progress: Option<DownloadProgress>,
) -> Result<PathBuf, ModelError> {
    ensure_model_downloaded_controlled(model_id, progress, None).await
}

pub async fn ensure_model_downloaded_controlled(
    model_id: &str,
    progress: Option<DownloadProgress>,
    cancelled: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> Result<PathBuf, ModelError> {
    let path = model_path_for_id(model_id)?;
    if path.exists() {
        if verify_model(&path, model_id).await.is_err() {
            // Explicit repair preserves the damaged artifact before replacing it.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            tokio::fs::rename(&path, path.with_extension(format!("bin.corrupt-{stamp}"))).await?;
        } else {
            if let Some(report) = &progress {
                let size = tokio::fs::metadata(&path).await?.len();
                report(size, size);
            }
            return Ok(path);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let part_path = path.with_extension("bin.part");
    let mut resume_at = tokio::fs::metadata(&part_path)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if model_id == TURBO_MODEL_ID && resume_at == TURBO_MODEL_BYTES {
        if verify_model(&part_path, model_id).await.is_ok() {
            tokio::fs::rename(&part_path, &path).await?;
            return Ok(path);
        }
        let _ = tokio::fs::remove_file(&part_path).await;
        resume_at = 0;
    } else if model_id == TURBO_MODEL_ID && resume_at > TURBO_MODEL_BYTES {
        let _ = tokio::fs::remove_file(&part_path).await;
        resume_at = 0;
    }
    let url = model_download_url(model_id);
    tracing::info!(%url, "downloading whisper model (this may take a few minutes)");
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(1800))
        .build()
        .map_err(|e| ModelError::Download(e.to_string()))?;
    let mut request = client.get(&url);
    if resume_at > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={resume_at}-"));
    }
    let response = tokio::select! {
        response = request.send() => response.map_err(|e| ModelError::Download(e.to_string()))?,
        _ = wait_for_cancel(&cancelled) => return Err(ModelError::Cancelled),
    };
    if !response.status().is_success() {
        return Err(ModelError::Download(format!(
            "HTTP {} for {url}",
            response.status()
        )));
    }
    let resumed = resume_at > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    if resumed {
        let range = response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default();
        if !range.starts_with(&format!("bytes {resume_at}-")) {
            return Err(ModelError::Download(
                "server returned an invalid resume range".into(),
            ));
        }
    }
    let start = if resumed { resume_at } else { 0 };
    let response_bytes = response.content_length().unwrap_or(0);
    let total = if model_id == TURBO_MODEL_ID {
        TURBO_MODEL_BYTES
    } else {
        start.saturating_add(response_bytes)
    };
    let mut options = tokio::fs::OpenOptions::new();
    options.create(true).write(true);
    if resumed {
        options.append(true);
    } else {
        options.truncate(true);
    }
    let mut file = options.open(&part_path).await?;
    let mut downloaded = start;
    if let Some(report) = &progress {
        report(downloaded, total);
    }
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::select! {
            next = stream.next() => next,
            _ = wait_for_cancel(&cancelled) => return Err(ModelError::Cancelled),
        };
        let Some(chunk) = next else { break };
        let chunk = chunk.map_err(|e| ModelError::Download(e.to_string()))?;
        file.write_all(&chunk).await?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if let Some(report) = &progress {
            report(downloaded, total);
        }
    }
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if let Err(error) = verify_model(&part_path, model_id).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(error);
    }
    tokio::fs::rename(&part_path, &path).await?;
    tracing::info!(path = ?path, "whisper model ready");
    Ok(path)
}

pub(crate) async fn wait_for_cancel(cancelled: &Option<Arc<std::sync::atomic::AtomicBool>>) {
    loop {
        if cancelled
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

pub(crate) async fn verify_model(path: &Path, model_id: &str) -> Result<(), ModelError> {
    let (expected_bytes, expected_hash) = match model_id {
        TURBO_MODEL_ID => (TURBO_MODEL_BYTES, TURBO_MODEL_SHA256),
        "base.en" => (
            147_964_211,
            "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
        ),
        "small.en" => (
            487_614_201,
            "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
        ),
        _ => return Err(ModelError::Verification("unregistered model".into())),
    };
    let metadata = tokio::fs::metadata(path).await?;
    if metadata.len() != expected_bytes {
        return Err(ModelError::Verification(format!(
            "expected {expected_bytes} bytes, found {}",
            metadata.len()
        )));
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected_hash {
        return Err(ModelError::Verification(format!(
            "SHA-256 mismatch (expected {expected_hash}, found {actual})"
        )));
    }
    Ok(())
}

pub fn model_exists(model_id: &str) -> bool {
    model_path_for_id(model_id)
        .map(|p| p.exists())
        .unwrap_or(false)
}

#[allow(dead_code)]
pub fn models_dir() -> Option<PathBuf> {
    data_dir().map(|d| d.join("models"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filename_small_en() {
        assert_eq!(default_model_filename("small.en"), "ggml-small.en.bin");
    }
}

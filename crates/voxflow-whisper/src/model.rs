use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use voxflow_config::data_dir;

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("no app data directory")]
    NoDataDir,
    #[error("download failed: {0}")]
    Download(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("model verification failed: {0}")]
    Verification(String),
}

const HF_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
pub const TURBO_MODEL_ID: &str = "large-v3-turbo-q5_0";
pub const TURBO_MODEL_BYTES: u64 = 574_041_195;
pub const TURBO_MODEL_SHA256: &str =
    "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2";

pub type DownloadProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

pub fn default_model_filename(model_id: &str) -> String {
    format!("ggml-{model_id}.bin")
}

pub fn model_path_for_id(model_id: &str) -> Result<PathBuf, ModelError> {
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
    let path = model_path_for_id(model_id)?;
    if path.exists() {
        if let Err(error) = verify_model(&path, model_id).await {
            tokio::fs::remove_file(&path).await?;
            return Err(error);
        }
        if let Some(report) = &progress {
            let size = tokio::fs::metadata(&path).await?.len();
            report(size, size);
        }
        return Ok(path);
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
    let client = reqwest::Client::new();
    let mut request = client.get(&url);
    if resume_at > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={resume_at}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|e| ModelError::Download(e.to_string()))?;
    if !response.status().is_success() {
        return Err(ModelError::Download(format!(
            "HTTP {} for {url}",
            response.status()
        )));
    }
    let resumed = resume_at > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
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
    while let Some(chunk) = stream.next().await {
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

async fn verify_model(path: &Path, model_id: &str) -> Result<(), ModelError> {
    if model_id != TURBO_MODEL_ID {
        return Ok(());
    }
    let metadata = tokio::fs::metadata(path).await?;
    if metadata.len() != TURBO_MODEL_BYTES {
        return Err(ModelError::Verification(format!(
            "expected {TURBO_MODEL_BYTES} bytes, found {}",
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
    if actual != TURBO_MODEL_SHA256 {
        return Err(ModelError::Verification(format!(
            "SHA-256 mismatch (expected {TURBO_MODEL_SHA256}, found {actual})"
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

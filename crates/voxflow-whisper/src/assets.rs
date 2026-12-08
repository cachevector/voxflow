//! Explicit installation and offline verification of pinned Core ML/tokenizer artifacts.
use crate::model::{DownloadProgress, ModelError};
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Deserialize)]
struct Asset {
    path: String,
    bytes: u64,
    sha256: String,
    url: String,
}
#[derive(Deserialize)]
struct Registry {
    models: HashMap<String, Vec<Asset>>,
}
fn path_for(base: &Path, relative: &str) -> Result<PathBuf, ModelError> {
    let path = Path::new(relative);
    if relative.is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(ModelError::Verification("invalid artifact path".into()));
    }
    Ok(base.join(path))
}
async fn verified(path: &Path, asset: &Asset) -> Result<bool, ModelError> {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return Ok(false);
    };
    if metadata.len() != asset.bytes {
        return Ok(false);
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()) == asset.sha256)
}

pub async fn prepare_whisperkit_assets(
    model: &str,
    install: bool,
    cancelled: Option<Arc<AtomicBool>>,
    progress: Option<DownloadProgress>,
) -> Result<(), ModelError> {
    let registry: Registry = serde_json::from_str(include_str!("../../../models/whisperkit.json"))
        .map_err(|e| ModelError::Verification(e.to_string()))?;
    let assets = registry
        .models
        .get(model)
        .ok_or_else(|| ModelError::Verification("unregistered Core ML model".into()))?;
    let base = voxflow_config::data_dir()
        .ok_or(ModelError::NoDataDir)?
        .join("whisperkit");
    let total = assets.iter().map(|asset| asset.bytes).sum();
    let mut completed = 0;
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(1800))
        .build()
        .map_err(|e| ModelError::Download(e.to_string()))?;
    for asset in assets {
        let path = path_for(&base, &asset.path)?;
        if verified(&path, asset).await? {
            completed += asset.bytes;
            if let Some(report) = &progress {
                report(completed, total);
            }
            continue;
        }
        if !install {
            return Err(ModelError::Verification(
                "Prepare the verified Core ML model and tokenizer in Settings before use".into(),
            ));
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if path.exists() {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            tokio::fs::rename(&path, path.with_extension(format!("corrupt-{stamp}"))).await?;
        }
        let part = path.with_extension(format!(
            "{}.part",
            path.extension().unwrap_or_default().to_string_lossy()
        ));
        let mut resume = tokio::fs::metadata(&part)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if resume >= asset.bytes {
            if verified(&part, asset).await? {
                tokio::fs::rename(&part, &path).await?;
                completed += asset.bytes;
                continue;
            }
            tokio::fs::remove_file(&part).await?;
            resume = 0;
        }
        let mut request = client.get(&asset.url);
        if resume > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={resume}-"));
        }
        let response = tokio::select! {
            response = request.send() => response.map_err(|e| ModelError::Download(e.to_string()))?,
            _ = crate::model::wait_for_cancel(&cancelled) => return Err(ModelError::Cancelled),
        };
        if !response.status().is_success() {
            return Err(ModelError::Download(format!(
                "Artifact server returned {}",
                response.status()
            )));
        }
        let append = resume > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if append {
            let range = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if !range.starts_with(&format!("bytes {resume}-")) {
                return Err(ModelError::Download("invalid artifact resume range".into()));
            }
        } else {
            resume = 0;
        }
        let mut options = tokio::fs::OpenOptions::new();
        options
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append);
        let mut file = options.open(&part).await?;
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                next = stream.next() => next,
                _ = crate::model::wait_for_cancel(&cancelled) => return Err(ModelError::Cancelled),
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| ModelError::Download(e.to_string()))?;
            file.write_all(&chunk).await?;
            resume += chunk.len() as u64;
            if resume > asset.bytes {
                return Err(ModelError::Verification(
                    "artifact exceeds registered size".into(),
                ));
            }
            if let Some(report) = &progress {
                report(completed + resume, total);
            }
        }
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        if !verified(&part, asset).await? {
            return Err(ModelError::Verification(
                "artifact checksum mismatch".into(),
            ));
        }
        tokio::fs::rename(&part, &path).await?;
        completed += asset.bytes;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_covers_all_models_with_immutable_verified_assets() {
        let registry: Registry =
            serde_json::from_str(include_str!("../../../models/whisperkit.json")).unwrap();
        assert_eq!(registry.models.len(), 3);
        for assets in registry.models.values() {
            assert!(assets.iter().any(|a| a.path.ends_with("tokenizer.json")));
            for asset in assets {
                assert_eq!(asset.sha256.len(), 64);
                assert!(asset.bytes > 0);
                let revision = asset
                    .url
                    .split("/resolve/")
                    .nth(1)
                    .unwrap()
                    .split('/')
                    .next()
                    .unwrap();
                assert_eq!(revision.len(), 40);
                assert!(path_for(Path::new("/tmp/models"), &asset.path).is_ok());
            }
        }
        assert!(path_for(Path::new("/tmp/models"), "../escape").is_err());
        assert!(path_for(Path::new("/tmp/models"), "/escape").is_err());
    }
}

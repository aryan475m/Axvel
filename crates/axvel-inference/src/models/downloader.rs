//! Resumable multi-range Hugging Face downloader with SHA-256 verification and atomic rename.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use crate::models::error::ModelError;

/// Progress notification emitted while downloading model weights or runtime archives.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadProgress {
    /// Total bytes written so far.
    pub bytes_done: u64,
    /// Total content length in bytes, if known.
    pub total_bytes: Option<u64>,
    /// Current effective throughput in bytes/sec.
    pub bytes_per_sec: f64,
}

/// Parameters for [`download_with_resume`].
pub struct DownloadRequest {
    /// Source HTTP/HTTPS URL (e.g. Hugging Face `resolve/main/...`).
    pub url: String,
    /// Final destination file path.
    pub dest_path: PathBuf,
    /// Expected lowercase hex SHA-256 digest (mandatory for integrity).
    pub expected_sha256: String,
    /// Number of parallel range chunks (defaults to 4).
    pub chunks: usize,
    /// Optional channel for throttled progress updates.
    pub progress_tx: Option<mpsc::Sender<DownloadProgress>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChunkState {
    start: u64,
    end: u64, // inclusive
    done: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DownloadState {
    url: String,
    total_bytes: u64,
    expected_sha256: String,
    chunks: Vec<ChunkState>,
}

/// Download `req.url` to `req.dest_path` using parallel HTTP `Range` chunks, `.part` + `.part.json`
/// resume metadata, full SHA-256 verification, and atomic rename.
pub async fn download_with_resume(
    client: &reqwest::Client,
    req: DownloadRequest,
    cancel: CancellationToken,
) -> Result<PathBuf, ModelError> {
    if cancel.is_cancelled() {
        return Err(ModelError::Cancelled);
    }

    if let Some(parent) = req.dest_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let expected_sha = req.expected_sha256.trim().to_ascii_lowercase();
    if req.dest_path.exists() {
        let existing_sha = compute_file_sha256(&req.dest_path).await?;
        if existing_sha == expected_sha {
            return Ok(req.dest_path);
        }
    }

    let part_path = part_file_path(&req.dest_path);
    let state_path = state_file_path(&req.dest_path);

    let (total_opt, supports_ranges) = probe_remote(client, &req.url).await?;
    let chunk_count = req.chunks.max(1);

    let mut state = load_or_init_state(
        &state_path,
        &part_path,
        &req.url,
        &expected_sha,
        total_opt,
        supports_ranges,
        chunk_count,
    )
    .await?;

    if !supports_ranges || state.is_none() {
        // Single-stream fallback when Content-Length or Accept-Ranges is unavailable.
        download_single_stream(
            client,
            &req.url,
            &part_path,
            total_opt,
            req.progress_tx.as_ref(),
            &cancel,
        )
        .await?;
    } else if let Some(ref mut st) = state {
        // Pre-allocate `.part` file to `total_bytes`.
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&part_path)
            .await?;
        file.set_len(st.total_bytes).await?;
        drop(file);

        save_state(&state_path, st).await?;
        download_ranged_chunks(
            client,
            &part_path,
            &state_path,
            st,
            req.progress_tx.as_ref(),
            &cancel,
        )
        .await?;
    }

    let actual_sha = compute_file_sha256(&part_path).await?;
    if actual_sha != expected_sha {
        let _ = tokio::fs::remove_file(&part_path).await;
        let _ = tokio::fs::remove_file(&state_path).await;
        return Err(ModelError::Sha256Mismatch {
            expected: expected_sha,
            actual: actual_sha,
        });
    }

    // Atomic promotion once SHA-256 passes.
    #[cfg(windows)]
    if req.dest_path.exists() {
        tokio::fs::remove_file(&req.dest_path).await?;
    }
    tokio::fs::rename(&part_path, &req.dest_path).await?;
    let _ = tokio::fs::remove_file(&state_path).await;

    Ok(req.dest_path)
}

async fn probe_remote(
    client: &reqwest::Client,
    url: &str,
) -> Result<(Option<u64>, bool), ModelError> {
    let head = client.head(url).send().await?;
    if !head.status().is_success() {
        return Err(ModelError::Server {
            status: head.status().as_u16(),
            message: format!("HEAD {url} failed"),
        });
    }

    let total = head
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    let accept_ranges = head
        .headers()
        .get(reqwest::header::ACCEPT_RANGES)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));

    Ok((total, accept_ranges && total.is_some_and(|t| t > 0)))
}

async fn load_or_init_state(
    state_path: &Path,
    part_path: &Path,
    url: &str,
    expected_sha: &str,
    total_opt: Option<u64>,
    supports_ranges: bool,
    chunk_count: usize,
) -> Result<Option<DownloadState>, ModelError> {
    if !supports_ranges {
        return Ok(None);
    }
    let Some(total_bytes) = total_opt else {
        return Ok(None);
    };

    if state_path.exists()
        && part_path.exists()
        && let Ok(raw) = tokio::fs::read_to_string(state_path).await
        && let Ok(saved) = serde_json::from_str::<DownloadState>(&raw)
        && saved.url == url
        && saved.total_bytes == total_bytes
        && saved.expected_sha256 == expected_sha
    {
        return Ok(Some(saved));
    }

    let chunks = build_chunk_plan(total_bytes, chunk_count);
    Ok(Some(DownloadState {
        url: url.to_owned(),
        total_bytes,
        expected_sha256: expected_sha.to_owned(),
        chunks,
    }))
}

fn build_chunk_plan(total_bytes: u64, chunk_count: usize) -> Vec<ChunkState> {
    let n = u64::try_from(chunk_count.max(1))
        .unwrap_or(1)
        .min(total_bytes.max(1));
    let base = total_bytes / n;
    let rem = total_bytes % n;

    let mut chunks = Vec::with_capacity(usize::try_from(n).unwrap_or(1));
    let mut cursor = 0_u64;
    for i in 0..n {
        let len = base + u64::from(i < rem);
        if len == 0 {
            continue;
        }
        let end = cursor + len - 1;
        chunks.push(ChunkState {
            start: cursor,
            end,
            done: 0,
        });
        cursor = end + 1;
    }
    chunks
}

async fn download_ranged_chunks(
    client: &reqwest::Client,
    part_path: &Path,
    state_path: &Path,
    state: &mut DownloadState,
    progress_tx: Option<&mpsc::Sender<DownloadProgress>>,
    cancel: &CancellationToken,
) -> Result<(), ModelError> {
    let initial_done: u64 = state.chunks.iter().map(|c| c.done).sum();
    let total_bytes = state.total_bytes;
    let done_counter = Arc::new(AtomicU64::new(initial_done));
    let shared_state = Arc::new(Mutex::new(state.clone()));
    let start_time = Instant::now();
    let last_emit = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));

    let mut handles = Vec::new();
    for (idx, chunk) in state.chunks.iter().enumerate() {
        let chunk_len = (chunk.end - chunk.start) + 1;
        if chunk.done >= chunk_len {
            continue;
        }

        let client = client.clone();
        let url = state.url.clone();
        let part_path = part_path.to_path_buf();
        let state_path = state_path.to_path_buf();
        let shared_state = Arc::clone(&shared_state);
        let done_counter = Arc::clone(&done_counter);
        let cancel = cancel.clone();
        let progress_tx = progress_tx.cloned();
        let last_emit = Arc::clone(&last_emit);
        let range_start = chunk.start + chunk.done;
        let range_end = chunk.end;

        handles.push(tokio::spawn(async move {
            let resp = tokio::select! {
                () = cancel.cancelled() => return Err(ModelError::Cancelled),
                res = client
                    .get(&url)
                    .header(reqwest::header::RANGE, format!("bytes={range_start}-{range_end}"))
                    .send() => res?,
            };
            if !resp.status().is_success() {
                return Err(ModelError::Server {
                    status: resp.status().as_u16(),
                    message: format!("range chunk {range_start}-{range_end} failed"),
                });
            }

            let mut file = OpenOptions::new().write(true).open(&part_path).await?;
            file.seek(SeekFrom::Start(range_start)).await?;

            let mut resp = resp;
            let mut written_in_chunk = 0_u64;
            loop {
                let next = tokio::select! {
                    () = cancel.cancelled() => {
                        let _ = file.flush().await;
                        persist_chunk_progress(&shared_state, &state_path, idx, written_in_chunk).await;
                        return Err(ModelError::Cancelled);
                    }
                    chunk_res = resp.chunk() => chunk_res?,
                };
                let Some(bytes) = next else {
                    break;
                };
                file.write_all(&bytes).await?;
                let delta = u64::try_from(bytes.len()).unwrap_or(0);
                written_in_chunk += delta;
                let total_done = done_counter.fetch_add(delta, Ordering::Relaxed) + delta;

                if let Some(tx) = &progress_tx {
                    let should_emit = {
                        let mut guard = last_emit.lock().await;
                        if guard.elapsed() >= Duration::from_millis(50) || total_done >= total_bytes {
                            *guard = Instant::now();
                            true
                        } else {
                            false
                        }
                    };
                    if should_emit {
                        let elapsed = start_time.elapsed().as_secs_f64().max(0.001);
                        let _ = tx
                            .try_send(DownloadProgress {
                                bytes_done: total_done,
                                total_bytes: Some(total_bytes),
                                bytes_per_sec: (total_done as f64) / elapsed,
                            });
                    }
                }
            }

            file.flush().await?;
            persist_chunk_progress(&shared_state, &state_path, idx, written_in_chunk).await;
            Ok(())
        }));
    }

    for handle in handles {
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err),
            Err(join_err) => {
                return Err(ModelError::Io(std::io::Error::other(join_err.to_string())));
            }
        }
    }

    if let Some(tx) = progress_tx {
        let total_done = done_counter.load(Ordering::Relaxed);
        let elapsed = start_time.elapsed().as_secs_f64().max(0.001);
        let _ = tx
            .send(DownloadProgress {
                bytes_done: total_done,
                total_bytes: Some(total_bytes),
                bytes_per_sec: (total_done as f64) / elapsed,
            })
            .await;
    }

    Ok(())
}

async fn persist_chunk_progress(
    shared_state: &Arc<Mutex<DownloadState>>,
    state_path: &Path,
    idx: usize,
    written_delta: u64,
) {
    let mut guard = shared_state.lock().await;
    if let Some(chunk) = guard.chunks.get_mut(idx) {
        chunk.done = chunk.done.saturating_add(written_delta);
    }
    let _ = save_state(state_path, &guard).await;
}

async fn download_single_stream(
    client: &reqwest::Client,
    url: &str,
    part_path: &Path,
    total_bytes: Option<u64>,
    progress_tx: Option<&mpsc::Sender<DownloadProgress>>,
    cancel: &CancellationToken,
) -> Result<(), ModelError> {
    let mut resp = tokio::select! {
        () = cancel.cancelled() => return Err(ModelError::Cancelled),
        res = client.get(url).send() => res?,
    };
    if !resp.status().is_success() {
        return Err(ModelError::Server {
            status: resp.status().as_u16(),
            message: format!("GET {url} failed"),
        });
    }

    let mut file = File::create(part_path).await?;
    let mut done = 0_u64;
    let start_time = Instant::now();

    loop {
        let next = tokio::select! {
            () = cancel.cancelled() => return Err(ModelError::Cancelled),
            chunk_res = resp.chunk() => chunk_res?,
        };
        let Some(bytes) = next else {
            break;
        };
        file.write_all(&bytes).await?;
        done += u64::try_from(bytes.len()).unwrap_or(0);
        if let Some(tx) = progress_tx {
            let elapsed = start_time.elapsed().as_secs_f64().max(0.001);
            let _ = tx.try_send(DownloadProgress {
                bytes_done: done,
                total_bytes,
                bytes_per_sec: (done as f64) / elapsed,
            });
        }
    }
    file.flush().await?;
    Ok(())
}

async fn save_state(state_path: &Path, state: &DownloadState) -> Result<(), ModelError> {
    let json = serde_json::to_vec_pretty(state)?;
    tokio::fs::write(state_path, json).await?;
    Ok(())
}

/// Compute the lowercase hex SHA-256 digest of a file on disk.
pub async fn compute_file_sha256(path: &Path) -> Result<String, ModelError> {
    let mut file = File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

fn part_file_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn state_file_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part.json");
    PathBuf::from(os)
}

/// Resolve the expected 64-character lowercase SHA-256 hex digest for a Hugging Face LFS file
/// via `/api/models/{repo}/paths-info/main` (falling back to `HEAD` `x-linked-etag` / `etag`).
pub async fn resolve_hf_lfs_sha256(
    client: &reqwest::Client,
    repo: &str,
    file: &str,
) -> Result<String, ModelError> {
    let clean_repo = repo.trim().trim_matches('/');
    let clean_file = file.trim().trim_start_matches('/');
    let info_url = format!("https://huggingface.co/api/models/{clean_repo}/paths-info/main");

    if let Ok(resp) = client
        .post(&info_url)
        .json(&serde_json::json!({ "paths": [clean_file] }))
        .send()
        .await
        && resp.status().is_success()
        && let Ok(val) = resp.json::<serde_json::Value>().await
        && let Some(items) = val.as_array()
    {
        for item in items {
            if let Some(oid) = item
                .get("lfs")
                .and_then(|l| l.get("oid"))
                .and_then(|v| v.as_str())
                && is_sha256_hex(oid)
            {
                return Ok(oid.to_ascii_lowercase());
            }
        }
    }

    let resolve_url = format!("https://huggingface.co/{clean_repo}/resolve/main/{clean_file}");
    let head = client.head(&resolve_url).send().await?;
    if !head.status().is_success() {
        return Err(ModelError::Server {
            status: head.status().as_u16(),
            message: format!("failed to resolve HF LFS SHA-256 for {clean_repo}/{clean_file}"),
        });
    }

    for hdr in ["x-linked-etag", "etag"] {
        if let Some(val) = head.headers().get(hdr).and_then(|v| v.to_str().ok()) {
            let stripped = val.trim().trim_matches('"').trim_start_matches("W/\"");
            if is_sha256_hex(stripped) {
                return Ok(stripped.to_ascii_lowercase());
            }
        }
    }

    Err(ModelError::Server {
        status: 422,
        message: format!("no SHA-256 LFS digest advertised for {clean_repo}/{clean_file}"),
    })
}

fn is_sha256_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

//! Local model inspection (GGUF), KV/RAM fit scoring, and resumable downloading.

pub mod downloader;
pub mod error;
pub mod fit;
pub mod gguf;

pub use downloader::{
    DownloadProgress, DownloadRequest, compute_file_sha256, download_with_resume,
    resolve_hf_lfs_sha256,
};
pub use error::ModelError;
pub use fit::{
    DEFAULT_OVERHEAD_BYTES, FitScore, FitVerdict, MemoryEstimate, ModelCandidate, ModelRole,
    estimate_kv_bytes, estimate_memory_need, kv_bytes_per_element, rank_candidates,
    score_model_fit,
};
pub use gguf::{
    GgufMetadata, fetch_remote_gguf_header, gguf_quant_label, parse_gguf_file_header,
    parse_gguf_header,
};

//! Native pure-Rust GGUF v2/v3 header parser & HTTP Range header fetcher.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::models::error::ModelError;

const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const MAX_ARRAY_SKIP: usize = 512_000;
const MAX_STRING_BYTES: usize = 1024 * 1024;
const MAX_LOCAL_HEADER_BYTES: u64 = 16 * 1024 * 1024;

/// Parsed architectural metadata extracted from a GGUF v2/v3 header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GgufMetadata {
    /// GGUF format version (`2` or `3`).
    pub version: u32,
    /// Number of tensors declared in the header.
    pub tensor_count: u64,
    /// Architecture string (`general.architecture`, e.g. `"llama"`, `"qwen2"`).
    pub architecture: String,
    /// Optional model name (`general.name`).
    pub name: Option<String>,
    /// GGUF quantization `general.file_type` enum value if present.
    pub file_type: Option<u32>,
    /// Transformer layer count (`<arch>.block_count`).
    pub block_count: Option<u32>,
    /// Attention query head count (`<arch>.attention.head_count`).
    pub head_count: Option<u32>,
    /// Key-value head count (`<arch>.attention.head_count_kv`, defaults to `head_count`).
    pub head_count_kv: Option<u32>,
    /// Embedding dimension (`<arch>.embedding_length`).
    pub embedding_length: Option<u32>,
    /// Explicit key length (`<arch>.attention.key_length`) or `embedding_length / head_count`.
    pub head_dim: Option<u32>,
    /// Maximum trained context length (`<arch>.context_length`).
    pub context_length: Option<u32>,
}

#[derive(Debug, Clone)]
enum GgufValue {
    UInt(u64),
    Int(i64),
    String(String),
    Other,
}

/// Parse a GGUF v2/v3 header from a byte slice (typically the first ~4 MiB via HTTP Range).
pub fn parse_gguf_header(bytes: &[u8]) -> Result<GgufMetadata, ModelError> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_bytes(4)?;
    if magic != GGUF_MAGIC {
        return Err(ModelError::InvalidGguf("missing GGUF magic".into()));
    }

    let version = cur.read_u32()?;
    if version != 2 && version != 3 {
        return Err(ModelError::InvalidGguf(format!(
            "unsupported GGUF version {version}"
        )));
    }

    let tensor_count = cur.read_u64()?;
    let kv_count = usize::try_from(cur.read_u64()?)
        .map_err(|_| ModelError::InvalidGguf("kv_count overflows usize".into()))?;

    let mut kv: HashMap<String, GgufValue> = HashMap::with_capacity(kv_count.min(1024));
    for _ in 0..kv_count {
        let key = cur.read_string()?;
        let val = cur.read_value(0)?;
        if key == "general.architecture"
            || key == "general.name"
            || key == "general.file_type"
            || key.ends_with(".block_count")
            || key.ends_with(".attention.head_count")
            || key.ends_with(".attention.head_count_kv")
            || key.ends_with(".attention.key_length")
            || key.ends_with(".embedding_length")
            || key.ends_with(".context_length")
        {
            kv.insert(key, val);
        }
    }

    let architecture = match kv.get("general.architecture") {
        Some(GgufValue::String(s)) => s.clone(),
        _ => "llama".to_owned(),
    };
    let name = match kv.get("general.name") {
        Some(GgufValue::String(s)) => Some(s.clone()),
        _ => None,
    };
    let file_type = get_u32(&kv, "general.file_type");
    let block_count = get_u32(&kv, &format!("{architecture}.block_count"));
    let head_count = get_u32(&kv, &format!("{architecture}.attention.head_count"));
    let head_count_kv =
        get_u32(&kv, &format!("{architecture}.attention.head_count_kv")).or(head_count);
    let embedding_length = get_u32(&kv, &format!("{architecture}.embedding_length"));
    let context_length = get_u32(&kv, &format!("{architecture}.context_length"));

    let head_dim =
        get_u32(&kv, &format!("{architecture}.attention.key_length")).or_else(|| {
            match (embedding_length, head_count) {
                (Some(emb), Some(heads)) if heads > 0 => Some(emb / heads),
                _ => None,
            }
        });

    Ok(GgufMetadata {
        version,
        tensor_count,
        architecture,
        name,
        file_type,
        block_count,
        head_count,
        head_count_kv,
        embedding_length,
        head_dim,
        context_length,
    })
}

/// Fetch only the leading `max_bytes` (default ~4 MiB) of a remote GGUF via HTTP `Range`
/// and parse its header metadata.
pub async fn fetch_remote_gguf_header(
    client: &reqwest::Client,
    url: &str,
    max_bytes: u64,
) -> Result<GgufMetadata, ModelError> {
    let end = max_bytes.saturating_sub(1);
    let resp = client
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes=0-{end}"))
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(ModelError::Server {
            status: resp.status().as_u16(),
            message: format!("failed to fetch GGUF header from {url}"),
        });
    }

    let bytes = resp.bytes().await?;
    parse_gguf_header(&bytes)
}

/// Read up to 16 MiB from a local `.gguf` file on disk and parse its header metadata.
pub fn parse_gguf_file_header(path: &Path) -> Result<GgufMetadata, ModelError> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(MAX_LOCAL_HEADER_BYTES).read_to_end(&mut buf)?;
    parse_gguf_header(&buf)
}

/// Resolve a human-readable quantization label from `GgufMetadata::file_type` or filename fallback.
#[must_use]
pub fn gguf_quant_label(meta: &GgufMetadata, filename: &str) -> Option<String> {
    let from_type = meta.file_type.and_then(|ft| match ft {
        0 => Some("F32"),
        1 => Some("F16"),
        2 => Some("Q4_0"),
        3 => Some("Q4_1"),
        7 => Some("Q8_0"),
        8 => Some("Q5_0"),
        9 => Some("Q5_1"),
        10 => Some("Q2_K"),
        11 => Some("Q3_K_S"),
        12 => Some("Q3_K_M"),
        13 => Some("Q3_K_L"),
        14 => Some("Q4_K_S"),
        15 => Some("Q4_K_M"),
        16 => Some("Q5_K_S"),
        17 => Some("Q5_K_M"),
        18 => Some("Q6_K"),
        19 => Some("IQ2_XXS"),
        20 => Some("IQ2_XS"),
        21 => Some("Q2_K_S"),
        22 => Some("IQ3_XS"),
        23 => Some("IQ3_XXS"),
        24 => Some("IQ1_S"),
        25 => Some("IQ4_NL"),
        26 => Some("IQ3_S"),
        27 => Some("IQ3_M"),
        28 => Some("IQ2_S"),
        29 => Some("IQ2_M"),
        30 => Some("IQ4_XS"),
        31 => Some("IQ1_M"),
        32 => Some("BF16"),
        _ => None,
    });
    if let Some(label) = from_type {
        return Some(label.to_owned());
    }

    let upper = filename.to_ascii_uppercase();
    const TOKENS: &[&str] = &[
        "Q4_K_M", "Q4_K_S", "Q5_K_M", "Q5_K_S", "Q6_K", "Q8_0", "Q4_0", "Q3_K_M", "Q3_K_S", "Q2_K",
        "IQ4_XS", "IQ4_NL", "BF16", "F16", "F32",
    ];
    TOKENS
        .iter()
        .find(|tok| upper.contains(**tok))
        .map(|tok| (*tok).to_owned())
}

fn get_u32(map: &HashMap<String, GgufValue>, key: &str) -> Option<u32> {
    match map.get(key)? {
        GgufValue::UInt(v) => u32::try_from(*v).ok(),
        GgufValue::Int(v) if *v >= 0 => u32::try_from(*v).ok(),
        _ => None,
    }
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], ModelError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| ModelError::InvalidGguf("offset overflow".into()))?;
        if end > self.buf.len() {
            return Err(ModelError::InvalidGguf(format!(
                "unexpected EOF at byte {} (needed {len} bytes, total {})",
                self.pos,
                self.buf.len()
            )));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, ModelError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, ModelError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, ModelError> {
        let b = self.read_bytes(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, ModelError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, ModelError> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, ModelError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, ModelError> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string(&mut self) -> Result<String, ModelError> {
        let len = usize::try_from(self.read_u64()?)
            .map_err(|_| ModelError::InvalidGguf("string length overflows usize".into()))?;
        if len > MAX_STRING_BYTES {
            return Err(ModelError::InvalidGguf(format!(
                "GGUF string too large ({len} bytes)"
            )));
        }
        let raw = self.read_bytes(len)?;
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    fn read_value(&mut self, depth: u8) -> Result<GgufValue, ModelError> {
        let ty = self.read_u32()?;
        self.read_value_of_type(ty, depth)
    }

    fn read_value_of_type(&mut self, ty: u32, depth: u8) -> Result<GgufValue, ModelError> {
        if depth > 8 {
            return Err(ModelError::InvalidGguf(
                "GGUF metadata nesting too deep".into(),
            ));
        }
        match ty {
            0 => Ok(GgufValue::UInt(u64::from(self.read_u8()?))), // UINT8
            1 => Ok(GgufValue::Int(i64::from(self.read_u8()? as i8))), // INT8
            2 => Ok(GgufValue::UInt(u64::from(self.read_u16()?))), // UINT16
            3 => Ok(GgufValue::Int(i64::from(self.read_i16()?))), // INT16
            4 => Ok(GgufValue::UInt(u64::from(self.read_u32()?))), // UINT32
            5 => Ok(GgufValue::Int(i64::from(self.read_i32()?))), // INT32
            6 => {
                let _ = self.read_bytes(4)?;
                Ok(GgufValue::Other)
            } // FLOAT32
            7 => {
                let _ = self.read_u8()?;
                Ok(GgufValue::Other)
            } // BOOL
            8 => Ok(GgufValue::String(self.read_string()?)),      // STRING
            9 => {
                // ARRAY: elem_type (u32), count (u64), elems...
                let elem_type = self.read_u32()?;
                let count = usize::try_from(self.read_u64()?)
                    .map_err(|_| ModelError::InvalidGguf("array length overflows usize".into()))?;
                if count > MAX_ARRAY_SKIP {
                    return Err(ModelError::InvalidGguf(format!(
                        "GGUF array length {count} exceeds header skip cap"
                    )));
                }
                if let Some(elem_size) = fixed_elem_size(elem_type) {
                    let skip = count.checked_mul(elem_size).ok_or_else(|| {
                        ModelError::InvalidGguf("array byte size overflow".into())
                    })?;
                    let _ = self.read_bytes(skip)?;
                } else {
                    for _ in 0..count {
                        let _ = self.read_value_of_type(elem_type, depth + 1)?;
                    }
                }
                Ok(GgufValue::Other)
            }
            10 => Ok(GgufValue::UInt(self.read_u64()?)), // UINT64
            11 => Ok(GgufValue::Int(self.read_i64()?)),  // INT64
            12 => {
                let _ = self.read_bytes(8)?;
                Ok(GgufValue::Other)
            } // FLOAT64
            other => Err(ModelError::InvalidGguf(format!(
                "unknown GGUF value type {other}"
            ))),
        }
    }
}

const fn fixed_elem_size(ty: u32) -> Option<usize> {
    match ty {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

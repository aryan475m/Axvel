//! Bounded NDJSON line framing over async byte streams.

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::IpcError;

/// Maximum permitted single NDJSON frame size (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Read a single bounded line from an async buffered reader.
///
/// Returns `Ok(None)` on clean EOF before any bytes were read.
pub async fn read_ndjson_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<String>, IpcError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return String::from_utf8(buf)
                .map(|s| Some(s.trim_end_matches(['\r', '\n']).to_owned()))
                .map_err(|err| {
                    IpcError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err))
                });
        }

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > MAX_FRAME_BYTES {
                return Err(IpcError::FrameTooLarge {
                    size: buf.len() + take,
                    max: MAX_FRAME_BYTES,
                });
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(take);
            let line = String::from_utf8(buf).map_err(|err| {
                IpcError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, err))
            })?;
            return Ok(Some(line.trim_end_matches('\r').to_owned()));
        }

        let len = available.len();
        if buf.len() + len > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge {
                size: buf.len() + len,
                max: MAX_FRAME_BYTES,
            });
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

/// Deserialize one NDJSON frame into `T`. Returns `Ok(None)` on clean EOF.
pub async fn read_json_frame<R: AsyncBufRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<Option<T>, IpcError> {
    loop {
        let Some(line) = read_ndjson_line(reader).await? else {
            return Ok(None);
        };
        if line.trim().is_empty() {
            continue;
        }
        let parsed = serde_json::from_str::<T>(&line)?;
        return Ok(Some(parsed));
    }
}

/// Serialize `value` as a single NDJSON line and flush the writer.
pub async fn write_json_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), IpcError> {
    let mut payload = serde_json::to_vec(value)?;
    if payload.len() >= MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            size: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    payload.push(b'\n');
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

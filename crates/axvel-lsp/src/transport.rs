//! Async `Content-Length` JSON-RPC 2.0 stdio transport for LSP servers.

use std::path::Path;
use std::process::Stdio;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use crate::error::LspError;

const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// Type-erased async byte reader for LSP transport.
pub type BoxedReader = Box<dyn AsyncRead + Unpin + Send>;
/// Type-erased async byte writer for LSP transport.
pub type BoxedWriter = Box<dyn AsyncWrite + Unpin + Send>;

/// Bidirectional `Content-Length` framed JSON-RPC transport, optionally owning a child process.
pub struct LspTransport {
    pub(crate) reader: LspReader,
    pub(crate) writer: LspWriter,
    pub(crate) child: Option<Child>,
}

impl LspTransport {
    /// Construct a transport from arbitrary async read/write streams (used by tests with `tokio::io::duplex`).
    pub fn from_streams<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self {
            reader: LspReader::new(Box::new(reader)),
            writer: LspWriter::new(Box::new(writer)),
            child: None,
        }
    }

    /// Spawn a language server process with piped stdin/stdout and `kill_on_drop(true)`.
    pub fn spawn(command: &Path, args: &[String], cwd: &Path) -> Result<Self, LspError> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspError::Protocol("failed to capture LSP stdout".to_owned()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspError::Protocol("failed to capture LSP stdin".to_owned()))?;

        Ok(Self {
            reader: LspReader::new(Box::new(stdout)),
            writer: LspWriter::new(Box::new(stdin)),
            child: Some(child),
        })
    }
}

/// Framed reader for `Content-Length` JSON-RPC 2.0 messages.
pub struct LspReader {
    inner: BufReader<BoxedReader>,
}

impl LspReader {
    /// Wrap an async stream in an LSP frame reader.
    #[must_use]
    pub fn new(reader: BoxedReader) -> Self {
        Self {
            inner: BufReader::new(reader),
        }
    }

    /// Read the next JSON-RPC payload, returning `Ok(None)` on clean EOF.
    pub async fn read_message(&mut self) -> Result<Option<Value>, LspError> {
        let mut content_length: Option<usize> = None;
        let mut line = String::new();

        loop {
            line.clear();
            let n = self.inner.read_line(&mut line).await?;
            if n == 0 {
                if content_length.is_some() {
                    return Err(LspError::Closed);
                }
                return Ok(None);
            }

            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                if content_length.is_some() {
                    break;
                }
                continue;
            }

            if let Some((name, val)) = trimmed.split_once(':')
                && name.trim().eq_ignore_ascii_case("content-length")
            {
                let parsed = val.trim().parse::<usize>().map_err(|err| {
                    LspError::Protocol(format!("invalid Content-Length '{val}': {err}"))
                })?;
                if parsed > MAX_MESSAGE_BYTES {
                    return Err(LspError::Protocol(format!(
                        "LSP payload {parsed} bytes exceeds {MAX_MESSAGE_BYTES} byte limit"
                    )));
                }
                content_length = Some(parsed);
            }
        }

        let len = content_length
            .ok_or_else(|| LspError::Protocol("missing Content-Length header".to_owned()))?;
        let mut buf = vec![0_u8; len];
        self.inner.read_exact(&mut buf).await?;
        let value = serde_json::from_slice::<Value>(&buf)?;
        Ok(Some(value))
    }
}

/// Framed writer for `Content-Length` JSON-RPC 2.0 messages.
pub struct LspWriter {
    inner: BoxedWriter,
}

impl LspWriter {
    /// Wrap an async stream in an LSP frame writer.
    #[must_use]
    pub fn new(writer: BoxedWriter) -> Self {
        Self { inner: writer }
    }

    /// Serialize `payload` with a `Content-Length` header and flush immediately.
    pub async fn write_message(&mut self, payload: &Value) -> Result<(), LspError> {
        let body = serde_json::to_vec(payload)?;
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        self.inner.write_all(header.as_bytes()).await?;
        self.inner.write_all(&body).await?;
        self.inner.flush().await?;
        Ok(())
    }
}

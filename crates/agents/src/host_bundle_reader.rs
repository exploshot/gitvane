use crate::cli_driver::CONFLICT_BUNDLE_SERVER;
use crate::host_relay::{relay_failed, relay_refused};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};
use shared_errors::Result;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::PathBuf;

pub(crate) const HOST_BUNDLE_READER_ARGUMENT: &str = "--gitvane-conflict-bundle-reader";
const MAX_FRAME_BYTES: u64 = 16_384;
const MAX_CHUNK_BYTES: u64 = 4096;
const PROTOCOL_VERSION: &str = "2024-11-05";
const READ_CHUNK_TOOL: &str = "read_chunk";
const INVALID_PARAMS: i32 = -32602;
const METHOD_NOT_FOUND: i32 = -32601;
const INTERNAL_ERROR: i32 = -32603;

#[derive(Deserialize)]
struct Request {
    method: String,
    id: Option<Value>,
    #[serde(default)]
    params: Value,
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    arguments: ChunkRange,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkRange {
    offset: u64,
    count: u64,
}

pub(crate) fn serve_conflict_bundle(mut arguments: impl Iterator<Item = OsString>) -> Result<()> {
    let path = PathBuf::from(arguments.next().ok_or_else(relay_refused)?);
    let bytes = arguments.next().ok_or_else(relay_refused)?;
    let bytes: u64 =
        bytes.to_str().ok_or_else(relay_refused)?.parse().map_err(|_| relay_refused())?;
    if arguments.next().is_some() || !path.is_absolute() {
        return Err(relay_refused());
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| relay_refused())?;
    let metadata = file.metadata().map_err(|_| relay_refused())?;
    if !metadata.is_file() || metadata.len() != bytes {
        return Err(relay_refused());
    }
    serve(&file, bytes, io::stdin().lock(), io::stdout()).map_err(|_| relay_failed())
}

fn serve(
    file: &File,
    bytes: u64,
    mut source: impl BufRead,
    mut destination: impl Write,
) -> io::Result<()> {
    loop {
        let mut frame = Vec::new();
        if source.by_ref().take(MAX_FRAME_BYTES).read_until(b'\n', &mut frame)? == 0 {
            return Ok(());
        }
        if !frame.ends_with(b"\n") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let request: Request = serde_json::from_slice(&frame)?;
        let Some(id) = request.id else {
            continue;
        };
        let response = match answer(file, bytes, &request.method, request.params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        writeln!(destination, "{response}")?;
        destination.flush()?;
    }
}

fn answer(
    file: &File,
    bytes: u64,
    method: &str,
    params: Value,
) -> std::result::Result<Value, (i32, &'static str)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": CONFLICT_BUNDLE_SERVER, "version": "1"},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": [{
            "name": READ_CHUNK_TOOL,
            "description": "Read bounded bytes of the fixed untrusted conflict bundle as base64.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "offset": {"type": "integer", "minimum": 0, "maximum": bytes},
                    "count": {"type": "integer", "minimum": 1, "maximum": MAX_CHUNK_BYTES},
                },
                "required": ["offset", "count"],
                "additionalProperties": false,
            },
        }]})),
        "tools/call" => {
            let invalid = || (INVALID_PARAMS, "Invalid request or parameters");
            let ToolCall { name, arguments: ChunkRange { offset, count } } =
                serde_json::from_value(params).map_err(|_| invalid())?;
            if name != READ_CHUNK_TOOL || offset > bytes || !(1..=MAX_CHUNK_BYTES).contains(&count)
            {
                return Err(invalid());
            }
            let length = usize::try_from(count.min(bytes - offset)).map_err(|_| invalid())?;
            let mut chunk = vec![0_u8; length];
            file.read_exact_at(&mut chunk, offset)
                .map_err(|_| (INTERNAL_ERROR, "Bundle read failed"))?;
            let next = offset + chunk.len() as u64;
            let text = json!({
                "contentBase64": STANDARD.encode(&chunk),
                "bytes": length,
                "nextOffset": next,
                "eof": next == bytes,
            });
            Ok(json!({"content": [{"type": "text", "text": text.to_string()}]}))
        }
        _ => Err((METHOD_NOT_FOUND, "Unknown method")),
    }
}

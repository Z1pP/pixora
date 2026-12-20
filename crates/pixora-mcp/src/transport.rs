//! MCP transports: newline-delimited stdio and an in-memory test transport.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, BufWriter, Write};

use pixora_app::JsonValue;

use crate::jsonrpc::{error_response, PARSE_ERROR};
use crate::server::McpServer;

/// Result of reading one newline-delimited transport frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// Input stream reached EOF.
    Eof,
    /// A complete line without the trailing newline.
    Line(String),
    /// The line exceeded the configured size limit (remaining bytes were discarded).
    TooLong,
    /// The line was not valid UTF-8.
    InvalidUtf8,
}

/// Newline-delimited MCP transport trait.
pub trait Transport {
    /// Reads the next frame.
    fn read_line(&mut self) -> io::Result<ReadOutcome>;
    /// Writes one JSON-RPC message (without trailing newline).
    fn write_line(&mut self, line: &str) -> io::Result<()>;
}

/// Runs the request loop until EOF, writing every produced message in order.
pub fn serve(server: &mut McpServer, transport: &mut dyn Transport) -> io::Result<()> {
    loop {
        match transport.read_line()? {
            ReadOutcome::Eof => break,
            ReadOutcome::TooLong => {
                let msg = error_response(
                    JsonValue::Null,
                    PARSE_ERROR,
                    "Message too large for the configured line limit",
                    None,
                );
                transport.write_line(&msg.to_json_string())?;
            }
            ReadOutcome::InvalidUtf8 => {
                let msg = error_response(JsonValue::Null, PARSE_ERROR, "Message is not valid UTF-8", None);
                transport.write_line(&msg.to_json_string())?;
            }
            ReadOutcome::Line(line) => {
                if line.trim().is_empty() {
                    continue;
                }
                let outputs = server.handle_line(&line);
                for output in outputs {
                    transport.write_line(&output)?;
                }
            }
        }
    }
    Ok(())
}

/// stdio transport: reads newline-delimited JSON-RPC from `reader` (stdin) and
/// writes one-line JSON-RPC messages to `writer` (stdout). Logs never go here.
pub struct StdioTransport<R: BufRead, W: Write> {
    reader: R,
    writer: W,
    max_line_bytes: usize,
}

impl<R: BufRead, W: Write> StdioTransport<R, W> {
    /// Creates a stdio transport with a maximum accepted line length.
    pub fn new(reader: R, writer: W, max_line_bytes: usize) -> Self {
        Self {
            reader,
            writer,
            max_line_bytes: max_line_bytes.max(1),
        }
    }
}

/// Creates the production stdio transport over process stdin/stdout.
pub fn process_stdio(max_line_bytes: usize) -> StdioTransport<BufReader<io::Stdin>, BufWriter<io::Stdout>> {
    StdioTransport::new(
        BufReader::new(io::stdin()),
        BufWriter::new(io::stdout()),
        max_line_bytes,
    )
}

fn read_limited<R: BufRead>(reader: &mut R, max_line_bytes: usize) -> io::Result<ReadOutcome> {
    let mut buf: Vec<u8> = Vec::new();
    let mut too_long = false;
    let mut saw_any = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !saw_any {
                return Ok(ReadOutcome::Eof);
            }
            break;
        }
        saw_any = true;
        if let Some(pos) = available.iter().position(|&byte| byte == b'\n') {
            let chunk = &available[..pos];
            if !too_long {
                if buf.len().saturating_add(chunk.len()) > max_line_bytes {
                    too_long = true;
                } else {
                    buf.extend_from_slice(chunk);
                }
            }
            reader.consume(pos + 1);
            break;
        }
        let len = available.len();
        if !too_long {
            if buf.len().saturating_add(len) > max_line_bytes {
                too_long = true;
            } else {
                buf.extend_from_slice(available);
            }
        }
        reader.consume(len);
    }
    if too_long {
        return Ok(ReadOutcome::TooLong);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    match String::from_utf8(buf) {
        Ok(line) => Ok(ReadOutcome::Line(line)),
        Err(_) => Ok(ReadOutcome::InvalidUtf8),
    }
}

impl<R: BufRead, W: Write> Transport for StdioTransport<R, W> {
    fn read_line(&mut self) -> io::Result<ReadOutcome> {
        read_limited(&mut self.reader, self.max_line_bytes)
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.writer.write_all(line.as_bytes())?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }
}

/// In-memory transport for protocol/parity tests (no sockets or processes).
#[derive(Clone, Debug, Default)]
pub struct MemoryTransport {
    incoming: VecDeque<ReadOutcome>,
    outgoing: Vec<String>,
}

impl MemoryTransport {
    /// Creates an empty transport.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues one raw input line.
    pub fn push_line(&mut self, line: impl Into<String>) {
        self.incoming.push_back(ReadOutcome::Line(line.into()));
    }

    /// Queues one JSON message as a serialized line.
    pub fn push_message(&mut self, message: &JsonValue) {
        self.push_line(message.to_json_string());
    }

    /// Queues a raw read outcome (for EOF/oversize tests).
    pub fn push_outcome(&mut self, outcome: ReadOutcome) {
        self.incoming.push_back(outcome);
    }

    /// Queues EOF so the next `run` call terminates.
    pub fn push_eof(&mut self) {
        self.incoming.push_back(ReadOutcome::Eof);
    }

    /// Drains serialized output lines produced so far.
    pub fn take_outgoing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.outgoing)
    }

    /// Drains output messages parsed as JSON values.
    pub fn take_outgoing_messages(&mut self) -> Vec<JsonValue> {
        self.take_outgoing()
            .into_iter()
            .filter_map(|line| JsonValue::parse(&line).ok())
            .collect()
    }

    /// Runs the server loop over currently queued inputs.
    pub fn run(&mut self, server: &mut McpServer) -> io::Result<()> {
        crate::transport::serve(server, self)
    }
}

impl Transport for MemoryTransport {
    fn read_line(&mut self) -> io::Result<ReadOutcome> {
        Ok(self.incoming.pop_front().unwrap_or(ReadOutcome::Eof))
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.outgoing.push(line.to_string());
        Ok(())
    }
}

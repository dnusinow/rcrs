use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_HEADERS: u64 = 8192;

pub(super) fn read(
    mut input: impl BufRead,
) -> io::Result<Option<Result<Value, serde_json::Error>>> {
    let mut length = None;
    let mut headers = (&mut input).take(MAX_HEADERS);
    loop {
        let mut line = String::new();
        if headers.read_line(&mut line)? == 0 {
            if headers.limit() == MAX_HEADERS {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete LSP header",
            ));
        }
        if line == "\r\n" {
            break;
        }
        let (name, value) = line
            .trim_end_matches("\r\n")
            .split_once(':')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed LSP header"))?;
        if name.eq_ignore_ascii_case("Content-Length") {
            let size = value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|size| *size <= MAX_BODY)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid LSP Content-Length")
                })?;
            if length.replace(size).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "duplicate LSP Content-Length",
                ));
            }
        }
    }
    let length = length
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing LSP Content-Length"))?;
    let mut payload = vec![0; length];
    input.read_exact(&mut payload)?;
    Ok(Some(serde_json::from_slice(&payload)))
}

pub(super) fn write(output: &mut impl Write, packet: &Value) -> io::Result<()> {
    let payload = serde_json::to_vec(packet)?;
    write!(output, "Content-Length: {}\r\n\r\n", payload.len())?;
    output.write_all(&payload)?;
    output.flush()
}

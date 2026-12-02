//! Decode plain and extended history files written by Zsh.
use super::{Entry, MAX_SOURCE};
use std::collections::VecDeque;
use std::io::{self, BufRead};

const META: u8 = 0x83;
// Metafication can take two bytes per source byte. Allow room for metadata.
const MAX_ENCODED: usize = 2 * MAX_SOURCE + 64;

pub(super) fn read(mut source: impl BufRead, capacity: usize) -> io::Result<Vec<Entry>> {
    if capacity == 0 {
        return Ok(Vec::new());
    }
    let mut entries = VecDeque::new();
    let mut record = Vec::new();
    while read_record(&mut source, &mut record)? {
        let (timestamp, source) = extended(&record).unwrap_or_else(|| {
            (
                0,
                record
                    .strip_prefix(b"\\:")
                    .map_or(&record[..], |_| &record[1..]),
            )
        });
        let source = unmetafy(source);
        if source.len() > MAX_SOURCE {
            return Err(oversized());
        }
        if source.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if entries.len() == capacity {
            entries.pop_front();
        }
        entries.push_back(Entry {
            source,
            timestamp,
            directory: None,
        });
    }
    Ok(entries.into())
}

// See readhistline() and savehistfile() in Zsh's Src/hist.c.
fn read_record(source: &mut impl BufRead, record: &mut Vec<u8>) -> io::Result<bool> {
    record.clear();
    loop {
        let start = record.len();
        let newline = loop {
            let chunk = source.fill_buf()?;
            if chunk.is_empty() {
                break false;
            }
            let newline = chunk.iter().position(|byte| *byte == b'\n');
            let size = newline.map_or(chunk.len(), |end| end + 1);
            if size > MAX_ENCODED - record.len() {
                return Err(oversized());
            }
            record.extend_from_slice(&chunk[..size]);
            source.consume(size);
            if newline.is_some() {
                break true;
            }
        };

        if !newline {
            // EOF immediately after a continuation leaves an incomplete entry.
            return Ok(record.len() != start);
        }
        record.pop();
        if let Some(last @ b'\\') = record.last_mut() {
            *last = b'\n';
            continue;
        }
        // The writer adds one space after a literal trailing backslash and
        // any spaces following it so the next record starts on its own line.
        if record.ends_with(b" ") && record.iter().rev().find(|byte| **byte != b' ') == Some(&b'\\')
        {
            record.pop();
        }
        return Ok(true);
    }
}

fn extended(record: &[u8]) -> Option<(i64, &[u8])> {
    let record = record.strip_prefix(b": ")?;
    let colon = record.iter().position(|byte| *byte == b':')?;
    let timestamp = std::str::from_utf8(&record[..colon]).ok()?.parse().ok()?;
    let rest = &record[colon + 1..];
    let semicolon = rest.iter().position(|byte| *byte == b';')?;
    std::str::from_utf8(&rest[..semicolon])
        .ok()?
        .parse::<i64>()
        .ok()?;
    Some((timestamp, &rest[semicolon + 1..]))
}

fn unmetafy(source: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(source.len());
    let mut bytes = source.iter().copied();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == META {
            bytes.next().map_or(byte, |escaped| escaped ^ 32)
        } else {
            byte
        });
    }
    decoded
}

fn oversized() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "oversized Zsh history record")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_extended_and_plain_commands_and_keeps_their_order() {
        let history = b": 1733000000:3;echo first\n\\: plain colon\n: ordinary command\necho last";
        let entries = read(&history[..], 4).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].timestamp, 1_733_000_000);
        assert_eq!(entries[0].source, b"echo first");
        assert_eq!(entries[1].timestamp, 0);
        assert_eq!(entries[1].source, b": plain colon");
        assert_eq!(entries[2].source, b": ordinary command");
        assert_eq!(entries[3].source, b"echo last");
        assert!(entries.iter().all(|entry| entry.directory.is_none()));
    }

    #[test]
    fn preserves_multiline_source_and_zsh_metafied_bytes() {
        let history = b": 19:2;echo 'line one\\\nline two \xc4\x83\xa3'\nprint x\\  \n";
        let entries = read(&history[..], 2).unwrap();
        assert_eq!(entries[0].source, "echo 'line one\nline two ă'".as_bytes());
        assert_eq!(entries[0].timestamp, 19);
        assert_eq!(entries[1].source, b"print x\\ ");
    }

    #[test]
    fn keeps_newest_complete_nonblank_records() {
        let history = b"first\n\n   \nsecond\nlast\\\n";
        let entries = read(&history[..], 1).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source, b"second");
    }

    #[test]
    fn rejects_an_oversized_record() {
        let mut history = vec![b'x'; MAX_ENCODED + 1];
        history.push(b'\n');
        assert_eq!(
            read(&history[..], 1).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

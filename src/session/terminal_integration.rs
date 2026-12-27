use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectoryEncoding {
    FileUri,
    EscapedPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DirectoryReport {
    command: u16,
    prefix: &'static str,
    encoding: DirectoryEncoding,
}

pub(super) const OSC_7_CWD: DirectoryReport = DirectoryReport {
    command: 7,
    prefix: "file://",
    encoding: DirectoryEncoding::FileUri,
};

pub(super) const OSC_633_CWD: DirectoryReport = DirectoryReport {
    command: 633,
    prefix: "P;Cwd=",
    encoding: DirectoryEncoding::EscapedPath,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct OscSupport {
    pub working_directory: Option<DirectoryReport>,
    pub semantic_prompt: bool,
}

impl OscSupport {
    pub const ALL: Self = Self {
        working_directory: Some(OSC_7_CWD),
        semantic_prompt: true,
    };

    pub fn any(self) -> bool {
        self.working_directory.is_some() || self.semantic_prompt
    }
}

pub(super) struct TerminalIntegration {
    support: OscSupport,
    hostname: Option<OsString>,
}

impl TerminalIntegration {
    pub(super) fn new(support: OscSupport) -> Self {
        Self {
            support,
            hostname: support
                .working_directory
                .filter(|report| report.encoding == DirectoryEncoding::FileUri)
                .map(|_| {
                    super::hostname()
                        .filter(|host| !host.is_empty())
                        .unwrap_or_else(|| "localhost".into())
                }),
        }
    }

    pub(super) fn prompt(&self, output: &mut impl Write, cwd: &Path) -> io::Result<()> {
        // A child program may have updated the terminal's working directory.
        // Report ours again when the shell is ready for a new command.
        self.report_directory(output, cwd)?;
        if self.support.semantic_prompt {
            write!(output, "\x1b]133;A;redraw=1;aid={}\x07", std::process::id())?;
        }
        Ok(())
    }

    pub(super) fn report_directory(&self, output: &mut impl Write, cwd: &Path) -> io::Result<()> {
        if !cwd.is_absolute() {
            return Ok(());
        }
        let Some(report) = self.support.working_directory else {
            return Ok(());
        };
        let mut sequence = format!("\x1b]{};{}", report.command, report.prefix).into_bytes();
        match report.encoding {
            DirectoryEncoding::FileUri => {
                let Some(hostname) = &self.hostname else {
                    return Ok(());
                };
                encode_uri_component(&mut sequence, hostname, false);
                encode_uri_component(&mut sequence, cwd.as_os_str(), true);
            }
            DirectoryEncoding::EscapedPath => {
                let Some(path) = cwd.to_str() else {
                    return Ok(());
                };
                let mut escaped = String::new();
                for ch in path.chars() {
                    match ch {
                        '\\' => escaped.push_str("\\\\"),
                        ';' | '\u{0}'..=' ' | '\u{7f}'..='\u{9f}' => {
                            write!(escaped, "\\x{:02x}", ch as u32)
                                .expect("writing to a String cannot fail");
                        }
                        _ => escaped.push(ch),
                    }
                }
                sequence.extend_from_slice(escaped.as_bytes());
            }
        }
        sequence.push(b'\x07');
        output.write_all(&sequence)
    }

    pub(super) fn command_start(&self, output: &mut impl Write) -> io::Result<()> {
        if self.support.semantic_prompt {
            output.write_all(b"\x1b]133;C;\x07")?;
        }
        Ok(())
    }

    pub(super) fn command_end(&self, output: &mut impl Write, status: i32) -> io::Result<()> {
        if self.support.semantic_prompt {
            write!(output, "\x1b]133;D;{status};aid={}\x07", std::process::id())?;
        }
        Ok(())
    }
}

fn encode_uri_component(output: &mut Vec<u8>, component: &OsStr, preserve_slash: bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &byte in component.as_bytes() {
        if byte.is_ascii_alphanumeric()
            || b"-._~".contains(&byte)
            || (preserve_slash && byte == b'/')
        {
            output.push(byte);
        } else {
            output.extend_from_slice(&[b'%', HEX[(byte >> 4) as usize], HEX[(byte & 15) as usize]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn integration(support: OscSupport) -> TerminalIntegration {
        TerminalIntegration {
            support,
            hostname: Some("test_host".into()),
        }
    }

    #[test]
    fn disabled_integration_emits_no_control_sequences() {
        let integration = integration(OscSupport::default());
        let mut output = Vec::new();
        integration.prompt(&mut output, Path::new("/tmp")).unwrap();
        integration.command_start(&mut output).unwrap();
        integration.command_end(&mut output, 0).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn emits_prompt_and_command_markers_with_matching_shell_ids() {
        let integration = integration(OscSupport::ALL);
        let mut output = Vec::new();
        integration.prompt(&mut output, Path::new("")).unwrap();
        integration.command_start(&mut output).unwrap();
        integration.command_end(&mut output, 127).unwrap();
        assert_eq!(
            output,
            format!(
                "\x1b]133;A;redraw=1;aid={id}\x07\x1b]133;C;\x07\x1b]133;D;127;aid={id}\x07",
                id = std::process::id()
            )
            .as_bytes()
        );
    }

    #[test]
    fn working_directory_and_semantic_prompt_can_be_enabled_independently() {
        for working_directory in [true, false] {
            let integration = integration(OscSupport {
                working_directory: working_directory.then_some(OSC_7_CWD),
                semantic_prompt: !working_directory,
            });
            let mut output = Vec::new();
            integration.prompt(&mut output, Path::new("/tmp")).unwrap();
            integration.command_start(&mut output).unwrap();
            integration.command_end(&mut output, 0).unwrap();
            let text = std::str::from_utf8(&output).unwrap();
            assert_eq!(
                text.contains("\x1b]7;file://test_host/tmp"),
                working_directory
            );
            for marker in ["\x1b]133;A;", "\x1b]133;C;", "\x1b]133;D;"] {
                assert_eq!(text.contains(marker), !working_directory);
            }
        }
    }

    #[test]
    fn cwd_property_escapes_protocol_delimiters_and_preserves_unicode() {
        let integration = integration(OscSupport {
            working_directory: Some(OSC_633_CWD),
            semantic_prompt: false,
        });
        let mut output = Vec::new();
        integration
            .report_directory(&mut output, Path::new("/tmp/café a;\\\x07\x1b"))
            .unwrap();
        assert_eq!(
            output,
            "\x1b]633;P;Cwd=/tmp/café\\x20a\\x3b\\\\\\x07\\x1b\x07".as_bytes()
        );

        output.clear();
        let cwd = Path::new(OsStr::from_bytes(b"/tmp/\xff"));
        integration.report_directory(&mut output, cwd).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn cwd_reporting_escapes_raw_bytes_on_every_prompt() {
        let integration = integration(OscSupport::ALL);
        let mut output = Vec::new();
        let cwd = Path::new(OsStr::from_bytes(b"/tmp/\xc3\xa9 a%#?;\x07\x1b\xff"));
        integration.prompt(&mut output, cwd).unwrap();
        assert!(
            output.starts_with(b"\x1b]7;file://test_host/tmp/%C3%A9%20a%25%23%3F%3B%07%1B%FF\x07")
        );

        output.clear();
        integration.prompt(&mut output, cwd).unwrap();
        assert!(
            output.starts_with(b"\x1b]7;file://test_host/tmp/%C3%A9%20a%25%23%3F%3B%07%1B%FF\x07")
        );

        output.clear();
        integration
            .prompt(&mut output, Path::new("/different"))
            .unwrap();
        assert!(output.starts_with(b"\x1b]7;file://test_host/different\x07"));
    }
}

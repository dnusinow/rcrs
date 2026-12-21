use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(super) struct TerminalIntegration {
    enabled: bool,
    hostname: Option<OsString>,
}

impl TerminalIntegration {
    pub(super) fn support(terminal: bool) -> (bool, bool) {
        let program = env::var_os("TERM_PROGRAM");
        let term = env::var_os("TERM");
        let supported = should_enable(terminal, program.as_deref(), term.as_deref(), None);
        let automatic =
            supported && env::var_os("RCRS_TERMINAL_INTEGRATION").is_none_or(|value| value != "0");
        (supported, automatic)
    }

    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            hostname: enabled.then(|| {
                super::hostname()
                    .filter(|host| !host.is_empty())
                    .unwrap_or_else(|| "localhost".into())
            }),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn prompt(&self, output: &mut impl Write, cwd: &Path) -> io::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        // A child program may have updated the terminal's working directory.
        // Report ours again when the shell is ready for a new command.
        self.report_directory(output, cwd)?;
        write!(output, "\x1b]133;A;redraw=1;aid={}\x07", std::process::id())
    }

    pub(super) fn report_directory(&self, output: &mut impl Write, cwd: &Path) -> io::Result<()> {
        if self.enabled
            && let Some(hostname) = &self.hostname
            && cwd.is_absolute()
        {
            let mut sequence = b"\x1b]7;file://".to_vec();
            encode_uri_component(&mut sequence, hostname, false);
            encode_uri_component(&mut sequence, cwd.as_os_str(), true);
            sequence.push(b'\x07');
            output.write_all(&sequence)?;
        }
        Ok(())
    }

    pub(super) fn command_start(&self, output: &mut impl Write) -> io::Result<()> {
        if self.enabled {
            output.write_all(b"\x1b]133;C;\x07")?;
        }
        Ok(())
    }

    pub(super) fn command_end(&self, output: &mut impl Write, status: i32) -> io::Result<()> {
        if self.enabled {
            write!(output, "\x1b]133;D;{status};aid={}\x07", std::process::id())?;
        }
        Ok(())
    }
}

fn should_enable(
    terminal: bool,
    term_program: Option<&OsStr>,
    term: Option<&OsStr>,
    override_setting: Option<&OsStr>,
) -> bool {
    terminal
        && override_setting != Some(OsStr::new("0"))
        && (term_program == Some(OsStr::new("ghostty"))
            || term == Some(OsStr::new("xterm-ghostty")))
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

    fn integration(enabled: bool) -> TerminalIntegration {
        TerminalIntegration {
            enabled,
            hostname: Some("test_host".into()),
        }
    }

    #[test]
    fn integration_requires_a_ghostty_terminal_and_respects_opt_out() {
        let ghostty = Some(OsStr::new("ghostty"));
        let xterm_ghostty = Some(OsStr::new("xterm-ghostty"));
        assert!(should_enable(true, ghostty, None, None));
        assert!(should_enable(true, None, xterm_ghostty, None));
        assert!(!should_enable(false, ghostty, xterm_ghostty, None));
        assert!(!should_enable(
            true,
            ghostty,
            xterm_ghostty,
            Some(OsStr::new("0"))
        ));
        assert!(!should_enable(
            true,
            None,
            Some(OsStr::new("xterm-256color")),
            None
        ));
    }

    #[test]
    fn disabled_integration_emits_no_control_sequences() {
        let integration = integration(false);
        let mut output = Vec::new();
        integration.prompt(&mut output, Path::new("/tmp")).unwrap();
        integration.command_start(&mut output).unwrap();
        integration.command_end(&mut output, 0).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn emits_prompt_and_command_markers_with_matching_shell_ids() {
        let integration = integration(true);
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
    fn cwd_reporting_escapes_raw_bytes_on_every_prompt() {
        let integration = integration(true);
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

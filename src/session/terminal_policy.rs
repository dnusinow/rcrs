use super::terminal_integration::TerminalIntegration;
use rcrs::themes::ColorCapability;
use std::env;
use std::ffi::OsStr;
use std::io::{self, IsTerminal};

pub(super) const COLORS: &[&str] = &["auto", "off", "ansi16", "ansi256", "truecolor"];
pub(super) const INTEGRATION: &[&str] = &["auto", "off", "on"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ResolvedColors {
    pub capability: ColorCapability,
    pub no_color: bool,
}

impl ResolvedColors {
    pub fn name(self) -> &'static str {
        match (self.capability, self.no_color) {
            (ColorCapability::Plain, _) | (_, true) => "off",
            (ColorCapability::Ansi16, false) => "ansi16",
            (ColorCapability::Indexed256, false) => "ansi256",
            (ColorCapability::TrueColor, false) => "truecolor",
        }
    }
}

/// Launch-time capabilities remain stable throughout the session. Explicit
/// preferences only change how rcrs interprets these capabilities.
#[derive(Clone, Copy, Debug)]
pub(super) struct TerminalCapabilities {
    color: ColorCapability,
    no_color: bool,
    integration_supported: bool,
    integration_auto: bool,
}

impl TerminalCapabilities {
    pub fn detect(terminal: bool) -> Self {
        let color = detect_color(
            terminal,
            env::var_os("TERM").as_deref(),
            env::var_os("COLORTERM").as_deref(),
        );
        let no_color = env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
        let (integration_supported, integration_auto) =
            TerminalIntegration::support(terminal && io::stderr().is_terminal());
        Self {
            color,
            no_color,
            integration_supported,
            integration_auto,
        }
    }

    pub fn colors(self, policy: &str) -> ResolvedColors {
        if self.color == ColorCapability::Plain {
            return ResolvedColors {
                capability: ColorCapability::Plain,
                no_color: true,
            };
        }
        let (capability, no_color) = match policy {
            "auto" => (self.color, self.no_color),
            "off" => (self.color, true),
            "ansi16" => (ColorCapability::Ansi16, false),
            "ansi256" => (ColorCapability::Indexed256, false),
            "truecolor" => (ColorCapability::TrueColor, false),
            _ => unreachable!("validated color policy"),
        };
        ResolvedColors {
            capability,
            no_color,
        }
    }

    pub fn integration(self, policy: &str) -> bool {
        match policy {
            "auto" => self.integration_auto,
            "off" => false,
            "on" => self.integration_supported,
            _ => unreachable!("validated integration policy"),
        }
    }

    pub fn supports_integration(self) -> bool {
        self.integration_supported
    }
}

fn detect_color(
    terminal: bool,
    term: Option<&OsStr>,
    colorterm: Option<&OsStr>,
) -> ColorCapability {
    if !terminal || term.is_none_or(|term| term == "dumb") {
        ColorCapability::Plain
    } else if colorterm.is_some_and(|value| value == "truecolor" || value == "24bit") {
        ColorCapability::TrueColor
    } else if term
        .and_then(OsStr::to_str)
        .is_some_and(|term| term.ends_with("256color"))
    {
        ColorCapability::Indexed256
    } else {
        ColorCapability::Ansi16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_depths_override_detection_and_no_color_but_plain_terminals_stay_plain() {
        let mut capabilities = TerminalCapabilities {
            color: ColorCapability::Indexed256,
            no_color: true,
            integration_supported: false,
            integration_auto: false,
        };
        assert_eq!(capabilities.colors("auto").name(), "off");
        assert_eq!(capabilities.colors("ansi16").name(), "ansi16");
        assert_eq!(capabilities.colors("ansi256").name(), "ansi256");
        assert_eq!(capabilities.colors("truecolor").name(), "truecolor");
        assert_eq!(
            capabilities.colors("off").capability,
            ColorCapability::Indexed256
        );
        capabilities.no_color = false;
        assert_eq!(capabilities.colors("auto").name(), "ansi256");
        capabilities.color = ColorCapability::Plain;
        for policy in COLORS {
            assert_eq!(
                capabilities.colors(policy).capability,
                ColorCapability::Plain
            );
        }
    }

    #[test]
    fn detection_and_integration_respect_the_terminal() {
        assert_eq!(
            detect_color(true, Some(OsStr::new("xterm-256color")), None),
            ColorCapability::Indexed256
        );
        assert_eq!(
            detect_color(
                true,
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorCapability::TrueColor
        );
        assert_eq!(
            detect_color(
                false,
                Some(OsStr::new("xterm")),
                Some(OsStr::new("truecolor"))
            ),
            ColorCapability::Plain
        );
        let mut capabilities = TerminalCapabilities {
            color: ColorCapability::Ansi16,
            no_color: false,
            integration_supported: true,
            integration_auto: false,
        };
        assert!(!capabilities.integration("auto"));
        assert!(capabilities.integration("on"));
        assert!(!capabilities.integration("off"));
        capabilities.integration_auto = true;
        assert!(capabilities.integration("auto"));
        capabilities.integration_supported = false;
        assert!(!capabilities.integration("on"));
    }
}

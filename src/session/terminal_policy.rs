use super::terminal_integration::{OSC_7_CWD, OSC_633_CWD, OscSupport};
use rcrs::themes::ColorCapability;
use std::env;
use std::ffi::OsStr;
use std::io::{self, IsTerminal};

pub(super) const COLORS: &[&str] = &["auto", "off", "ansi16", "ansi256", "truecolor"];
pub(super) const INTEGRATION: &[&str] = &["auto", "off", "on"];

struct OscProfile {
    term_program: Option<&'static str>,
    terms: &'static [&'static str],
    support: OscSupport,
}

const OSC_PROFILES: &[OscProfile] = &[
    OscProfile {
        term_program: Some("ghostty"),
        terms: &["xterm-ghostty"],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: Some("vscode"),
        terms: &[],
        support: OscSupport {
            working_directory: Some(OSC_633_CWD),
            semantic_prompt: true,
        },
    },
    OscProfile {
        term_program: Some("zellij"),
        terms: &[],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: Some("WezTerm"),
        terms: &["wezterm"],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: Some("iTerm.app"),
        terms: &[],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: None,
        terms: &["xterm-kitty"],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: None,
        terms: &["foot", "foot-extra"],
        support: OscSupport::ALL,
    },
    OscProfile {
        term_program: Some("Apple_Terminal"),
        terms: &[],
        support: OscSupport {
            working_directory: Some(OSC_7_CWD),
            semantic_prompt: false,
        },
    },
];

fn detect_osc(term_program: Option<&OsStr>, term: Option<&OsStr>) -> OscSupport {
    let program = term_program.and_then(OsStr::to_str);
    let term = term.and_then(OsStr::to_str);
    // A recognized TERM takes priority over a potentially inherited TERM_PROGRAM.
    term.and_then(|term| {
        OSC_PROFILES
            .iter()
            .find(|profile| profile.terms.contains(&term))
    })
    .or_else(|| {
        program.and_then(|program| {
            OSC_PROFILES
                .iter()
                .find(|profile| profile.term_program == Some(program))
        })
    })
    .map_or_else(OscSupport::default, |profile| profile.support)
}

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
    integration_terminal: bool,
    integration_auto: OscSupport,
}

impl TerminalCapabilities {
    pub fn detect(terminal: bool) -> Self {
        let color = detect_color(
            terminal,
            env::var_os("TERM").as_deref(),
            env::var_os("COLORTERM").as_deref(),
        );
        let no_color = env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
        let integration_terminal = terminal && io::stderr().is_terminal();
        let integration_auto = if integration_terminal
            && env::var_os("RCRS_TERMINAL_INTEGRATION").as_deref() != Some(OsStr::new("0"))
        {
            detect_osc(
                env::var_os("TERM_PROGRAM").as_deref(),
                env::var_os("TERM").as_deref(),
            )
        } else {
            OscSupport::default()
        };
        Self {
            color,
            no_color,
            integration_terminal,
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

    pub fn integration(self, policy: &str) -> OscSupport {
        match policy {
            "auto" => self.integration_auto,
            "on" if self.integration_terminal => OscSupport::ALL,
            "on" | "off" => OscSupport::default(),
            _ => unreachable!("validated integration policy"),
        }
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
    fn osc_profiles_resolve_each_identifier_to_its_capabilities() {
        for profile in OSC_PROFILES {
            if let Some(program) = profile.term_program {
                assert_eq!(detect_osc(Some(OsStr::new(program)), None), profile.support);
            }
            for term in profile.terms {
                assert_eq!(detect_osc(None, Some(OsStr::new(term))), profile.support);
            }
        }
        assert_eq!(
            detect_osc(
                Some(OsStr::new("Apple_Terminal")),
                Some(OsStr::new("xterm-kitty"))
            ),
            OscSupport::ALL
        );
        assert_eq!(
            detect_osc(None, Some(OsStr::new("xterm-256color"))),
            OscSupport::default()
        );
    }

    #[test]
    fn explicit_depths_override_detection_and_no_color_but_plain_terminals_stay_plain() {
        let mut capabilities = TerminalCapabilities {
            color: ColorCapability::Indexed256,
            no_color: true,
            integration_terminal: false,
            integration_auto: OscSupport::default(),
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
            integration_terminal: true,
            integration_auto: OscSupport::default(),
        };
        assert!(!capabilities.integration("auto").any());
        assert!(capabilities.integration("on").any());
        assert!(!capabilities.integration("off").any());
        capabilities.integration_auto = OscSupport::ALL;
        assert!(capabilities.integration("auto").any());
        capabilities.integration_auto = OscSupport::default();
        capabilities.integration_terminal = false;
        assert!(!capabilities.integration("on").any());
    }
}

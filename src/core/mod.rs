pub mod cursor;
mod environment;
mod eval;
mod format;
pub(crate) mod process;
pub mod source_format;
pub mod syntax;

pub use eval::{Argument, PinnedFunction, Shell};
pub use syntax::check;

use std::{fmt, ops::Range};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dialect {
    #[default]
    Plan9Port,
    Rakitzis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub span: Range<usize>,
    pub message: String,
    incomplete: bool,
    substitution_failure: Option<process::Outcome>,
    syntax_context: Option<(usize, String)>,
    runtime_failure: Option<RuntimeFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeFailure {
    Generic,
    Propagate,
}

impl Error {
    pub fn is_incomplete(&self) -> bool {
        self.incomplete
    }

    pub fn rakitzis_message(&self, interactive: bool) -> String {
        match (&self.syntax_context, interactive) {
            (Some(_), true) => "syntax error".to_owned(),
            (Some((line, token)), false) => format!("line {line}: syntax error near {token}"),
            (None, _) => self.message.clone(),
        }
    }

    fn new(span: Range<usize>, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            incomplete: false,
            substitution_failure: None,
            syntax_context: None,
            runtime_failure: None,
        }
    }

    fn incomplete(offset: usize, message: impl Into<String>) -> Self {
        let mut error = Self::new(offset..offset, message);
        error.incomplete = true;
        error
    }

    fn substitution_failure(outcome: process::Outcome, message: impl Into<String>) -> Self {
        let mut error = Self::eval(message);
        error.substitution_failure = Some(outcome);
        error
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self::runtime_at(0..0, message)
    }

    fn runtime_at(span: Range<usize>, message: impl Into<String>) -> Self {
        let mut error = Self::new(span, message);
        error.runtime_failure = Some(RuntimeFailure::Generic);
        error
    }

    fn failed_command() -> Self {
        let mut error = Self::eval("data call failed");
        error.runtime_failure = Some(RuntimeFailure::Propagate);
        error
    }

    fn eval(message: impl Into<String>) -> Self {
        Self::new(0..0, message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.span.is_empty() {
            write!(output, "{}", self.message)
        } else {
            write!(output, "byte {}: {}", self.span.start + 1, self.message)
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::eval(error.to_string())
    }
}

pub fn display_text(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            match ch {
                '\n' => text.push_str("\\n"),
                '\r' => text.push_str("\\r"),
                '\t' => text.push_str("\\t"),
                ch if ch.is_control() && ch.is_ascii() => {
                    write!(text, "\\x{:02x}", u32::from(ch)).expect("writing to String");
                }
                ch if ch.is_control() => {
                    write!(text, "\\u{{{:x}}}", u32::from(ch)).expect("writing to String");
                }
                ch => text.push(ch),
            }
        }
        for byte in chunk.invalid() {
            write!(text, "\\x{byte:02x}").expect("writing to String");
        }
    }
    text
}

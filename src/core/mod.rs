mod environment;
mod eval;
mod format;
mod process;
pub mod syntax;

pub use eval::{Argument, Shell};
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
    syntax_context: Option<(usize, String)>,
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
            syntax_context: None,
        }
    }

    fn incomplete(offset: usize, message: impl Into<String>) -> Self {
        let mut error = Self::new(offset..offset, message);
        error.incomplete = true;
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

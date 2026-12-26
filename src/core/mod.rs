pub mod cursor;
mod environment;
mod eval;
mod format;
pub(crate) mod process;
pub mod profile;
pub mod source_format;
pub mod syntax;

pub use eval::{Argument, PinnedFunction, Shell};
pub use syntax::{Dialect, SyntaxError, check, display_text};

use std::{fmt, ops::Range};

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

impl From<SyntaxError> for Error {
    fn from(error: SyntaxError) -> Self {
        let incomplete = error.is_incomplete();
        let syntax_context = error
            .syntax_context()
            .map(|(line, token)| (line, token.to_owned()));
        Self {
            span: error.span,
            message: error.message,
            incomplete,
            substitution_failure: None,
            syntax_context,
            runtime_failure: None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::eval(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_error_preserves_display_incomplete_and_rakitzis_context() {
        assert_eq!(
            SyntaxError::new(4..7, "bad token").to_string(),
            "byte 5: bad token"
        );
        assert_eq!(SyntaxError::new(0..0, "plain").to_string(), "plain");

        let incomplete = syntax::check(b"echo (", Dialect::Plan9Port).unwrap_err();
        assert!(incomplete.is_incomplete());
        let converted = Error::from(incomplete.clone());
        assert_eq!(converted.span, incomplete.span);
        assert_eq!(converted.message, incomplete.message);
        assert!(converted.is_incomplete());

        let rakitzis = syntax::check(b"echo )", Dialect::Rakitzis).unwrap_err();
        assert_eq!(rakitzis.syntax_context(), Some((1, ")")));
        assert_eq!(rakitzis.rakitzis_message(true), "syntax error");
        assert_eq!(
            rakitzis.rakitzis_message(false),
            "line 1: syntax error near )"
        );
        let converted = Error::from(rakitzis);
        assert_eq!(converted.rakitzis_message(true), "syntax error");
        assert_eq!(
            converted.rakitzis_message(false),
            "line 1: syntax error near )"
        );
    }

    #[test]
    fn parse_scalar_matches_data_typed_scalar() {
        use crate::data::Value;
        for token in [
            "null", "true", "false", "0", "-0", "42", "-123", "0.5", "-0.25", "1e10", "1E+10",
            "1.5e-3", "1e400", "1e-400", "01", "-01", "+1", ".5", "1.", "1e", "1e+", "-", " 1",
            "1 ", "NaN", "inf", "true1", "",
        ] {
            let parsed = syntax::parse_scalar(token).map(|scalar| match scalar {
                syntax::Scalar::Null => Value::Null,
                syntax::Scalar::Bool(b) => Value::Bool(b),
                syntax::Scalar::Number(n) => Value::Number(n),
            });
            assert_eq!(parsed, crate::data::typed_scalar(token), "token: {token:?}");
        }
    }
}

use super::{Capture, run_process};
use serde::Deserialize;
use serde_json::json;
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);

pub(super) enum Coach {
    Command(Vec<OsString>),
    Chat { url: String, model: String },
    Codex,
    Claude,
}

impl Coach {
    pub(super) fn destination(&self) -> String {
        match self {
            Self::Codex => "Codex CLI".into(),
            Self::Claude => "Claude CLI".into(),
            Self::Command(_) => "configured custom coach command".into(),
            Self::Chat { url, .. } => {
                // Show the endpoint authority, never its path or query parameters.
                url.split_once("://")
                    .and_then(|(scheme, rest)| {
                        validate_url(url).ok()?;
                        let host = rest.split(['/', '?', '#']).next()?;
                        Some(format!("{scheme}://{host}"))
                    })
                    .unwrap_or_else(|| "configured chat endpoint".into())
            }
        }
    }

    pub(super) fn ask(&self, cwd: &Path, prompt: &str) -> Result<String, String> {
        let (mut command, label, recovery) = match self {
            Self::Chat { url, model } => return chat(cwd, url, model, prompt),
            Self::Command(args) => {
                let (program, args) = args.split_first().ok_or("Set a coach command first.")?;
                let mut command = Command::new(program);
                command.args(args);
                (
                    command,
                    "Coach command",
                    "Check the configured command and its credentials.",
                )
            }
            Self::Codex => {
                let mut command = Command::new("codex");
                command.args([
                    "exec",
                    "--ephemeral",
                    "--ignore-user-config",
                    "--ignore-rules",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "--disable",
                    "shell_tool",
                    "--disable",
                    "apps",
                    "--disable",
                    "plugins",
                    "--disable",
                    "hooks",
                    "--disable",
                    "multi_agent_v2",
                    "-c",
                    "approval_policy=\"never\"",
                    "-c",
                    "web_search=\"disabled\"",
                    "-c",
                    "mcp_servers={}",
                    "--color",
                    "never",
                    "-",
                ]);
                (
                    command,
                    "Codex",
                    "Check that the current Codex CLI is installed and signed in.",
                )
            }
            Self::Claude => {
                let mut command = Command::new("claude");
                command.args([
                    "--bare",
                    "--print",
                    "--tools",
                    "",
                    "--disallowedTools",
                    "mcp__*",
                    "--no-session-persistence",
                    "--output-format",
                    "text",
                ]);
                (
                    command,
                    "Claude",
                    "Check that Claude Code is installed and its API credentials are set.",
                )
            }
        };
        let output = run_process(command.current_dir(cwd), prompt.as_bytes(), TIMEOUT)
            .map_err(|error| format!("{label} could not run. {error}"))?;
        response(output, label, recovery).and_then(text)
    }
}

fn response(output: Capture, label: &str, recovery: &str) -> Result<Vec<u8>, String> {
    if output.status.success() {
        Ok(output.stdout)
    } else {
        // Provider diagnostics may contain credentials or echo the question.
        Err(format!("{label} failed ({}). {recovery}", output.status))
    }
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    let answer = String::from_utf8(bytes).map_err(|_| "The coach response was not UTF-8.")?;
    let answer = answer.trim().to_owned();
    if answer.is_empty() {
        return Err("The coach returned an empty response.".into());
    }
    Ok(answer)
}

fn chat(cwd: &Path, url: &str, model: &str, prompt: &str) -> Result<String, String> {
    let key = match env::var("RCRS_TUTORIAL_API_KEY") {
        Ok(key) if !key.is_empty() => Some(key),
        Ok(_) | Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => {
            return Err("RCRS_TUTORIAL_API_KEY must be text.".into());
        }
    };
    let config = chat_config(url, model, prompt, key.as_deref())?;
    // Disable the user's curlrc so redirects, verbose logging, or an alternate
    // protocol cannot be enabled implicitly for a request containing credentials.
    let output = run_process(
        Command::new("curl")
            .args([
                "--disable",
                "--silent",
                "--fail",
                "--globoff",
                "--proto",
                "=http,https",
                "--connect-timeout",
                "10",
                "--max-time",
                "58",
                "--config",
                "-",
            ])
            .env_remove("RCRS_TUTORIAL_API_KEY")
            .current_dir(cwd),
        config.as_bytes(),
        TIMEOUT,
    )
    .map_err(|error| format!("The chat coach could not run curl. {error}"))?;
    let bytes = response(
        output,
        "The chat request",
        "Check the URL, model, and credentials.",
    )?;
    chat_reply(&bytes)
}

fn chat_config(url: &str, model: &str, prompt: &str, key: Option<&str>) -> Result<String, String> {
    let loopback = validate_url(url)?;
    if model.trim().is_empty() {
        return Err("Set a model for the chat coach.".into());
    }
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "stream": false,
        "max_tokens": 1024
    });
    let mut config = String::from("header = \"Content-Type: application/json\"\n");
    if loopback {
        config.push_str("noproxy = \"*\"\n");
    }
    if let Some(key) = key {
        if !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("RCRS_TUTORIAL_API_KEY must be a single bearer token.".into());
        }
        config.push_str(&curl_option(
            "header",
            &format!("Authorization: Bearer {key}"),
        ));
    }
    config.push_str(&curl_option("url", url));
    config.push_str(&curl_option("data-raw", &body.to_string()));
    Ok(config)
}

fn validate_url(url: &str) -> Result<bool, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or("Set an HTTP(S) chat completion URL.")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains(['@', '\\'])
        || url.chars().any(char::is_whitespace)
        || url.chars().any(char::is_control)
    {
        return Err("Set a chat completion URL without embedded credentials.".into());
    }
    let loopback = ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
        authority.strip_prefix(host).is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix(':')
                    .is_some_and(|port| port.parse::<u16>().is_ok())
        })
    });
    match scheme {
        "https" => Ok(loopback),
        "http" if loopback => Ok(true),
        _ => Err("Use HTTPS for a remote chat endpoint, or HTTP on localhost.".into()),
    }
}

fn curl_option(name: &str, value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{name} = \"{escaped}\"\n")
}

fn chat_reply(bytes: &[u8]) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Reply {
        choices: Vec<Choice>,
    }

    #[derive(Deserialize)]
    struct Choice {
        message: Message,
    }

    #[derive(Deserialize)]
    struct Message {
        content: Option<String>,
    }

    let reply: Reply =
        serde_json::from_slice(bytes).map_err(|_| "Expected a chat completion JSON response.")?;
    let answer = reply
        .choices
        .into_iter()
        .next()
        .and_then(|choice| choice.message.content)
        .ok_or("The chat response did not contain answer text.")?;
    let answer = answer.trim().to_owned();
    if answer.is_empty() {
        return Err("The coach returned an empty response.".into());
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_credentials_and_body_are_single_lines_in_stdin_config() {
        let config = chat_config(
            "http://127.0.0.1:8080/v1/chat/completions",
            "example",
            "Try \"one\"\nwith a slash \\ and 'quote'",
            Some("example-token"),
        )
        .unwrap();

        let mut lines = config.lines();
        assert_eq!(
            lines.next(),
            Some("header = \"Content-Type: application/json\"")
        );
        assert_eq!(lines.next(), Some("noproxy = \"*\""));
        assert_eq!(
            lines.next(),
            Some("header = \"Authorization: Bearer example-token\"")
        );
        assert_eq!(
            lines.next(),
            Some("url = \"http://127.0.0.1:8080/v1/chat/completions\"")
        );
        let encoded = lines.next().unwrap().strip_prefix("data-raw = ").unwrap();
        let body: String = serde_json::from_str(encoded).unwrap();
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["model"], "example");
        assert_eq!(
            body["messages"][0]["content"],
            "Try \"one\"\nwith a slash \\ and 'quote'"
        );
        assert!(lines.next().is_none());
        assert!(chat_config("https://example.test", "model", "q", Some("x\ny")).is_err());
    }

    #[test]
    fn plain_http_is_limited_to_unambiguous_loopback_addresses() {
        for url in [
            "http://localhost/v1/chat/completions",
            "http://127.0.0.1:8080/v1/chat/completions",
            "http://[::1]:8080/v1/chat/completions",
        ] {
            assert_eq!(validate_url(url), Ok(true), "{url}");
        }
        assert_eq!(validate_url("https://example.test/chat"), Ok(false));
        for url in [
            "http://localhost.example.test/chat",
            "http://localhost@remote.test/chat",
            "http://localhost\\@remote.test/chat",
            "http://127.0.0.1:bad/chat",
            "file:///privacy",
            "https:///no-authority",
        ] {
            assert!(validate_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn coach_accepts_answer_text_and_ignores_tool_calls() {
        assert_eq!(
            chat_reply(
                br#"{"choices":[{"message":{"content":"  Hello learner  ","tool_calls":[]}}]}"#
            ),
            Ok("Hello learner".to_owned())
        );
        assert!(
            chat_reply(br#"{"choices":[{"message":{"content":null,"tool_calls":[{}]}}]}"#).is_err()
        );
        assert!(chat_reply(br#"{"error":{"message":"denied"}}"#).is_err());
    }

    #[test]
    fn command_receives_prompt_on_stdin_and_returns_stdout() {
        let coach = Coach::Command(vec![OsString::from("/bin/cat")]);
        assert_eq!(
            coach.ask(Path::new("/"), "  hello learner\n"),
            Ok("hello learner".to_owned())
        );
    }
}

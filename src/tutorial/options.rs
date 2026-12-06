use super::{Coach, Track};
use std::ffi::{OsStr, OsString};

pub(super) const USAGE: &str =
    "tutorial [beginner | experienced] [--coach codex | claude | llama | chat]
  --model NAME       Set the model for llama.cpp or another chat endpoint
  --url URL          Set the full OpenAI-compatible chat-completions URL
  --coach-command PROGRAM [ARG ...]
                     Read the prompt from stdin and return text on stdout
  --no-coach         Run without a configured coach";

pub(super) struct Options {
    pub track: Option<Track>,
    pub coach: Option<Coach>,
}

impl Options {
    pub fn parse(args: &[OsString], configured: Option<Vec<OsString>>) -> Result<Self, String> {
        let mut track = None;
        let mut chosen = None;
        let mut model = None;
        let mut url = None;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("beginner") if track.is_none() => track = Some(Track::Beginner),
                Some("experienced") if track.is_none() => track = Some(Track::Experienced),
                Some("--coach") if chosen.is_none() => {
                    let name = args.next().ok_or("--coach requires a name")?;
                    chosen = Some(vec![name.clone()]);
                }
                Some("--no-coach") if chosen.is_none() => chosen = Some(Vec::new()),
                Some("--coach-command") if chosen.is_none() => {
                    let mut command = vec!["command".into()];
                    command.extend(args.cloned());
                    chosen = Some(command);
                    break;
                }
                Some("--model") if model.is_none() => {
                    model = Some(args.next().ok_or("--model requires a name")?)
                }
                Some("--url") if url.is_none() => {
                    url = Some(args.next().ok_or("--url requires a URL")?)
                }
                _ => {
                    return Err(format!(
                        "unexpected tutorial argument {}",
                        arg.to_string_lossy()
                    ));
                }
            }
        }
        let configured = chosen
            .or(configured)
            .or_else(|| std::env::var_os("RCRS_TUTORIAL_COACH").map(|name| vec![name]));
        let coach = parse_coach(&configured.unwrap_or_default(), model, url)?;
        Ok(Self { track, coach })
    }
}

fn parse_coach(
    words: &[OsString],
    model: Option<&OsString>,
    url: Option<&OsString>,
) -> Result<Option<Coach>, String> {
    let name = words.first().and_then(|word| word.to_str());
    let endpoint = matches!(name, Some("llama" | "chat"));
    if !endpoint && (model.is_some() || url.is_some()) {
        return Err("--model and --url require a llama or chat coach".into());
    }
    let text = |value: Option<&OsString>, env: &str| {
        value
            .and_then(|word| word.to_str().map(str::to_owned))
            .or_else(|| std::env::var(env).ok())
            .filter(|word| !word.is_empty())
    };
    Ok(match words {
        [] => None,
        [name] if name == "codex" => Some(Coach::Codex),
        [name] if name == "claude" => Some(Coach::Claude),
        [name, fields @ ..] if name == "llama" || name == "chat" => {
            let (configured_model, configured_url) = if name == "llama" {
                (fields.first(), fields.get(1))
            } else {
                (fields.get(1), fields.first())
            };
            if fields.len() > 2 {
                return Err("too many coach settings".into());
            }
            let model = text(model.or(configured_model), "RCRS_TUTORIAL_MODEL")
                .ok_or("set a coach model with --model NAME")?;
            let url = text(url.or(configured_url), "RCRS_TUTORIAL_URL")
                .or_else(|| {
                    (name == "llama").then(|| "http://127.0.0.1:8080/v1/chat/completions".into())
                })
                .ok_or("set the chat endpoint with --url URL")?;
            Some(Coach::Chat { url, model })
        }
        [name, command @ ..]
            if name == "command" && command.first().is_some_and(|word| word != OsStr::new("")) =>
        {
            Some(Coach::Command(command.to_vec()))
        }
        _ => return Err("choose a codex, claude, llama, chat, or command coach".into()),
    })
}

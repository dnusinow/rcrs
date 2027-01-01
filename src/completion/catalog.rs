//! Host interface for the bundled rcrs completion scripts.
mod manuals;
mod pytest;
mod ssh_config;
mod unix_options;

use super::{Candidate, Context, Environment, Position, Suffix, paths, provider};
use crate::core::{Dialect, Shell};
use crate::data::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::process::Command;
use std::rc::Rc;

const GIT: &[u8] = include_bytes!("catalog/git.rc");
const BD: &[u8] = include_bytes!("catalog/bd.rc");
const FLAWS: &[u8] = include_bytes!("catalog/flaws.rc");
const GH: &[u8] = include_bytes!("catalog/gh.rc");
const TERRAFORM: &[u8] = include_bytes!("catalog/terraform.rc");
const DOCKER: &[u8] = include_bytes!("catalog/docker.rc");
const CARGO: &[u8] = include_bytes!("catalog/cargo.rc");
const BREW: &[u8] = include_bytes!("catalog/brew.rc");
const PYTHON: &[u8] = include_bytes!("catalog/python.rc");
const UV: &[u8] = include_bytes!("catalog/uv.rc");
const IPYTHON: &[u8] = include_bytes!("catalog/ipython.rc");
const PIP: &[u8] = include_bytes!("catalog/pip.rc");
const JUPYTER: &[u8] = include_bytes!("catalog/jupyter.rc");
const PYTEST: &[u8] = include_bytes!("catalog/pytest.rc");
const POETRY: &[u8] = include_bytes!("catalog/poetry.rc");
const PIPX: &[u8] = include_bytes!("catalog/pipx.rc");
const CONDA: &[u8] = include_bytes!("catalog/conda.rc");
const PYENV: &[u8] = include_bytes!("catalog/pyenv.rc");
const RUFF: &[u8] = include_bytes!("catalog/ruff.rc");
const PRE_COMMIT: &[u8] = include_bytes!("catalog/pre-commit.rc");
const SSH: &[u8] = include_bytes!("catalog/ssh.rc");
const RCRS: &[u8] = include_bytes!("catalog/rcrs.rc");
const TMUX: &[u8] = include_bytes!("catalog/tmux.rc");
const RUSTUP: &[u8] = include_bytes!("catalog/rustup.rc");
const UNIX: &[u8] = include_bytes!("catalog/unix.rc");
const STATIC: &[u8] = include_bytes!("catalog/static.rc");

fn script(ctx: &Context) -> Option<&'static [u8]> {
    if ctx.position != Position::Argument {
        return None;
    }
    match ctx.command.as_deref()? {
        "bd" => Some(BD),
        "flaws" => Some(FLAWS),
        "gh" => Some(GH),
        "terraform" => Some(TERRAFORM),
        "docker" => Some(DOCKER),
        "cargo" => Some(CARGO),
        "brew" => Some(BREW),
        "python" | "python3" => Some(PYTHON),
        "uv" | "uvx" => Some(UV),
        "ipython" | "ipython3" => Some(IPYTHON),
        "pip" | "pip3" => Some(PIP),
        "jupyter" => Some(JUPYTER),
        "pytest" | "py.test" => Some(PYTEST),
        "poetry" => Some(POETRY),
        "pipx" => Some(PIPX),
        "conda" | "mamba" | "micromamba" => Some(CONDA),
        "pyenv" => Some(PYENV),
        "ruff" => Some(RUFF),
        "pre-commit" => Some(PRE_COMMIT),
        "git" => Some(GIT),
        "rcrs" => Some(RCRS),
        "tmux" => Some(TMUX),
        "rustup" => Some(RUSTUP),
        "ssh" | "scp" => Some(SSH),
        "kubectl" | "npm" | "apt" | "dnf" => Some(STATIC),
        command => unix_utility(command).map(|_| UNIX),
    }
}

fn unix_utility(command: &str) -> Option<&str> {
    let name = command.rsplit('/').next()?;
    if matches!(name, "man" | "less" | "most") {
        return Some(name);
    }
    let name = if name == "nawk" { "awk" } else { name };
    let name = name
        .strip_prefix('g')
        .filter(|_| name != "grep")
        .unwrap_or(name);
    match name {
        "ls" | "cp" | "mv" | "rm" | "mkdir" | "cat" | "grep" | "find" | "sed" | "sort" | "head"
        | "tail" | "wc" | "du" | "df" | "chmod" | "ln" | "touch" | "cut" | "uniq" | "perl"
        | "awk" | "jq" | "xattr" => Some(name),
        _ => None,
    }
}

pub(super) fn is_dynamic(ctx: &Context) -> bool {
    ctx.position == Position::Argument
        && ctx.command.as_deref().is_some_and(|command| {
            matches!(
                command,
                "bd" | "brew"
                    | "cargo"
                    | "docker"
                    | "flaws"
                    | "gh"
                    | "git"
                    | "scp"
                    | "ssh"
                    | "terraform"
                    | "tmux"
                    | "rustup"
                    | "conda"
                    | "mamba"
                    | "micromamba"
                    | "ipython"
                    | "ipython3"
                    | "jupyter"
                    | "pip"
                    | "pip3"
                    | "pipx"
                    | "poetry"
                    | "py.test"
                    | "pytest"
                    | "pyenv"
                    | "uv"
                    | "uvx"
            ) || unix_utility(command) == Some("man")
                || (unix_utility(command).is_some_and(|utility| {
                    !matches!(utility, "perl" | "jq" | "xattr" | "less" | "most")
                }) && (ctx.prefix.starts_with('-')
                    || ctx
                        .arguments
                        .iter()
                        .any(|argument| argument.starts_with('-'))))
        })
}

pub(super) struct Output {
    pub candidates: Vec<Candidate>,
    pub fallback: bool,
    pub category: Option<String>,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            candidates: Vec::new(),
            fallback: true,
            category: None,
        }
    }
}

pub(super) fn candidates(
    ctx: &Context,
    env: &Environment,
    home_path: bool,
    allow_dynamic: bool,
    allow_external: bool,
) -> Output {
    let Some(script) = script(ctx) else {
        return Output::default();
    };
    let utility = ctx.command.as_deref().and_then(unix_utility);
    let dynamic = is_dynamic(ctx);
    if !allow_dynamic && dynamic && utility.is_none() {
        return Output::default();
    }
    let mut shell =
        Shell::without_imported_functions(Dialect::Plan9Port, "rcrs-completion".into(), Vec::new());
    shell.set_structured_data(true);
    shell.deny_external_commands();
    shell.set_words(
        b"comp_command",
        ctx.command.iter().map(OsString::from).collect(),
    );
    if let Some(utility) = utility {
        shell.set_words(b"comp_utility", vec![utility.into()]);
        shell.set_words(b"comp_os", vec![std::env::consts::OS.into()]);
        shell.set_words(
            b"comp_probe",
            vec![
                if allow_external && dynamic {
                    "yes"
                } else {
                    "no"
                }
                .into(),
            ],
        );
    }
    shell.set_words(b"comp_prefix", vec![ctx.prefix.as_str().into()]);
    shell.set_words(
        b"comp_args",
        ctx.arguments.iter().map(OsString::from).collect(),
    );
    let candidates = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&candidates);
    let fallback = Rc::new(Cell::new(true));
    let use_fallback = Rc::clone(&fallback);
    let category = Rc::new(RefCell::new(None));
    let result_category = Rc::clone(&category);
    let env = env.clone();
    let ctx = ctx.clone();
    shell.set_builtin_handler(move |shell, words| {
        let (command, args) = words.split_first()?;
        let Value::String(command) = command.to_value() else {
            return None;
        };
        if !command.starts_with("comp-") {
            return None;
        }
        let args: Vec<_> = args
            .iter()
            .map(|word| match word.to_value() {
                Value::String(word) => Some(word),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let words: Vec<_> = args.iter().map(String::as_str).collect();
        let mut result = output.borrow_mut();
        let value = match (command.as_str(), words.as_slice()) {
            ("comp-group", [group, values @ ..]) => {
                result.extend(
                    values
                        .iter()
                        .filter(|value| value.starts_with(&ctx.prefix))
                        .map(|value| Candidate {
                            group: Some((*group).into()),
                            ..Candidate::word(*value)
                        }),
                );
                return Some(0);
            }
            ("comp-category", [category]) => {
                *result_category.borrow_mut() = Some((*category).into());
                return Some(0);
            }
            ("comp-item", [value, group, description, suffix]) => {
                let suffix = match *suffix {
                    "space" => Suffix::Space,
                    "slash" => Suffix::Slash,
                    "none" => Suffix::None,
                    _ => return Some(2),
                };
                if value.starts_with(&ctx.prefix) {
                    result.push(Candidate {
                        group: (!group.is_empty()).then(|| (*group).into()),
                        description: (!description.is_empty()).then(|| (*description).into()),
                        suffix,
                        ..Candidate::word(*value)
                    });
                }
                return Some(0);
            }
            ("comp-paths", []) => {
                result.extend(paths(&ctx, &env, home_path));
                return Some(0);
            }
            ("comp-unix-options", [utility, variant]) => {
                let completion = unix_options::complete(
                    utility,
                    variant,
                    &ctx,
                    &env,
                    home_path,
                    allow_dynamic,
                    allow_external,
                );
                result.extend(completion.candidates);
                use_fallback.set(completion.fallback);
                return Some(0);
            }
            ("comp-command-path", [program]) => vector(
                super::executable_path(program, &env)
                    .and_then(|path| path.into_os_string().into_string().ok()),
            ),
            ("comp-json-items", _) if !allow_external => return Some(0),
            (
                "comp-json-items",
                [
                    group,
                    value_field,
                    desc_field,
                    fallback_desc,
                    program,
                    args @ ..,
                ],
            ) => {
                for (value, description) in json_items(&env, value_field, desc_field, program, args)
                {
                    if value.starts_with(&ctx.prefix) {
                        let description =
                            description.filter(|text| !text.is_empty()).or_else(|| {
                                (!fallback_desc.is_empty()).then(|| (*fallback_desc).into())
                            });
                        result.push(Candidate {
                            group: (!group.is_empty()).then(|| (*group).into()),
                            description,
                            suffix: Suffix::Space,
                            ..Candidate::word(value)
                        });
                    }
                }
                return Some(0);
            }
            (
                "comp-run" | "comp-flaws" | "comp-json-field" | "comp-json-keys"
                | "comp-json-keys-at",
                _,
            ) if !allow_external => Value::Vector(Vec::new()),
            ("comp-run", [delimiter @ ("line" | "nul"), program, args @ ..]) => {
                let Some(program) = super::executable_path(program, &env) else {
                    shell.set_data_result(Value::Vector(Vec::new()));
                    return Some(0);
                };
                let mut command = Command::new(program);
                let path = std::env::join_paths(&env.path).ok()?;
                command.env("PATH", path).args(args);
                for entry in shell.variable(b"comp_env").unwrap_or_default() {
                    if let Some((name, value)) =
                        entry.to_str().and_then(|entry| entry.split_once('='))
                    {
                        command.env(name, value);
                    }
                }
                let output = provider::exchange(&mut command, &[], &env).unwrap_or_default();
                let separator = if *delimiter == "line" { b'\n' } else { 0 };
                vector(
                    output
                        .split(|&byte| byte == separator)
                        .filter(|word| !word.is_empty())
                        .filter_map(|word| std::str::from_utf8(word).ok()),
                )
            }
            ("comp-pytest-markers", []) => vector(pytest::markers(&env.cwd)),
            ("comp-ssh-config", [] | [_]) => {
                vector(ssh_config::host_patterns(&env, words.first().copied()))
            }
            ("comp-flaws", [state]) => vector(flaws_instances(&env, state)),
            ("comp-trim", [text]) => Value::String(text.trim().into()),
            ("comp-first-field", [text]) => {
                Value::String(text.split_whitespace().next().unwrap_or_default().into())
            }
            ("comp-json-field", [field, program, args @ ..]) => {
                vector(json_field(&env, field, program, args))
            }
            ("comp-json-keys", [program, args @ ..]) => vector(json_keys(&env, program, args)),
            ("comp-json-keys-at", [field, program, args @ ..]) => {
                vector(json_keys_at(&env, field, program, args))
            }
            ("comp-drop-prefix", [prefix, text]) => {
                Value::String(text.strip_prefix(prefix).unwrap_or(text).into())
            }
            ("comp-drop-suffix", [suffix, text]) => {
                Value::String(text.strip_suffix(suffix).unwrap_or(text).into())
            }
            ("comp-split-first", [separator, text]) => vector(
                text.split_once(separator)
                    .map_or(vec![*text], |(a, b)| vec![a, b]),
            ),
            ("comp-split-last", [separator, text]) => vector(
                text.rsplit_once(separator)
                    .map_or(vec![*text], |(a, b)| vec![a, b]),
            ),
            ("comp-characters", [text]) => vector(text.chars().map(|ch| ch.to_string())),
            ("comp-glob-prefix", [text]) => {
                let mut escaped = String::new();
                for ch in text.chars() {
                    if "\\*?[]".contains(ch) {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                Value::String(escaped)
            }
            ("comp-clean-word", [text]) => {
                return Some(i32::from(
                    text.chars().any(|ch| ch.is_whitespace() || ch.is_control()),
                ));
            }
            _ => return Some(2),
        };
        shell.set_data_result(value);
        Some(0)
    });
    let status = shell.run(script);
    if !matches!(status, Ok(0)) {
        return Output::default();
    }
    Output {
        candidates: std::mem::take(&mut *candidates.borrow_mut()),
        fallback: fallback.get(),
        category: category.borrow_mut().take(),
    }
}

fn vector(values: impl IntoIterator<Item = impl Into<String>>) -> Value {
    Value::Vector(
        values
            .into_iter()
            .map(|word| Value::String(word.into()))
            .collect(),
    )
}

fn flaws_instances(env: &Environment, state: &str) -> Vec<String> {
    let Some(program) = super::executable_path("flaws", env) else {
        return Vec::new();
    };
    let mut command = Command::new(program);
    let Ok(path) = std::env::join_paths(&env.path) else {
        return Vec::new();
    };
    command.env("PATH", path).args(["list", "--json"]);
    let Ok(output) = provider::exchange(&mut command, &[], env) else {
        return Vec::new();
    };
    let Ok(value) = crate::data::parse("json", &output) else {
        return Vec::new();
    };
    let instances = match value {
        Value::Vector(instances) => instances,
        Value::Dict(mut fields) => {
            let Some(index) = fields
                .iter()
                .position(|(key, value)| key == "instances" && matches!(value, Value::Vector(_)))
            else {
                return Vec::new();
            };
            let (_, Value::Vector(instances)) = fields.remove(index) else {
                unreachable!();
            };
            instances
        }
        _ => return Vec::new(),
    };
    let mut names = BTreeSet::new();
    for instance in instances {
        let Value::Dict(fields) = instance else {
            continue;
        };
        let name = fields.iter().find_map(|(key, value)| {
            (key == "name").then(|| match value {
                Value::String(name) => Some(name.clone()),
                _ => None,
            })?
        });
        let instance_state = fields.iter().find_map(|(key, value)| {
            (key == "state").then_some(match value {
                Value::String(state) => Some(state.as_str()),
                _ => None,
            })?
        });
        if let (Some(name), Some(instance_state)) = (name, instance_state)
            && (state == "any" || state == instance_state)
        {
            names.insert(name);
        }
    }
    names.into_iter().collect()
}

fn command_output(env: &Environment, program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new(super::executable_path(program, env)?);
    let path = std::env::join_paths(&env.path).ok()?;
    command.env("PATH", path).args(args);
    provider::exchange(&mut command, &[], env).ok()
}

fn json_field(env: &Environment, field: &str, program: &str, args: &[&str]) -> Vec<String> {
    let Some(output) = command_output(env, program, args) else {
        return Vec::new();
    };
    let Ok(value) = crate::data::parse("json", &output) else {
        return Vec::new();
    };
    let path: Vec<_> = field.split('.').collect();
    let mut values = Vec::new();
    collect_json_field(&value, &path, &mut values);
    values.sort();
    values.dedup();
    values
}

fn collect_json_field(value: &Value, path: &[&str], output: &mut Vec<String>) {
    if let Value::Vector(values) = value {
        for value in values {
            collect_json_field(value, path, output);
        }
        return;
    }
    if let Some((field, rest)) = path.split_first() {
        if let Value::Dict(fields) = value
            && let Some((_, value)) = fields.iter().find(|(key, _)| key == field)
        {
            collect_json_field(value, rest, output);
        }
        return;
    }
    match value {
        Value::String(value) | Value::Number(value) => output.push(value.clone()),
        _ => {}
    }
}

fn json_items(
    env: &Environment,
    value_field: &str,
    desc_field: &str,
    program: &str,
    args: &[&str],
) -> Vec<(String, Option<String>)> {
    let Some(output) = command_output(env, program, args) else {
        return Vec::new();
    };
    let Ok(Value::Vector(items)) = crate::data::parse("json", &output) else {
        return Vec::new();
    };
    let field_text = |fields: &[(String, Value)], name: &str| -> Option<String> {
        fields.iter().find_map(|(key, value)| {
            (key == name).then(|| match value {
                Value::String(text) | Value::Number(text) => Some(text.clone()),
                _ => None,
            })?
        })
    };
    let mut pairs = Vec::new();
    for item in items {
        let Value::Dict(fields) = item else {
            continue;
        };
        let Some(value) = field_text(&fields, value_field) else {
            continue;
        };
        let description = (!desc_field.is_empty())
            .then(|| field_text(&fields, desc_field))
            .flatten()
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|text| !text.is_empty());
        pairs.push((value, description));
    }
    pairs
}

fn json_keys(env: &Environment, program: &str, args: &[&str]) -> Vec<String> {
    let Some(output) = command_output(env, program, args) else {
        return Vec::new();
    };
    let Ok(Value::Dict(fields)) = crate::data::parse("json", &output) else {
        return Vec::new();
    };
    fields.into_iter().map(|(key, _)| key).collect()
}

fn json_keys_at(env: &Environment, field: &str, program: &str, args: &[&str]) -> Vec<String> {
    let Some(output) = command_output(env, program, args) else {
        return Vec::new();
    };
    let Ok(value) = crate::data::parse("json", &output) else {
        return Vec::new();
    };
    let mut current = &value;
    for segment in field.split('.') {
        let Value::Dict(fields) = current else {
            return Vec::new();
        };
        let Some((_, value)) = fields.iter().find(|(key, _)| key == segment) else {
            return Vec::new();
        };
        current = value;
    }
    let Value::Dict(fields) = current else {
        return Vec::new();
    };
    fields.iter().map(|(key, _)| key.clone()).collect()
}

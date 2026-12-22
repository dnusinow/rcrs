//! Native interpretation of the option and argument data ported from Zsh.
use super::{Output, candidates, manuals};
use crate::completion::{Candidate, Context, Environment, Suffix, commands, paths};
use std::collections::BTreeSet;
use std::fs;

const DEFINITIONS: &str = include_str!("unix-options.tsv");

struct OptionSpec<'a> {
    name: &'a str,
    arity: &'a str,
    repeat: bool,
    excludes: &'a str,
    action: &'a str,
    description: &'a str,
}

fn options(utility: &str, variant: &str) -> Vec<OptionSpec<'static>> {
    DEFINITIONS
        .lines()
        .skip_while(|line| {
            line.strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
                != Some(utility)
        })
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| {
            let [variants, name, arity, repeat, excludes, action, description] =
                line.splitn(7, '\t').collect::<Vec<_>>().try_into().ok()?;
            variants
                .split(',')
                .any(|value| value == variant)
                .then_some(OptionSpec {
                    name,
                    arity,
                    repeat: repeat == "yes",
                    excludes,
                    action,
                    description,
                })
        })
        .collect()
}

fn contextual(candidates: Vec<Candidate>) -> Output {
    Output {
        candidates,
        fallback: false,
        category: None,
    }
}

fn described(value: &str, group: &str, description: &str) -> Candidate {
    Candidate {
        group: Some(group.into()),
        description: (!description.is_empty() && description != "-").then(|| description.into()),
        ..Candidate::word(value)
    }
}

fn list(values: impl IntoIterator<Item = impl AsRef<str>>, group: &str) -> Vec<Candidate> {
    values
        .into_iter()
        .map(|value| described(value.as_ref(), group, ""))
        .collect()
}

fn argument_candidates(
    action: &str,
    ctx: &Context,
    env: &Environment,
    home_path: bool,
) -> Vec<Candidate> {
    match action {
        "@paths" => paths(ctx, env, home_path),
        "@perl-script" => paths(ctx, env, home_path)
            .into_iter()
            .filter(|candidate| {
                candidate.suffix == Suffix::Slash
                    || [".pl", ".pm", ".PL", ".t"]
                        .iter()
                        .any(|extension| candidate.value.ends_with(extension))
            })
            .collect(),
        "@directories" | "@manual-path" => paths(ctx, env, home_path)
            .into_iter()
            .filter(|candidate| candidate.suffix == Suffix::Slash)
            .collect(),
        "@types" => [
            ("b", "Block device"),
            ("c", "Character device"),
            ("d", "Directory"),
            ("f", "Regular file"),
            ("l", "Symbolic link"),
            ("p", "Named pipe"),
            ("s", "Socket"),
        ]
        .into_iter()
        .map(|(value, description)| described(value, "file types", description))
        .collect(),
        "@dates" => [
            ("%F", "ISO date"),
            ("%T", "24-hour time"),
            ("%Y", "Four-digit year"),
            ("%m", "Month number"),
            ("%d", "Day of month"),
            ("%H", "Hour"),
            ("%M", "Minute"),
            ("%S", "Second"),
            ("%z", "UTC offset"),
        ]
        .into_iter()
        .map(|(value, description)| described(value, "date formats", description))
        .collect(),
        "@modes" => list(
            [
                "u+", "u-", "u=", "g+", "g-", "g=", "o+", "o-", "o=", "a+", "a-", "a=",
            ]
            .into_iter()
            .flat_map(|prefix| {
                ["r", "w", "x", "rx", "rw", "rwx", "X", "s", "t"]
                    .map(move |suffix| format!("{prefix}{suffix}"))
            }),
            "permissions",
        ),
        "@sed" => [
            ("d", "Delete pattern space"),
            ("p", "Print pattern space"),
            ("n", "Read the next input line"),
            ("q", "Quit"),
            ("s/", "Substitute a regular expression"),
            ("y/", "Transliterate characters"),
        ]
        .into_iter()
        .map(|(value, description)| {
            let mut candidate = described(value, "sed commands", description);
            if value.ends_with('/') {
                candidate.suffix = Suffix::None;
            }
            candidate
        })
        .collect(),
        "@users" | "@groups" => {
            let file = if action == "@users" {
                "/etc/passwd"
            } else {
                "/etc/group"
            };
            let entries = fs::read_to_string(file).unwrap_or_default();
            list(
                entries.lines().filter_map(|line| {
                    line.split_once(':')
                        .map(|(name, _)| name)
                        .filter(|name| !name.starts_with('#'))
                }),
                if action == "@users" {
                    "users"
                } else {
                    "groups"
                },
            )
        }
        "@fstypes" => {
            let filesystems = fs::read_to_string("/proc/filesystems").unwrap_or_default();
            list(
                [
                    "apfs", "hfs", "msdos", "exfat", "ext2", "ext3", "ext4", "nfs", "smbfs",
                    "tmpfs", "ufs", "xfs", "zfs",
                ]
                .into_iter()
                .chain(
                    filesystems
                        .lines()
                        .filter_map(|line| line.split_whitespace().last()),
                ),
                "file systems",
            )
        }
        "@command" | "@pager" => commands(env),
        "@manual-sections" => manuals::sections(&ctx.prefix),
        "@value" | "" => Vec::new(),
        _ if action.starts_with("@comma ") => {
            let (head, _) = ctx
                .prefix
                .rsplit_once(',')
                .map_or(("", ctx.prefix.as_str()), |(head, tail)| {
                    (&ctx.prefix[..head.len() + 1], tail)
                });
            let used = head.split(',');
            list(
                action["@comma ".len()..]
                    .split_whitespace()
                    .filter(|word| !used.clone().any(|used| used == *word))
                    .map(|word| format!("{head}{word}")),
                "values",
            )
        }
        _ => list(action.split_whitespace(), "values"),
    }
}

fn option_word<'a>(
    utility: &str,
    word: &'a str,
    options: &'a [OptionSpec<'a>],
) -> Vec<(&'a OptionSpec<'a>, Option<&'a str>)> {
    let (name, value) = word
        .split_once('=')
        .map_or((word, None), |(name, value)| (name, Some(value)));
    if let Some(spec) = options.iter().find(|spec| spec.name == name) {
        if spec.arity == "separate" && value.is_some() {
            return Vec::new();
        }
        return vec![(spec, value)];
    }
    if utility == "find" || word.starts_with("--") || !word.starts_with('-') {
        return Vec::new();
    }
    let mut specs = Vec::new();
    for (offset, letter) in word[1..].char_indices() {
        let Some(spec) = options.iter().find(|spec| {
            spec.name.starts_with('-')
                && spec.name[1..].starts_with(letter)
                && spec.name.len() == 1 + letter.len_utf8()
        }) else {
            break;
        };
        let tail = &word[1 + offset + letter.len_utf8()..];
        if spec.arity == "separate" && !tail.is_empty() {
            break;
        }
        if spec.arity == "flag" {
            specs.push((spec, None));
        } else {
            specs.push((spec, (!tail.is_empty()).then_some(tail)));
            break;
        }
    }
    specs
}

pub(super) fn complete(
    utility: &str,
    variant: &str,
    ctx: &Context,
    env: &Environment,
    home_path: bool,
    allow_dynamic: bool,
    allow_external: bool,
) -> Output {
    let specs = options(utility, variant);
    let mut seen = BTreeSet::new();
    let mut pending = None::<std::str::Split<'_, char>>;
    let mut operand_count = 0;
    let mut manual = manuals::Search::default();
    let options_before_operands = matches!(utility, "perl" | "xattr" | "less");
    let mut end_options = false;
    let mut args = ctx.arguments.iter();
    while let Some(word) = args.next() {
        if let Some(action) = pending.as_mut().and_then(Iterator::next) {
            manual.option(action, word);
            continue;
        }
        if word == "--" && !end_options {
            end_options = true;
            continue;
        }
        if !end_options && matches!(utility, "less" | "most") && word.starts_with('+') {
            continue;
        }
        let matched = if end_options || (options_before_operands && operand_count > 0) {
            Vec::new()
        } else {
            option_word(utility, word, &specs)
        };
        if matched.is_empty() {
            operand_count += 1;
            if utility == "man" {
                manual.operand(word);
            }
        }
        for (spec, attached) in matched {
            seen.insert(spec.name);
            if spec.action == "@command" {
                let mut nested = Vec::new();
                let terminator = args.by_ref().find(|word| {
                    if *word == ";"
                        || (*word == "+" && nested.last().is_some_and(|word| word == "{}"))
                    {
                        return true;
                    }
                    nested.push((*word).clone());
                    false
                });
                if terminator.is_none() {
                    return nested_command(
                        ctx,
                        env,
                        home_path,
                        allow_dynamic,
                        allow_external,
                        nested,
                    );
                }
            } else if matches!(spec.arity, "required" | "separate") {
                let mut actions = spec.action.split('|');
                if let Some(value) = attached
                    && let Some(action) = actions.next()
                {
                    manual.option(action, value);
                }
                pending = Some(actions);
            }
        }
    }

    if let Some(action) = pending.and_then(|mut actions| actions.next()) {
        return contextual(argument_candidates(action, ctx, env, home_path));
    }
    if utility == "xattr" {
        let literal_operands = if seen.contains("-w") {
            2
        } else {
            usize::from(seen.contains("-d") || seen.contains("-p"))
        };
        if operand_count < literal_operands
            && (end_options || operand_count > 0 || !ctx.prefix.starts_with('-'))
        {
            return contextual(Vec::new());
        }
    }
    if options_before_operands && operand_count > 0 {
        return Output::default();
    }
    let jq_filter_file = utility == "jq" && (seen.contains("-f") || seen.contains("--from-file"));
    if utility == "jq"
        && (operand_count > 0 || jq_filter_file)
        && (seen.contains("--args") || seen.contains("--jsonargs"))
    {
        return contextual(Vec::new());
    }
    if !end_options {
        if ctx.prefix.starts_with('+') && matches!(utility, "less" | "most") {
            let commands: &[(&str, &str, Suffix)] = if utility == "less" {
                &[
                    ("+g", "Start at the first line", Suffix::Space),
                    ("+G", "Start at the end", Suffix::Space),
                    ("+F", "Follow appended data", Suffix::Space),
                    ("+/", "Start at a search match", Suffix::None),
                ]
            } else {
                &[
                    ("+/", "Start at a search match", Suffix::None),
                    ("+s", "Enable secure mode", Suffix::Space),
                    ("+u", "Force UTF-8 mode", Suffix::Space),
                    ("+d", "Enable interactive file deletion", Suffix::Space),
                ]
            };
            return contextual(
                commands
                    .iter()
                    .map(|(word, description, suffix)| Candidate {
                        suffix: *suffix,
                        ..described(word, "startup commands", description)
                    })
                    .collect(),
            );
        }
        let active = option_word(utility, &ctx.prefix, &specs);
        for (spec, attached) in &active {
            if spec.arity != "flag"
                && let Some(attached) = attached
            {
                let prefix_len = ctx.prefix.len() - attached.len();
                let mut value_ctx = ctx.clone();
                value_ctx.prefix = (*attached).into();
                let action = spec.action.split('|').next().unwrap_or_default();
                let mut values = argument_candidates(action, &value_ctx, env, false);
                for candidate in &mut values {
                    candidate.value.insert_str(0, &ctx.prefix[..prefix_len]);
                }
                return contextual(values);
            }
        }
        if ctx.prefix.starts_with('-') {
            let cluster = utility != "find"
                && !ctx.prefix.starts_with("--")
                && active.len() > 1
                && active.len() == ctx.prefix[1..].chars().count()
                && active.iter().all(|(spec, _)| spec.arity == "flag");
            if cluster {
                seen.extend(active.iter().map(|(spec, _)| spec.name));
            }
            let result = specs
                .iter()
                .filter(|spec| {
                    (spec.repeat || !seen.contains(spec.name))
                        && !spec
                            .excludes
                            .split_whitespace()
                            .any(|name| seen.contains(name))
                        && !specs.iter().any(|used| {
                            seen.contains(used.name)
                                && used
                                    .excludes
                                    .split_whitespace()
                                    .any(|name| name == spec.name)
                        })
                })
                .filter(|spec| {
                    !cluster || (spec.name.starts_with('-') && spec.name[1..].chars().count() == 1)
                })
                .map(|spec| {
                    let group =
                        if utility == "find" && spec.name.len() > 2 && !spec.name.starts_with("--")
                        {
                            "predicates and actions"
                        } else {
                            "options"
                        };
                    let mut candidate = described(spec.name, group, spec.description);
                    if cluster {
                        candidate.value.replace_range(..1, &ctx.prefix);
                    }
                    candidate
                })
                .collect();
            return contextual(result);
        }
    }

    if utility == "man" {
        if ["-k", "-K", "--apropos", "--global-apropos"]
            .iter()
            .any(|flag| seen.contains(flag))
        {
            return contextual(Vec::new());
        }
        return manual.complete(
            ctx,
            env,
            home_path,
            allow_dynamic,
            allow_external,
            seen.contains("-l") || seen.contains("--local-file"),
        );
    }

    let inline_program = match utility {
        "perl" => ["-e", "-E"].iter().any(|option| seen.contains(option)),
        "awk" => ["-f", "--file", "-e", "--source", "-E", "--exec"]
            .iter()
            .any(|option| seen.contains(option)),
        "jq" => ["-f", "--from-file"]
            .iter()
            .any(|option| seen.contains(option)),
        _ => false,
    };
    let action = match utility {
        "perl" if !inline_program => "@perl-script",
        "awk" | "jq" if operand_count == 0 && !inline_program => "@value",
        "chmod" if operand_count == 0 && !seen.contains("--reference") => "@modes",
        "sed"
            if operand_count == 0
                && !["-e", "-f", "--expression", "--file"]
                    .iter()
                    .any(|flag| seen.contains(flag)) =>
        {
            "@sed"
        }
        "find"
            if !seen
                .iter()
                .any(|flag| flag.len() > 2 && !flag.starts_with("--")) =>
        {
            "@directories"
        }
        _ => return Output::default(),
    };
    contextual(argument_candidates(action, ctx, env, home_path))
}

fn nested_command(
    ctx: &Context,
    env: &Environment,
    home_path: bool,
    allow_dynamic: bool,
    allow_external: bool,
    words: Vec<String>,
) -> Output {
    let Some((command, arguments)) = words.split_first() else {
        return contextual(if ctx.prefix.contains('/') {
            paths(
                &Context {
                    position: crate::completion::Position::Command,
                    ..ctx.clone()
                },
                env,
                home_path,
            )
        } else {
            commands(env)
        });
    };
    let nested = Context {
        command: Some(command.clone()),
        arguments: arguments.to_vec(),
        ..ctx.clone()
    };
    let output = candidates(&nested, env, home_path, allow_dynamic, allow_external);
    if output.fallback && output.candidates.is_empty() {
        contextual(paths(&nested, env, home_path))
    } else {
        output
    }
}

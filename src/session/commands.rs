use super::keymap::BrowserAdapter;
use super::prompt_host;
use super::prompt_program::{Appearance, Input as PromptInput};
use super::theme_browser;
use super::{Session, configured_editor_mode, prompt_context};
use rcrs::core::{Argument, Shell};
use rcrs::data::Value;
use rcrs::editor::terminal_viewport;
use rcrs::themes::ThemeAction;
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, IsTerminal};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    /// Available in batch and session modes whenever structured data is enabled (`help`).
    NativeAny,
    /// Available in any interactive session, native or classic (`bind`, `complete`, `editor`, `theme`, `tutorial`).
    Session,
    /// Available in interactive sessions with structured data (`menu`).
    NativeSession,
    /// Available in interactive TTY sessions with structured data (`config`).
    NativeTerminalSession,
}

impl Availability {
    fn is_available(self, structured_data: bool, interactive: bool, terminal: bool) -> bool {
        match self {
            Self::NativeAny => structured_data,
            Self::Session => interactive,
            Self::NativeSession => structured_data && interactive,
            Self::NativeTerminalSession => structured_data && interactive && terminal,
        }
    }
}

struct HostCommand {
    name: &'static str,
    availability: Availability,
    dispatch: fn(&Session, &mut Shell, &[Argument], bool) -> Option<i32>,
}

const HOST_COMMANDS: &[HostCommand] = &[
    HostCommand {
        name: "config",
        availability: Availability::NativeTerminalSession,
        dispatch: dispatch_config,
    },
    HostCommand {
        name: "menu",
        availability: Availability::NativeSession,
        dispatch: dispatch_menu,
    },
    HostCommand {
        name: "theme",
        availability: Availability::Session,
        dispatch: dispatch_theme,
    },
    HostCommand {
        name: "complete",
        availability: Availability::Session,
        dispatch: dispatch_complete,
    },
    HostCommand {
        name: "bind",
        availability: Availability::Session,
        dispatch: dispatch_bind,
    },
    HostCommand {
        name: "editor",
        availability: Availability::Session,
        dispatch: dispatch_editor,
    },
    HostCommand {
        name: "tutorial",
        availability: Availability::Session,
        dispatch: dispatch_tutorial,
    },
    HostCommand {
        name: "help",
        availability: Availability::NativeAny,
        dispatch: dispatch_help,
    },
];

pub(crate) fn host_command_names(
    structured_data: bool,
    interactive: bool,
    terminal: bool,
) -> Vec<OsString> {
    HOST_COMMANDS
        .iter()
        .filter(|command| {
            command
                .availability
                .is_available(structured_data, interactive, terminal)
        })
        .map(|command| command.name.into())
        .collect()
}

pub(crate) fn install_batch(shell: &mut Shell) {
    if !shell.structured_data() {
        return;
    }
    shell.set_builtin_handler_names(host_command_names(true, false, false));
    shell.set_builtin_handler(|shell, args| {
        let [Argument::Word(name), rest @ ..] = args else {
            return None;
        };
        if name != "help" {
            return None;
        }
        let words = word_args(rest)?;
        Some(crate::help::command(shell, &words))
    });
}

pub(super) fn install_session(session: &Session, shell: &mut Shell, terminal: bool) {
    shell.set_builtin_handler_names(host_command_names(shell.structured_data(), true, terminal));
    let session = session.clone();
    shell.set_builtin_handler(move |shell, args| {
        let [Argument::Word(name), rest @ ..] = args else {
            return None;
        };
        let command_name = name.to_str()?;
        let command = HOST_COMMANDS
            .iter()
            .find(|entry| entry.name == command_name)?;
        (command.dispatch)(&session, shell, rest, terminal)
    });
}

fn word_args(args: &[Argument]) -> Option<Vec<OsString>> {
    args.iter()
        .map(|arg| match arg {
            Argument::Word(word) => Some(word.clone()),
            Argument::Value(_) => None,
        })
        .collect()
}

fn dispatch_config(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    terminal: bool,
) -> Option<i32> {
    if !shell.structured_data() || !terminal {
        return None;
    }
    if let Some(arguments) = word_args(rest) {
        let open = arguments.is_empty() || arguments.first().is_some_and(|arg| arg == "browse");
        let interactive = shell.is_standalone_command()
            && io::stdin().is_terminal()
            && io::stderr().is_terminal()
            && io::stdout().is_terminal();
        if open && interactive {
            if arguments.len() > 2 {
                eprintln!("config: usage: config browse [GROUP|KEY]");
                return Some(1);
            }
            let target = arguments.get(1).and_then(|arg| arg.to_str());
            return Some(match session.open_preferences(shell, target) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("config: {error}");
                    1
                }
            });
        }
    }
    Some(session.config_command(shell, rest))
}

fn dispatch_menu(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    if !shell.structured_data() {
        return None;
    }
    if let Some(Argument::Word(subcommand)) = rest.first() {
        if subcommand == "pick" {
            return Some(super::interactive_menu::menu_pick(
                session,
                shell,
                &rest[1..],
            ));
        }
        if subcommand == "step" {
            return Some(super::interactive_menu::menu_step(
                session,
                shell,
                &rest[1..],
            ));
        }
    }
    if let [
        Argument::Word(subcommand),
        Argument::Word(name),
        Argument::Value(layout),
    ] = rest
        && subcommand == "define"
    {
        return Some(
            match name
                .to_str()
                .ok_or_else(|| "expected a UTF-8 frontend name".into())
                .and_then(|name| session.menus.borrow_mut().define(name, layout))
            {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("menu: {error}");
                    1
                }
            },
        );
    }
    let arguments = word_args(rest)?;
    Some(match session.menus.borrow_mut().command(&arguments) {
        Ok(value) => {
            if let Some(value) = value {
                shell.set_data_result(value);
            }
            0
        }
        Err(error) => {
            eprintln!("menu: {error}");
            1
        }
    })
}

fn dispatch_theme(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    terminal: bool,
) -> Option<i32> {
    if let [
        Argument::Word(subcommand),
        Argument::Word(name),
        Argument::Value(layout),
    ] = rest
        && subcommand == "define"
    {
        if matches!(layout, Value::Vector(records) if records.iter().all(|record| {
            matches!(record, Value::String(_) | Value::Bytes(_))
        })) {
            return None;
        }
        return Some(
            match session.themes.borrow_mut().define_value(name, layout) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("theme: {error}");
                    1
                }
            },
        );
    }
    let arguments = word_args(rest)?;
    let colors = session.colors();
    let result = session.themes.borrow_mut().command(&arguments);
    Some(match result {
        Ok(ThemeAction::None) => 0,
        Ok(ThemeAction::Context) => {
            if !shell.structured_data() {
                eprintln!("theme: context requires rcrs structured data");
                return Some(1);
            }
            let mut context =
                prompt_context(shell, shell.status(), session.previous_duration.get());
            context.mode = configured_editor_mode(shell);
            let status_words = shell.variable(b"status").unwrap_or_default();
            let value = PromptInput {
                context: &context,
                status_words: &status_words,
                appearance: Appearance::new(shell, colors.capability, colors.no_color),
                viewport: terminal_viewport(),
                preview: false,
            }
            .value();
            shell.set_data_result(value);
            0
        }
        Ok(ThemeAction::Licenses(notices)) => {
            print!("{notices}");
            0
        }
        Ok(ThemeAction::List(names)) => {
            for name in names {
                println!("{name}");
            }
            0
        }
        Ok(ThemeAction::Browse(names)) => {
            if shell.is_subshell()
                || !terminal
                || !io::stdin().is_terminal()
                || !io::stderr().is_terminal()
            {
                eprintln!("theme: browse requires an interactive terminal");
                return Some(1);
            }
            let themes = session.themes.borrow().clone();
            let choice = theme_browser::choose(
                shell,
                &themes,
                &names,
                session.previous_duration.get(),
                colors.capability,
                colors.no_color,
                &session.keys,
            );
            if shell.exited() {
                return Some(shell.status());
            }
            match choice {
                Ok(Some(index)) => match session
                    .themes
                    .borrow_mut()
                    .command(&["use".into(), names[index].as_str().into()])
                {
                    Ok(_) => 0,
                    Err(error) => {
                        eprintln!("theme: {error}");
                        1
                    }
                },
                Ok(None) => 0,
                Err(error) => {
                    eprintln!("theme: {error}");
                    1
                }
            }
        }
        Ok(ThemeAction::Preview(name)) => {
            let theme = session.themes.borrow().get(&name).cloned();
            match theme {
                Some(theme) => prompt_host::preview_theme(
                    shell,
                    &name,
                    &theme,
                    session.previous_duration.get(),
                    colors.capability,
                    colors.no_color,
                ),
                None => 1,
            }
        }
        Err(message) => {
            eprintln!("theme: {message}");
            1
        }
    })
}

fn dispatch_complete(
    session: &Session,
    _shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    let arguments = word_args(rest)?;
    Some(match session.completions.borrow_mut().command(&arguments) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("complete: {error}");
            1
        }
    })
}

fn dispatch_bind(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    let arguments = word_args(rest)?;
    Some(match session.keys.command(shell, &arguments) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("bind: {error}");
            1
        }
    })
}

fn dispatch_editor(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    Some(match session.keys.editor(shell, rest) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("editor: {error}");
            1
        }
    })
}

fn dispatch_tutorial(
    _session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    let arguments = word_args(rest)?;
    Some(crate::tutorial::builtin(shell, &arguments))
}

fn dispatch_help(
    session: &Session,
    shell: &mut Shell,
    rest: &[Argument],
    _terminal: bool,
) -> Option<i32> {
    let arguments = word_args(rest)?;
    Some(crate::help::session_command(
        shell,
        &arguments,
        true,
        Some(&session.keys),
        |shell, topics, start| {
            let shared = RefCell::new(shell);
            let mut hooks = BrowserAdapter {
                keys: &session.keys,
                shell: &shared,
            };
            rcrs::editor::browse_help_from(topics, start, Some(&mut hooks))
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::{HOST_COMMANDS, host_command_names};
    use rcrs::core::{Dialect, Shell};
    use rcrs::help_catalog;
    use std::collections::BTreeSet;
    use std::ffi::OsString;

    #[test]
    fn host_commands_match_help_catalog_across_all_modes() {
        for structured_data in [true, false] {
            for interactive in [true, false] {
                let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
                shell.set_structured_data(structured_data);
                let catalog_names: BTreeSet<&'static str> =
                    help_catalog::commands(&shell, interactive)
                        .map(|doc| doc.name)
                        .collect();
                for command in HOST_COMMANDS {
                    let expected =
                        command
                            .availability
                            .is_available(structured_data, interactive, true);
                    assert_eq!(
                        catalog_names.contains(command.name),
                        expected,
                        "mismatch for {} (structured_data={structured_data}, interactive={interactive})",
                        command.name,
                    );
                }
            }
        }
    }

    #[test]
    fn host_command_names_omits_config_without_terminal_and_help_in_classic_mode() {
        let native_non_tty: BTreeSet<OsString> =
            host_command_names(true, true, false).into_iter().collect();
        assert!(!native_non_tty.contains(&OsString::from("config")));
        for name in [
            "menu", "theme", "complete", "bind", "editor", "tutorial", "help",
        ] {
            assert!(native_non_tty.contains(&OsString::from(name)), "{name}");
        }

        let classic_tty: BTreeSet<OsString> =
            host_command_names(false, true, true).into_iter().collect();
        for omitted in ["config", "menu", "help"] {
            assert!(!classic_tty.contains(&OsString::from(omitted)), "{omitted}");
        }
        for present in ["bind", "complete", "editor", "theme", "tutorial"] {
            assert!(classic_tty.contains(&OsString::from(present)), "{present}");
        }

        assert_eq!(
            host_command_names(true, false, false),
            vec![OsString::from("help")]
        );
        assert!(host_command_names(false, false, false).is_empty());
    }
}

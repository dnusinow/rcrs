use super::Session;
use super::capture::Capture;
use super::completion_worker::CompletionWorker;
use super::{picker, preferences};
use rcrs::completion::{Candidate, Context, Environment, Position};
use rcrs::core::Shell;
use rcrs::editor::{CategorizedCompletion, PickerKind};
use rcrs::themes::{FunctionRequest, PromptContext};
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct CompletionHost {
    picker_capture: Option<(Capture, Range<usize>)>,
}

impl CompletionHost {
    pub(super) fn complete_menu(
        &mut self,
        session: &Session,
        shell: &Shell,
        context: &PromptContext,
        source: &str,
        cursor: usize,
    ) -> Option<CategorizedCompletion> {
        let builtins = crate::help::builtin_names(shell, true);
        let options = rcrs::analysis::Options {
            dialect: shell.dialect(),
            rc_compat: !shell.structured_data(),
        };
        let mut functions: Vec<_> = shell
            .functions()
            .map(|name| OsStr::from_bytes(name).to_owned())
            .collect();
        let completion_context = rcrs::analysis::completion_context(source, cursor, options);
        if completion_context
            .as_ref()
            .is_some_and(|ctx| ctx.position == Position::Command)
        {
            let draft =
                rcrs::analysis::analyze(source.as_bytes(), options, rcrs::analysis::Input::Draft);
            functions.extend(
                draft
                    .symbols
                    .into_iter()
                    .filter(|symbol| symbol.kind == "function")
                    .map(|symbol| symbol.name.into()),
            );
        }
        let argument_choices =
            if shell.structured_data() && !functions.iter().any(|name| name == "config") {
                completion_context
                    .as_ref()
                    .and_then(|ctx| preference_completions(session, shell, ctx))
            } else {
                None
            };
        let environment = Environment {
            cwd: context.cwd.clone(),
            home: if shell.structured_data() {
                shell.home_path().ok().flatten().map(PathBuf::from)
            } else {
                context.home.clone()
            },
            path: shell.variable(b"path").unwrap_or_default(),
            functions,
            variables: shell
                .variables()
                .map(|name| OsStr::from_bytes(name).to_owned())
                .collect(),
            builtins,
            dialect: shell.dialect(),
            rc_compat: !shell.structured_data(),
            provider_timeout: None,
        };
        let registry = session.completions.borrow();
        if registry.needs_worker(source, cursor, &environment)
            && session
                .completion_worker
                .borrow_mut()
                .start(|| {
                    registry.complete_categorized_with_argument_choices(
                        source,
                        cursor,
                        &environment,
                        true,
                        argument_choices.as_deref(),
                    )
                })
                .is_ok()
        {
            return None;
        }
        registry.complete_categorized_with_argument_choices(
            source,
            cursor,
            &environment,
            false,
            argument_choices.as_deref(),
        )
    }

    pub(super) fn poll(
        &mut self,
        worker: &mut CompletionWorker,
    ) -> Option<Option<CategorizedCompletion>> {
        if let Some((capture, _)) = &mut self.picker_capture {
            let result = capture.poll_prompt()?;
            let (_, replace) = self.picker_capture.take().unwrap();
            return Some(
                result
                    .ok()
                    .and_then(|value| picker::provider_choices(value, replace))
                    .map(Into::into),
            );
        }
        worker.poll()
    }

    pub(super) fn picker_binding(shell: &Shell, words: &[OsString]) -> Option<OsString> {
        let (shadow, provider) = match words {
            [head, action, provider] if head == "editor" && action == "pick-provider" => {
                (head, provider)
            }
            [head, name, action, provider]
                if head == "builtin" && name == "editor" && action == "pick-provider" =>
            {
                (head, provider)
            }
            _ => return None,
        };
        (!shell.functions().any(|name| name == shadow.as_bytes())).then(|| provider.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_picker(
        &mut self,
        session: &Session,
        shell: &mut Shell,
        context: &PromptContext,
        status_words: &[OsString],
        kind: &PickerKind,
        source: &str,
        cursor: usize,
        query: &str,
    ) -> bool {
        let replace = if *kind == PickerKind::Directory {
            Some(cursor..cursor)
        } else {
            rcrs::completion::picker_replacement(
                source,
                cursor,
                shell.dialect(),
                shell.structured_data(),
            )
        };
        let Some(replace) = replace else {
            return false;
        };
        if let PickerKind::Provider(provider) = kind {
            let configured = shell.variable(b"rcrs_picker_provider");
            let name = provider.as_ref().or_else(|| {
                let [name] = configured.as_deref()? else {
                    return None;
                };
                Some(name)
            });
            let Some(name) = name else {
                return false;
            };
            if !shell.structured_data()
                || !shell
                    .functions()
                    .any(|function| function == name.as_bytes())
            {
                return false;
            }
            let request = FunctionRequest {
                name: name.clone(),
                args: Vec::new(),
            };
            let payload = picker::provider_context(source, cursor, &context.cwd, query);
            self.picker_capture =
                Capture::start_prompt(shell, &request, shell.status(), status_words, payload)
                    .ok()
                    .map(|capture| (capture, replace));
            return self.picker_capture.is_some();
        }
        session
            .completion_worker
            .borrow_mut()
            .start(|| Some(picker::scan(&context.cwd, kind, replace, query).into()))
            .is_ok()
    }

    pub(super) fn cancel(&mut self, worker: &mut CompletionWorker) {
        self.picker_capture = None;
        worker.cancel();
    }
}

fn preference_completions(
    session: &Session,
    shell: &Shell,
    context: &Context,
) -> Option<Vec<Candidate>> {
    if context.command.as_deref() == Some("config")
        && context.position == Position::Argument
        && let [operation] = context.arguments.as_slice()
        && matches!(
            operation.as_str(),
            "browse" | "show" | "set" | "try" | "follow" | "reset"
        )
    {
        let mut choices = if matches!(operation.as_str(), "browse" | "show") {
            preferences::preference_ids()
                .map(Candidate::word)
                .collect::<Vec<_>>()
        } else {
            preferences::writable_preference_ids()
                .map(Candidate::word)
                .collect::<Vec<_>>()
        };
        if let Some(preferences) = session.preferences.borrow().as_ref() {
            choices.extend(preferences.route_ids().map(Candidate::word));
            choices.extend(preferences.collection_ids().map(Candidate::word));
        }
        if operation == "browse" {
            choices.extend(preferences::preference_groups().map(Candidate::word));
        }
        return Some(choices);
    }
    preferences::argument_choices(
        context,
        shell,
        &session.themes.borrow(),
        &session.menus.borrow(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcrs::core::Dialect;

    #[test]
    fn picker_binding_respects_builtin_and_function_shadowing() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        let direct = [
            OsString::from("editor"),
            OsString::from("pick-provider"),
            OsString::from("files"),
        ];
        let builtin = [
            OsString::from("builtin"),
            OsString::from("editor"),
            OsString::from("pick-provider"),
            OsString::from("files"),
        ];

        assert_eq!(
            CompletionHost::picker_binding(&shell, &direct),
            Some(OsString::from("files"))
        );
        assert_eq!(
            CompletionHost::picker_binding(&shell, &builtin),
            Some(OsString::from("files"))
        );

        shell.run(b"fn editor { echo shadowed }\n").unwrap();
        assert_eq!(CompletionHost::picker_binding(&shell, &direct), None);
        assert_eq!(
            CompletionHost::picker_binding(&shell, &builtin),
            Some(OsString::from("files"))
        );

        shell.run(b"fn builtin { echo shadowed }\n").unwrap();
        assert_eq!(CompletionHost::picker_binding(&shell, &builtin), None);
    }

    #[test]
    fn preference_completions_distinguish_read_and_write_config_ops() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        let session = Session::new(&mut shell, false);
        let group = preferences::preference_groups().next().unwrap();

        for (op, expect_read_only, expect_group) in [
            ("browse", true, true),
            ("show", true, false),
            ("set", false, false),
            ("try", false, false),
            ("follow", false, false),
            ("reset", false, false),
        ] {
            let line = format!("config {op} ");
            let ctx =
                rcrs::completion::context_with_mode(&line, line.len(), Dialect::Plan9Port, true)
                    .unwrap();
            let values: Vec<String> = preference_completions(&session, &shell, &ctx)
                .unwrap()
                .into_iter()
                .map(|c| c.value)
                .collect();

            assert!(
                values.iter().any(|value| value == "appearance.theme"),
                "expected writable preference in `config {op}`"
            );
            assert_eq!(
                values.iter().any(|value| value == "system.dialect"),
                expect_read_only,
                "unexpected read-only preference visibility in `config {op}`"
            );
            assert_eq!(
                values.iter().any(|value| value == group),
                expect_group,
                "unexpected group visibility in `config {op}`"
            );
        }
    }

    #[test]
    fn start_picker_requires_structured_mode_and_defined_provider() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        let session = Session::new(&mut shell, false);
        let context = PromptContext::default();
        let mut host = CompletionHost::default();

        assert!(!host.start_picker(
            &session,
            &mut shell,
            &context,
            &[],
            &PickerKind::Provider(Some(OsString::from("missing"))),
            "echo ",
            5,
            "",
        ));

        shell.run(b"fn my_picker { echo ok }\n").unwrap();
        shell.set_structured_data(false);
        assert!(!host.start_picker(
            &session,
            &mut shell,
            &context,
            &[],
            &PickerKind::Provider(Some(OsString::from("my_picker"))),
            "echo ",
            5,
            "",
        ));
    }
}

use super::capture::{self, Capture};
use rcrs::core::{PinnedFunction, Shell};
use rcrs::data::Value;
use rcrs::editor::ResolvedMenu;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

struct MenuFunctions {
    session_id: u64,
    functions: HashMap<String, PinnedFunction>,
}

struct MenuCallback {
    session_id: u64,
    name: String,
    snapshot: Value,
    capture: Option<Capture>,
    result: Option<Result<Value, String>>,
}

#[derive(Default)]
pub(super) struct MenuHost {
    functions: Option<MenuFunctions>,
    callback: Option<MenuCallback>,
}

impl MenuHost {
    pub(super) fn open(&mut self, shell: &mut Shell, session_id: u64, frontend: &ResolvedMenu) {
        if self
            .functions
            .as_ref()
            .is_some_and(|functions| functions.session_id == session_id)
        {
            return;
        }
        let definition = &frontend.definition;
        let functions = [
            &definition.update,
            &definition.matcher,
            &definition.annotate,
            &definition.render,
        ]
        .into_iter()
        .flatten()
        .filter_map(|name| {
            shell
                .pin_function(name.as_bytes())
                .map(|function| (name.clone(), function))
        })
        .collect();
        self.functions = Some(MenuFunctions {
            session_id,
            functions,
        });
    }

    pub(super) fn close(&mut self) {
        self.callback = None;
        self.functions = None;
    }

    pub(super) fn run_foreground(
        shell: &mut Shell,
        name: &str,
        snapshot: Value,
    ) -> io::Result<Option<Value>> {
        capture::run_foreground(shell, name, snapshot)
    }

    pub(super) fn cwd_value(cwd: &Path) -> Value {
        cwd.to_str().map_or_else(
            || Value::Bytes(cwd.as_os_str().as_bytes().to_vec()),
            |cwd| Value::String(cwd.into()),
        )
    }

    pub(super) fn callback(
        &mut self,
        shell: &mut Shell,
        status_words: &[OsString],
        session_id: u64,
        name: &str,
        snapshot: Value,
    ) -> Option<Result<Value, String>> {
        if let Some(render) = &mut self.callback
            && render.session_id == session_id
            && render.name == name
            && render.snapshot == snapshot
        {
            if let Some(capture) = &mut render.capture
                && let Some(result) = capture.poll_prompt()
            {
                render.capture = None;
                render.result = Some(result.map_err(|error| error.to_string()));
            }
            return render.result.clone();
        }
        self.callback = None;
        match rcrs::data::encode("rcrs", &snapshot) {
            Ok(encoded) if encoded.len() <= 1024 * 1024 => (),
            _ => return Some(Err("candidate snapshot exceeds 1 MiB".into())),
        }
        let Some(function) = self
            .functions
            .as_ref()
            .and_then(|functions| functions.functions.get(name))
        else {
            return Some(Err(format!("unknown menu function {name}")));
        };
        match Capture::start_menu(shell, function, name, status_words, snapshot.clone()) {
            Ok(capture) => {
                self.callback = Some(MenuCallback {
                    session_id,
                    name: name.into(),
                    snapshot,
                    capture: Some(capture),
                    result: None,
                });
                None
            }
            Err(error) => Some(Err(error.to_string())),
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        self.callback
            .as_ref()
            .is_some_and(|render| render.capture.is_some())
    }

    pub(super) fn cancel(&mut self) {
        self.callback = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcrs::core::Dialect;
    use rcrs::editor::MenuDefinition;
    use std::ffi::OsStr;

    fn resolved_with_render(render: &str) -> ResolvedMenu {
        ResolvedMenu {
            name: "custom".into(),
            definition: MenuDefinition {
                render: Some(render.into()),
                ..MenuDefinition::default()
            },
            ..ResolvedMenu::default()
        }
    }

    #[test]
    fn open_is_idempotent_per_session_and_cancel_preserves_pinned_functions() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        shell
            .run(b"fn my_render { echo ok }\nfn other_render { echo other }\n")
            .unwrap();

        let mut host = MenuHost::default();
        host.open(&mut shell, 1, &resolved_with_render("my_render"));
        assert!(
            host.functions
                .as_ref()
                .is_some_and(|f| f.functions.contains_key("my_render"))
        );

        // Re-opening the same session_id keeps the originally pinned functions
        // even when the competing function is defined.
        host.open(&mut shell, 1, &resolved_with_render("other_render"));
        assert!(host.functions.as_ref().is_some_and(|f| {
            f.functions.contains_key("my_render") && !f.functions.contains_key("other_render")
        }));

        // Populate an active callback slot, verify cancel() drops it while
        // preserving pinned functions (without forking under parallel tests).
        host.callback = Some(MenuCallback {
            session_id: 1,
            name: "my_render".into(),
            snapshot: Value::Null,
            capture: None,
            result: Some(Ok(Value::String("cached".into()))),
        });
        assert_eq!(
            host.callback(&mut shell, &[], 1, "my_render", Value::Null),
            Some(Ok(Value::String("cached".into())))
        );
        host.cancel();
        assert!(host.callback.is_none());
        assert!(!host.is_pending());
        assert!(
            host.functions
                .as_ref()
                .is_some_and(|f| f.functions.contains_key("my_render"))
        );

        // close() drops both callbacks and pinned functions.
        host.callback = Some(MenuCallback {
            session_id: 1,
            name: "my_render".into(),
            snapshot: Value::Null,
            capture: None,
            result: Some(Ok(Value::Null)),
        });
        host.close();
        assert!(host.callback.is_none());
        assert!(host.functions.is_none());
        assert_eq!(
            host.callback(&mut shell, &[], 1, "my_render", Value::Null),
            Some(Err("unknown menu function my_render".into()))
        );
    }

    #[test]
    fn callback_rejects_oversized_snapshot_and_unknown_function() {
        let mut shell = Shell::new(Dialect::Plan9Port, "rcrs".into(), Vec::new());
        shell.set_structured_data(true);
        let mut host = MenuHost::default();

        let oversized = Value::String("x".repeat(1024 * 1024 + 1));
        assert_eq!(
            host.callback(&mut shell, &[], 1, "missing", oversized),
            Some(Err("candidate snapshot exceeds 1 MiB".into()))
        );
        assert!(!host.is_pending());

        assert_eq!(
            host.callback(&mut shell, &[], 1, "missing", Value::Null),
            Some(Err("unknown menu function missing".into()))
        );
        assert!(!host.is_pending());
    }

    #[test]
    fn cwd_value_preserves_utf8_and_non_utf8_paths() {
        assert_eq!(
            MenuHost::cwd_value(Path::new("/tmp/demo")),
            Value::String("/tmp/demo".into())
        );
        let non_utf8 = Path::new(OsStr::from_bytes(b"/tmp/\xff"));
        assert_eq!(
            MenuHost::cwd_value(non_utf8),
            Value::Bytes(b"/tmp/\xff".to_vec())
        );
    }
}

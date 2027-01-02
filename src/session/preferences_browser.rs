use super::EditSession;
use super::prompt_program::{Appearance, Evaluation, Input};
use rcrs::data::Value;
use rcrs::editor::{
    BindingHooks, BindingMap, BindingRun, Bindings, BrowserHooks, Choice, CompletionHooks, Editor,
    EditorAction, HelpStart, Keymap, MenuHooks, PreferenceEdit, PreferenceRow, PreferencesHooks,
    SessionHooks, ThemePreview, browse_preferences,
};
use rcrs::themes::{Slot, ansi};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;

const FIND_CONTEXT: &str = "picker.preferences.settings";

pub(super) fn browse(edit: &mut EditSession<'_>, start: Option<&str>) -> io::Result<()> {
    let mut adapter = Adapter {
        edit,
        preview_key: None,
        preview: Evaluation::default(),
    };
    let entry = if let Some(id) = start
        && (id.starts_with("binding.")
            || id.starts_with("abbreviation.")
            || id.starts_with("environment."))
    {
        Some(adapter.ensure_entry(id).map_err(io::Error::other)?.id)
    } else {
        None
    };
    browse_preferences(&mut adapter, entry.as_deref().or(start))
}

struct Adapter<'a, 'shell> {
    edit: &'a mut EditSession<'shell>,
    preview_key: Option<(String, Appearance)>,
    preview: Evaluation,
}

impl BrowserHooks for Adapter<'_, '_> {
    fn bindings(&self) -> &RefCell<Bindings> {
        &self.edit.session.keys.bindings
    }

    fn chord_timeout(&self) -> std::time::Duration {
        BindingHooks::chord_timeout(self.edit)
    }

    fn binding_action(&self, words: &[OsString]) -> Option<EditorAction> {
        BindingHooks::binding_action(self.edit, words)
    }

    fn run_binding(&mut self, words: &[OsString], map: BindingMap) -> io::Result<BindingRun> {
        BindingHooks::run_binding(self.edit, None, words, map)
    }
}

impl PreferencesHooks for Adapter<'_, '_> {
    fn rows(&mut self) -> Vec<PreferenceRow> {
        self.edit.refresh_preferences();
        let session = self.edit.session;
        session
            .preferences
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |preferences| {
                preferences.rows(
                    self.edit.shell,
                    &session.themes.borrow(),
                    &session.completions.borrow(),
                )
            })
    }

    fn edit(&mut self, change: PreferenceEdit) -> Result<(), String> {
        let session = self.edit.session;
        let result = session
            .preferences
            .borrow_mut()
            .as_mut()
            .ok_or("preferences unavailable")?
            .edit(
                self.edit.shell,
                &mut session.themes.borrow_mut(),
                &mut session.completions.borrow_mut(),
                change,
            );
        match result {
            Ok(effects) => {
                if effects.any() {
                    self.edit.reconfigure_preferences(effects);
                }
                Ok(())
            }
            Err(error) => {
                // A competing save can arrive after our last polling tick. Reload
                // immediately so the browser can present the latest conflicting value.
                let mut effects = error.effects;
                match session.refresh_preferences(self.edit.shell, true) {
                    Ok(reload) => effects |= reload,
                    Err(reload_err) => effects |= reload_err.effects,
                }
                if effects.any() {
                    self.edit.reconfigure_preferences(effects);
                }
                Err(error.message)
            }
        }
    }

    fn ensure_entry(&mut self, id: &str) -> Result<PreferenceRow, String> {
        let session = self.edit.session;
        let (row, effects) = session
            .preferences
            .borrow_mut()
            .as_mut()
            .ok_or("preferences unavailable")?
            .ensure_entry(
                id,
                self.edit.shell,
                &session.themes.borrow(),
                &session.completions.borrow(),
            )?;
        if effects.any() {
            self.edit.reconfigure_preferences(effects);
        }
        Ok(row)
    }

    fn persistent(&self) -> bool {
        self.edit
            .session
            .preferences
            .borrow()
            .as_ref()
            .is_some_and(|preferences| preferences.path().is_some())
    }

    fn diagnostic(&self) -> Option<String> {
        self.edit
            .session
            .preferences
            .borrow()
            .as_ref()
            .and_then(|preferences| preferences.diagnostic())
    }

    fn preference_style(&self, role: &str) -> Option<String> {
        let session = self.edit.session;
        session.themes.borrow().active().role(role).map(|style| {
            style.ansi_prefix(self.edit.appearance.color, self.edit.appearance.no_color)
        })
    }

    fn has_preferences_picker(&self) -> bool {
        let frontend = self.edit.session.menus.borrow().resolve(FIND_CONTEXT);
        frontend.name != "stock"
            || frontend.definition.matcher.is_some()
            || frontend.definition.annotate.is_some()
    }

    fn find_preference(&mut self, query: &str) -> io::Result<Option<String>> {
        let choices = self
            .rows()
            .into_iter()
            .map(|row| Choice {
                value: row.id.clone(),
                display: format!("{} [{}]", row.label, row.id),
                description: Some(match (&*row.group, &row.effective) {
                    ("abbreviations", Value::String(expansion)) => {
                        format!("{} — {}", row.description, expansion)
                    }
                    _ => row.description,
                }),
                group: Some(row.group),
            })
            .collect();
        let result = Editor::new(Keymap::Emacs).choose_preference(self.edit, choices, query);
        self.edit.close_menu();
        result
    }

    fn has_preference_value_picker(&self, context: &str) -> bool {
        let frontend = self.edit.menu_frontend(context);
        frontend.name != "stock"
            || frontend.definition.matcher.is_some()
            || frontend.definition.annotate.is_some()
    }

    fn choose_preference_value(
        &mut self,
        context: &str,
        choices: Vec<Choice>,
        query: &str,
    ) -> io::Result<Option<String>> {
        let result =
            Editor::new(Keymap::Emacs).choose_preference_value(self.edit, context, choices, query);
        self.edit.close_menu();
        result
    }

    fn preview_menu(&mut self, id: &str, value: &Value) -> io::Result<Option<String>> {
        let context = id
            .strip_prefix("menu.route.")
            .ok_or_else(|| io::Error::other("Expected a menu route preference"))?;
        let name = match value {
            Value::String(name) => Some(name.as_str()),
            Value::Dict(fields) if matches!(fields.as_slice(), [(key, Value::Bool(true))] if key == "inherit") => {
                None
            }
            _ => return Err(io::Error::other("Expected a frontend or inheritance")),
        };
        let frontend = self
            .edit
            .session
            .menus
            .borrow()
            .preview_route(context, name)
            .map_err(io::Error::other)?;
        let keymap = self.edit.active_keymap().unwrap_or(Keymap::Emacs);
        self.edit.cancel_completion();
        Editor::new(keymap).preview_menu(self.edit, context, frontend)
    }

    fn theme_preview(
        &mut self,
        id: &str,
        value: &Value,
        viewport: (usize, usize),
    ) -> Option<ThemePreview> {
        let session = self.edit.session;
        let themes = session.themes.borrow();
        let Value::String(value) = value else {
            return None;
        };
        let name = if id == "appearance.theme" {
            value.as_str()
        } else {
            themes.active_name()
        };
        let theme = themes.get(name)?;
        let mut appearance = session.appearance(self.edit.shell);
        if id == "appearance.glyphs" {
            appearance.powerline = value == "powerline";
        }
        if id == "appearance.color" {
            let colors = session.capabilities.colors(value);
            appearance.color = colors.capability;
            appearance.no_color = colors.no_color;
        }
        let key = (name.to_owned(), appearance);
        if self.preview_key.as_ref() != Some(&key) {
            self.preview = Evaluation::default();
            self.preview_key = Some(key);
        }
        self.preview.refresh(
            self.edit.shell,
            theme,
            Input {
                context: &self.edit.context,
                status_words: &self.edit.status_words,
                appearance,
                viewport,
                preview: true,
            },
        );
        let results = HashMap::new();
        let layout = |slot| {
            ansi(
                &theme.render(slot, &self.edit.context, &results),
                appearance.color,
                appearance.no_color,
            )
        };
        Some(ThemePreview {
            prompt: appearance.prompt(
                self.preview.result.as_ref(),
                layout(Slot::Primary),
                layout(Slot::Right),
            ),
            continuation: appearance
                .slot(self.preview.result.as_ref(), Slot::Continuation)
                .unwrap_or_else(|| layout(Slot::Continuation)),
        })
    }

    fn color_preview_samples(&mut self, value: &Value) -> Vec<String> {
        let Value::String(policy) = value else {
            return Vec::new();
        };
        let session = self.edit.session;
        let colors = session.capabilities.colors(policy);
        let themes = session.themes.borrow();
        let theme = themes.active();
        let styled = |text: &str, role: &str| {
            let prefix = theme
                .role(role)
                .map(|style| style.ansi_prefix(colors.capability, colors.no_color))
                .unwrap_or_default();
            if prefix.is_empty() {
                text.to_owned()
            } else {
                format!("{prefix}{text}\x1b[0m")
            }
        };
        vec![
            format!("Preview · {}", colors.name()),
            format!(
                "Syntax  {}{}{}",
                styled("echo", "command"),
                styled(" | ", "operator"),
                styled("'sample'", "quote")
            ),
            format!(
                "Menu    {}{}",
                styled("> main", "completion_selected"),
                styled("  Default branch", "completion_description")
            ),
        ]
    }

    fn edit_rc(&mut self) -> io::Result<()> {
        let path = self
            .edit
            .session
            .preferences
            .borrow()
            .as_ref()
            .and_then(|prefs| prefs.path().map(ToOwned::to_owned))
            .ok_or_else(|| io::Error::other("no active configuration file"))?;
        super::buffer_editor::edit_file(self.edit.shell, &path, 1, 1)?;
        match self.edit.session.refresh_preferences(self.edit.shell, true) {
            Ok(effects) => {
                if effects.any() {
                    self.edit.reconfigure_preferences(effects);
                }
                Ok(())
            }
            Err(error) => {
                if error.effects.any() {
                    self.edit.reconfigure_preferences(error.effects);
                }
                Err(io::Error::other(error.message))
            }
        }
    }

    fn show_documentation(&mut self, id: &str) -> io::Result<()> {
        let rows = self.rows();
        let legacy = rows
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.legacy.as_str())
            .unwrap_or(id);
        let pages = crate::help::browser_pages(self.edit.shell, Some(&self.edit.session.keys))
            .map_err(io::Error::other)?;
        let start = pages
            .iter()
            .position(|page| page.name == legacy || page.name == id)
            .map_or(HelpStart::Search(legacy), HelpStart::Page);
        self.edit.open_help(&pages, start)
    }
}

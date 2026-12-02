use super::{Mode, input::Event};
use std::collections::HashMap;
use std::ffi::OsString;

#[derive(Default)]
pub(super) struct Bindings(HashMap<(Mode, Event), Event>);

impl Bindings {
    pub(super) fn parse(words: &[OsString]) -> Result<Self, String> {
        let (records, remainder) = words.as_chunks::<3>();
        if !remainder.is_empty() {
            return Err("bindings require MODE KEY ACTION triples".into());
        }
        let mut bindings = HashMap::new();
        for record in records {
            let mode = match record[0].to_str() {
                Some("emacs") => Mode::Emacs,
                Some("vi-insert") => Mode::ViInsert,
                Some("vi-normal") => Mode::ViNormal,
                _ => return Err(format!("unknown editing mode {:?}", record[0])),
            };
            let key = record[1]
                .to_str()
                .and_then(parse_key)
                .ok_or_else(|| format!("unsupported editing key {:?}", record[1]))?;
            let action = record[2]
                .to_str()
                .and_then(parse_action)
                .ok_or_else(|| format!("unknown editing action {:?}", record[2]))?;
            bindings.insert((mode, key), action);
        }
        Ok(Self(bindings))
    }

    pub(super) fn apply(&self, mode: Mode, key: Event) -> (Event, bool) {
        let binding = (mode, key);
        match self.0.get(&binding) {
            Some(action) => (action.clone(), true),
            None => (binding.1, false),
        }
    }
}

fn parse_key(name: &str) -> Option<Event> {
    if let Some(key) = name.strip_prefix("ctrl-") {
        let [key] = key.as_bytes() else {
            return None;
        };
        return match key.to_ascii_lowercase() {
            b'h' => Some(Event::Backspace),
            b'i' => Some(Event::Tab),
            b'j' | b'm' => Some(Event::Enter),
            b'[' => Some(Event::Escape),
            b'c' | b'z' => None,
            b'a'..=b'y' | b'\\' | b']' | b'^' | b'_' => Some(Event::Ctrl(key.to_ascii_lowercase())),
            _ => None,
        };
    }
    if let Some(key) = name.strip_prefix("alt-") {
        return match key.as_bytes() {
            [key @ (b' '..=b'~')] if !matches!(key, b'[' | b'O') => Some(Event::Alt(*key)),
            _ => None,
        };
    }
    Some(match name {
        "enter" => Event::Enter,
        "escape" => Event::Escape,
        "tab" => Event::Tab,
        "back-tab" => Event::BackTab,
        "backspace" => Event::Backspace,
        "delete" => Event::Delete,
        "left" => Event::Left,
        "right" => Event::Right,
        "up" => Event::Up,
        "down" => Event::Down,
        "home" => Event::Home,
        "end" => Event::LineEnd,
        key if key.chars().count() == 1 && !key.starts_with(char::is_control) => {
            Event::Text(key.into())
        }
        _ => return None,
    })
}

fn parse_action(name: &str) -> Option<Event> {
    Some(match name {
        "submit" => Event::Enter,
        "backward-char" => Event::Left,
        "forward-char" => Event::Right,
        "backward-word" => Event::Alt(b'b'),
        "forward-word" => Event::Alt(b'f'),
        "beginning-of-line" => Event::Home,
        "end-of-line" => Event::LineEnd,
        "backward-delete" => Event::Backspace,
        "forward-delete" => Event::Delete,
        "kill-line" => Event::Ctrl(b'k'),
        "backward-kill-line" => Event::Ctrl(b'u'),
        "kill-word" => Event::Alt(b'd'),
        "backward-kill-word" => Event::Ctrl(b'w'),
        "yank" => Event::Ctrl(b'y'),
        "undo" => Event::Ctrl(b'_'),
        "history-previous" => Event::Up,
        "history-next" => Event::Down,
        "history-search" => Event::Ctrl(b'r'),
        "complete" => Event::Tab,
        "ignore" => Event::Tick,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_are_mode_specific_and_later_records_win() {
        let words = [
            "emacs",
            "ctrl-o",
            "forward-char",
            "vi-insert",
            "ctrl-o",
            "backward-char",
            "emacs",
            "ctrl-o",
            "submit",
        ]
        .map(OsString::from);
        let bindings = Bindings::parse(&words).unwrap();
        assert_eq!(
            bindings.apply(Mode::Emacs, Event::Ctrl(b'o')),
            (Event::Enter, true)
        );
        assert_eq!(
            bindings.apply(Mode::ViInsert, Event::Ctrl(b'o')),
            (Event::Left, true)
        );
        assert_eq!(
            bindings.apply(Mode::ViNormal, Event::Ctrl(b'o')),
            (Event::Ctrl(b'o'), false)
        );
    }
}

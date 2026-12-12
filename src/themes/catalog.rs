use super::{Theme, schema};
use crate::data::{self, Value};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;

pub(super) const LICENSES: &str = include_str!("catalog/THIRD-PARTY.txt");
pub const BUNDLED_PROMPT_PROGRAMS: &[u8] = include_bytes!("catalog/prompt-programs.rc");
const SOURCES: &[(&str, &[u8])] = &[
    (
        "Oh My Zsh",
        include_bytes!("catalog/oh-my-zsh-core.rcrsdata"),
    ),
    (
        "Oh My Zsh",
        include_bytes!("catalog/oh-my-zsh-more.rcrsdata"),
    ),
    ("Bash-it", include_bytes!("catalog/bash-it.rcrsdata")),
    ("Fish", include_bytes!("catalog/fish.rcrsdata")),
];

pub(super) fn load() -> Result<BTreeMap<String, Theme>, String> {
    let mut themes = BTreeMap::new();
    for &(source, bytes) in SOURCES {
        let value = data::parse("rcrs", bytes).map_err(|error| format!("{source}: {error}"))?;
        let Value::Vector(entries) = value else {
            return Err(format!("{source}: expected a list of themes"));
        };
        for entry in entries {
            let Value::Vector(fields) = entry else {
                return Err(format!("{source}: expected a name and a record list"));
            };
            let [Value::String(name), records @ Value::Vector(_)] = fields.as_slice() else {
                return Err(format!("{source}: expected a name and a record list"));
            };
            schema::check_name(OsStr::new(name)).map_err(|error| format!("{source}: {error}"))?;
            if matches!(name.as_str(), "rc" | "workbench" | "starship") || themes.contains_key(name)
            {
                return Err(format!("{source}: duplicate theme {name}"));
            }
            let words = data::operations::project(records)
                .map_err(|error| format!("{source} / {name}: {error}"))?
                .into_iter()
                .map(OsString::from_vec)
                .collect::<Vec<_>>();
            let mut theme = Theme::default();
            schema::apply_records(&mut theme, &words)
                .map_err(|error| format!("{source} / {name}: {error}"))?;
            themes.insert(name.clone(), theme);
        }
    }
    Ok(themes)
}

//! Read static pytest marker declarations without importing project code.
use crate::inspection::read_regular;
use std::path::Path;
use toml_edit::DocumentMut;

const CONFIG_LIMIT: u64 = 256 * 1024;
const MAX_ANCESTORS: usize = 32;

pub(super) fn markers(cwd: &Path) -> Vec<String> {
    let mut markers: Vec<_> = [
        "filterwarnings",
        "parametrize",
        "skip",
        "skipif",
        "usefixtures",
        "xfail",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    markers.extend(project_markers(cwd));
    markers.sort();
    markers.dedup();
    markers
}

fn project_markers(cwd: &Path) -> Vec<String> {
    if !cwd.is_absolute() {
        return Vec::new();
    }
    for directory in cwd.ancestors().take(MAX_ANCESTORS) {
        for name in [
            "pytest.toml",
            ".pytest.toml",
            "pytest.ini",
            ".pytest.ini",
            "pyproject.toml",
            "tox.ini",
            "setup.cfg",
        ] {
            let path = directory.join(name);
            let Some(bytes) = read_regular(&path, CONFIG_LIMIT) else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let declarations = match name {
                "pytest.toml" | ".pytest.toml" => {
                    Some(toml_markers(text, false).unwrap_or_default())
                }
                "pyproject.toml" => toml_markers(text, true),
                "pytest.ini" | ".pytest.ini" => {
                    Some(ini_markers(text, "pytest").unwrap_or_default())
                }
                "tox.ini" => ini_markers(text, "pytest"),
                "setup.cfg" => ini_markers(text, "tool:pytest"),
                _ => unreachable!(),
            };
            if let Some(declarations) = declarations {
                return declarations
                    .into_iter()
                    .filter_map(|line| marker_name(&line))
                    .collect();
            }
        }
    }
    Vec::new()
}

fn toml_markers(text: &str, project: bool) -> Option<Vec<String>> {
    let doc = text.parse::<DocumentMut>().ok()?;
    let table = if project {
        let pytest = doc.get("tool")?.get("pytest")?;
        pytest.get("ini_options").unwrap_or(pytest)
    } else {
        doc.get("pytest")?
    };
    let Some(markers) = table.get("markers") else {
        return Some(Vec::new());
    };
    if let Some(array) = markers.as_array() {
        Some(
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect(),
        )
    } else {
        Some(
            markers
                .as_str()
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect(),
        )
    }
}

fn ini_markers(text: &str, section: &str) -> Option<Vec<String>> {
    let mut in_section = false;
    let mut found_section = false;
    let mut in_markers = false;
    let mut marker_indent = 0;
    let mut declarations = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = trimmed
            .strip_prefix('[')
            .and_then(|header| header.strip_suffix(']'))
        {
            in_section = header.trim() == section;
            found_section |= in_section;
            in_markers = false;
        } else if in_section {
            let indent = line.len() - line.trim_start().len();
            if in_markers && indent > marker_indent {
                declarations.push(trimmed.to_owned());
            } else {
                in_markers = false;
                if let Some((key, value)) = trimmed.split_once(['=', ':'])
                    && key.trim() == "markers"
                {
                    in_markers = true;
                    marker_indent = indent;
                    declarations.push(value.trim().to_owned());
                }
            }
        }
    }
    found_section.then_some(declarations)
}

fn marker_name(declaration: &str) -> Option<String> {
    let name = declaration.trim().split([':', '(']).next()?.trim();
    (!name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
        && name.chars().all(|ch| ch == '_' || ch.is_alphanumeric()))
    .then(|| name.to_owned())
}

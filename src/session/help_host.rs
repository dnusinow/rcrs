use super::keymap::{BrowserAdapter, KeymapConfig};
use rcrs::core::Shell;
use rcrs::editor::{HelpStart, HelpTopic, browse_help_from};
use std::cell::RefCell;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(super) fn help_at_cursor(
    shell: &mut Shell,
    keys: &KeymapConfig,
    source: &str,
    cursor: usize,
) -> io::Result<()> {
    let options = rcrs::analysis::Options {
        dialect: shell.dialect(),
        rc_compat: !shell.structured_data(),
    };
    let analysis =
        rcrs::analysis::analyze(source.as_bytes(), options, rcrs::analysis::Input::Draft);
    let result = analysis
        .help_at(source, cursor, "", &mut |_, _| None)
        .ok_or_else(|| io::Error::other("no command under the cursor"))?;
    let command = result.command.as_deref().unwrap_or_default();
    let subtopic = result
        .topic
        .as_ref()
        .and_then(|entry| entry.name.strip_prefix(command))
        .and_then(|tail| tail.strip_prefix(' '))
        .map(str::to_owned);
    let local = || crate::help::cursor_page(shell, command, subtopic.as_deref(), keys);
    let mut page = match result.topic {
        Some(entry)
            if matches!(
                entry.category,
                rcrs::help_catalog::Category::Setting | rcrs::help_catalog::Category::Syntax
            ) || (entry.name != command && subtopic.is_none()) =>
        {
            Some(crate::help::catalog_page(shell, keys, entry))
        }
        Some(entry) => local().or_else(|| Some(crate::help::catalog_page(shell, keys, entry))),
        None => local(),
    };
    if let Some(resolution) = result
        .resolution
        .filter(|value| !value.definitions.is_empty())
    {
        let page = page.get_or_insert_with(|| HelpTopic {
            name: command.to_owned(),
            ..Default::default()
        });
        for definition in resolution.definitions.iter().rev() {
            let line = source[..definition.start]
                .bytes()
                .filter(|&byte| byte == b'\n')
                .count()
                + 1;
            page.details
                .insert(0, format!("Function defined in draft on line {line}."));
        }
        if resolution.possibly_absent {
            page.details
                .insert(0, "Function may be absent on some paths.".into());
        }
    }
    if let Some(topic) = page {
        let mut pages = crate::help::browser_pages(shell, Some(keys)).map_err(io::Error::other)?;
        pages.insert(0, topic);
        let shared = RefCell::new(shell);
        let mut hooks = BrowserAdapter {
            keys,
            shell: &shared,
        };
        return browse_help_from(&pages, HelpStart::Page(0), Some(&mut hooks));
    }
    if shell.command_paths(command.as_bytes()).next().is_none() {
        return Err(io::Error::other(format!("no documentation for {command}")));
    }
    let topic = Path::new(&command)
        .file_name()
        .filter(|name| !name.as_bytes().starts_with(b"-"))
        .ok_or_else(|| io::Error::other("invalid manual page name"))?;
    let man = shell
        .command_paths(b"man")
        .next()
        .ok_or_else(|| io::Error::other("man is unavailable"))?;
    shell
        .run_foreground_utility(&[man.into_os_string(), topic.to_owned()])
        .map(|_| ())
        .map_err(io::Error::other)
}

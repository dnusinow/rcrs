use rcrs::core::Shell;
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

pub(super) fn choose(
    shell: &mut Shell,
    entries: Vec<String>,
    query: &str,
) -> io::Result<Option<String>> {
    if entries.is_empty() {
        return Ok(None);
    }
    let executable = shell.command_paths(b"fzf").next().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "fzf is required for history-fzf")
    })?;
    let mut command = Command::new(executable);
    let height = shell
        .variable(b"FZF_TMUX_HEIGHT")
        .and_then(|words| words.into_iter().next())
        .unwrap_or_else(|| "40%".into());
    command
        .arg("--height")
        .arg(height)
        .args([
            "--min-height=20+",
            "--scheme=history",
            "--bind=ctrl-z:ignore,ctrl-r:toggle-sort,alt-r:toggle-raw",
            "--highlight-line",
            "--no-multi",
            "--read0",
            "--print0",
            "--delimiter=\t",
            "--with-nth=2..",
            "--accept-nth=1",
            "--query",
            query,
        ])
        .stdin(Stdio::piped());
    for name in ["FZF_DEFAULT_OPTS", "FZF_DEFAULT_OPTS_FILE"] {
        if let Some(words) = shell.variable(name.as_bytes())
            && let [value] = words.as_slice()
        {
            command.env(name, value);
        }
    }

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for (index, source) in entries.iter().enumerate().rev() {
        if seen.insert(source) {
            write!(&mut candidates, "{index}\t")?;
            // Send display text only. Recover the exact draft from the selected index.
            for character in source.chars() {
                match character {
                    '\n' | '\t' => write!(&mut candidates, "{character}")?,
                    c if c.is_control() => write!(&mut candidates, "{}", c.escape_default())?,
                    c => write!(&mut candidates, "{c}")?,
                }
            }
            candidates.push(0);
        }
    }

    let Some(output) = shell.run_foreground_callback("fzf history".into(), |_, output| {
        let mut child = command.stdout(output.try_clone()?).spawn()?;
        let write_result = child.stdin.take().unwrap().write_all(&candidates);
        let status = child.wait()?;
        match write_result {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => return Err(error),
            _ => {}
        }
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(status.to_string()))
        }
    })?
    else {
        return Ok(None);
    };
    let mut selection = String::new();
    output.take(32).read_to_string(&mut selection)?;
    Ok(selection
        .strip_suffix('\0')
        .and_then(|index| index.parse::<usize>().ok())
        .and_then(|index| entries.into_iter().nth(index)))
}

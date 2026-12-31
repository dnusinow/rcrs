use std::process::Command;

/// Return a `Command` for the built `rcrs` binary with inherited rcrs
/// session and child-state environment variables removed so tests pass even
/// when `cargo test` is run from inside a live `rcrs` shell.
#[allow(dead_code)]
pub fn rcrs_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rcrs"));
    scrub_rcrs_env(&mut command);
    command
}

#[allow(dead_code)]
pub fn scrub_rcrs_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let Some(name) = key.to_str() else {
            continue;
        };
        if name == "RCRS_DIALECT"
            || name == "RCRS_COMPAT"
            || name == "prompt"
            || name == "ifs"
            || name == "home"
            || name == "rcrs#child"
            || name.starts_with("rcrs#child.")
            || name.starts_with("fn#")
            || name.starts_with("rcrs_")
        {
            command.env_remove(&key);
        }
    }
}

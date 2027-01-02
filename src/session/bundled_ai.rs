//! Binary-level loader for the default-loaded Ring 2 `namespace ai` module.
//!
//! Kept strictly inside the binary composition root (`src/session/`) so the
//! reusable Ring 1 shell library (`src/lib.rs`) remains 100% agent-agnostic.

use rcrs::core::Shell;

const MODULES: &[(&str, &str)] = &[
    ("core.rc", include_str!("../../examples/ai/core.rc")),
    ("config.rc", include_str!("../../examples/ai/config.rc")),
    ("browse.rc", include_str!("../../examples/ai/browse.rc")),
    ("decide.rc", include_str!("../../examples/ai/decide.rc")),
    (
        "endpoints.rc",
        include_str!("../../examples/ai/endpoints.rc"),
    ),
    (
        "transport.rc",
        include_str!("../../examples/ai/transport.rc"),
    ),
    (
        "protocol_acp.rc",
        include_str!("../../examples/ai/protocol_acp.rc"),
    ),
    (
        "protocol_codex.rc",
        include_str!("../../examples/ai/protocol_codex.rc"),
    ),
    (
        "protocol_claude.rc",
        include_str!("../../examples/ai/protocol_claude.rc"),
    ),
    ("ask.rc", include_str!("../../examples/ai/ask.rc")),
    (
        "producers.rc",
        include_str!("../../examples/ai/producers.rc"),
    ),
    ("panel.rc", include_str!("../../examples/ai/panel.rc")),
];

const ASSETS: &[(&str, &str)] = &[
    (
        "bundle.schema.json",
        include_str!("../../examples/ai/bundle.schema.json"),
    ),
    (
        "bundle.strict.schema.json",
        include_str!("../../examples/ai/bundle.strict.schema.json"),
    ),
    (
        "turn.schema.json",
        include_str!("../../examples/ai/turn.schema.json"),
    ),
    (
        "turn.strict.schema.json",
        include_str!("../../examples/ai/turn.strict.schema.json"),
    ),
    ("preview.rc", include_str!("../../examples/ai/preview.rc")),
];

fn rc_single_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn asset_bootstrap_source() -> String {
    let mut src = String::from(
        "namespace ai {\n    _bundled=yes\n    fn _bundled_asset {\n        switch ($1) {\n",
    );
    for (name, body) in ASSETS {
        src.push_str("        case ");
        src.push_str(&rc_single_quote(name));
        src.push_str("\n            yield ");
        src.push_str(&rc_single_quote(body));
        src.push('\n');
    }
    src.push_str("        case *\n            return 1\n        }\n    }\n}\n");
    src
}

pub(crate) fn load(shell: &mut Shell) {
    if !shell.structured_data() {
        return;
    }
    let saved_status = shell.status();
    let saved_words = shell.variable(b"status").unwrap_or_default();
    let trace = shell.flag(b'x');
    let verbose = shell.flag(b'v');
    if trace {
        shell.set_flag(b'x', false);
    }
    if verbose {
        shell.set_flag(b'v', false);
    }

    let bootstrap = asset_bootstrap_source();
    if let Err(error) = shell.run(bootstrap.as_bytes()) {
        eprintln!("ai: bundled bootstrap: {error}");
    } else {
        for (name, source) in MODULES {
            if let Err(error) = shell.run(source.as_bytes()) {
                eprintln!("ai: bundled {name}: {error}");
                break;
            }
        }
    }
    let _ = shell.take_data_result();
    if trace {
        shell.set_flag(b'x', true);
    }
    if verbose {
        shell.set_flag(b'v', true);
    }
    shell.restore_status(saved_status, saved_words);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcrs::core::Dialect;

    #[test]
    fn bundled_ai_modules_load_cleanly_in_both_dialects() {
        for dialect in [Dialect::Plan9Port, Dialect::Rakitzis] {
            let mut shell = Shell::new(dialect, "rcrs".into(), Vec::new());
            shell.set_structured_data(true);
            load(&mut shell);
            assert_eq!(shell.status(), 0, "dialect {dialect:?}");
            assert!(
                shell.functions().any(|name| name == b"ai:ask"),
                "ai:ask missing for {dialect:?}"
            );
            assert!(
                shell.functions().any(|name| name == b"ai:panel"),
                "ai:panel missing for {dialect:?}"
            );
            assert!(
                shell.functions().any(|name| name == b"ai:inbox-badge"),
                "ai:inbox-badge missing for {dialect:?}"
            );
            assert!(
                shell
                    .functions()
                    .any(|name| name == b"ai:transport-connect"),
                "ai:transport-connect missing for {dialect:?}"
            );
            assert!(
                shell.functions().any(|name| name == b"ai:_acp_send_turn"),
                "ai:_acp_send_turn missing for {dialect:?}"
            );
            assert!(
                shell.functions().any(|name| name == b"ai:_codex_send_turn"),
                "ai:_codex_send_turn missing for {dialect:?}"
            );
            assert!(
                shell
                    .functions()
                    .any(|name| name == b"ai:_claude_send_turn"),
                "ai:_claude_send_turn missing for {dialect:?}"
            );
        }
    }
}

use super::{CatalogContext, Category, entries, lookup, search};
use crate::core::{Dialect, syntax::check_with_data};
use crate::editor::DEFAULT_CHORD_TIMEOUT;

const NATIVE: CatalogContext = CatalogContext {
    dialect: Dialect::Plan9Port,
    native: true,
    interactive: true,
};

#[test]
fn catalog_search_finds_tasks_and_prefers_exact_topic_names() {
    for (query, expected) in [
        ("save draft", "editor push-line"),
        ("Reuse Argument", "editor insert-last-word"),
        ("previous cut", "editor browse-kill-ring"),
        ("previous cut", "editor yank-pop"),
    ] {
        let found = search(NATIVE, query);
        assert!(
            found.iter().any(|entry| entry.name == expected),
            "{query:?} did not find {expected:?}"
        );
    }
    let exact = search(NATIVE, ":to");
    assert_eq!(exact[0].name, ":to");
    assert!(search(NATIVE, "zzzimpossibletopic").is_empty());
}

#[test]
fn catalog_exposes_same_topic_in_classic_mode_with_availability() {
    let classic = CatalogContext {
        native: false,
        ..NATIVE
    };
    let topic = lookup(classic, Category::Command, ":to").unwrap();
    assert!(!topic.available);
    let syntax = lookup(classic, Category::Syntax, "data-pipe").unwrap();
    assert!(!syntax.available);
    assert!(
        lookup(classic, Category::Syntax, "quoting")
            .unwrap()
            .available
    );
}

#[test]
fn help_settings_match_the_sample_and_runtime_defaults() {
    let defaults = [
        (
            "rcrs_chord_timeout_ms",
            DEFAULT_CHORD_TIMEOUT.as_millis().to_string(),
        ),
        ("rcrs_keymap", "emacs".into()),
        ("rcrs_prompt_glyphs", "plain".into()),
        ("rcrs_history_private", "0".into()),
        ("RCRS_HISTORY_SIZE", "1000".into()),
        ("RCRS_HISTORY_PERSIST", "1".into()),
    ];
    let sample = include_str!("../../examples/rcrc");
    for (name, expected) in defaults {
        let setting = lookup(NATIVE, Category::Setting, name)
            .unwrap()
            .setting
            .unwrap();
        assert_eq!(setting.default, expected);
        assert!(
            sample
                .lines()
                .any(|line| line == format!("# {name}={expected}"))
        );
    }
    let prefix_hints = lookup(NATIVE, Category::Setting, "rcrs_prefix_hints").unwrap();
    assert_eq!(prefix_hints.setting.unwrap().default, "1");
    let capacity = lookup(NATIVE, Category::Setting, "RCRS_HISTORY_SIZE").unwrap();
    assert_eq!(capacity.setting.unwrap().timing, "launch");
}

#[test]
fn related_topics_resolve_and_canonical_names_are_unique_within_categories() {
    let all = entries(NATIVE);
    let ids: std::collections::HashSet<_> = all
        .iter()
        .map(|entry| (entry.category.as_str(), entry.name.as_str()))
        .collect();
    assert_eq!(ids.len(), all.len());
    for entry in &all {
        for &link in entry.related {
            assert!(
                ids.contains(&link),
                "{} links to missing {link:?}",
                entry.name
            );
        }
    }
}

#[test]
fn syntax_examples_parse_in_both_native_dialects() {
    for (dialect, entry) in [Dialect::Plan9Port, Dialect::Rakitzis]
        .into_iter()
        .flat_map(|dialect| {
            entries(NATIVE)
                .into_iter()
                .map(move |entry| (dialect, entry))
        })
        .filter(|(_, entry)| entry.category == Category::Syntax)
    {
        for example in entry.examples {
            if let Err(error) = check_with_data(example.as_bytes(), dialect, true) {
                panic!("{dialect:?} failed to parse {example:?}: {error}");
            }
        }
    }
}

#[test]
fn every_data_operation_has_an_explicit_usage_signature() {
    for &(name, short, _) in crate::data::operations::LIBRARY_SPELLINGS {
        let entry = lookup(NATIVE, Category::Command, short)
            .unwrap_or_else(|| panic!("missing help entry for {short} ({name})"));
        assert_ne!(
            entry.usage.as_deref(),
            Some(short),
            "operation {short} fell back to bare usage without explicit signature"
        );
    }
}

#[test]
fn canonical_preference_ids_resolve_in_setting_catalog() {
    for id in [
        "appearance.theme",
        "appearance.glyphs",
        "appearance.color",
        "system.terminal-integration",
        "appearance.prompt",
        "editor.keymap",
        "editor.chord-timeout",
        "editor.prefix-hints",
        "editor.external-command",
        "picker.provider",
        "completion.matching",
        "completion.option-prefix",
        "completion.trusted-directories",
        "history.private",
        "history.capacity",
        "history.retention",
        "history.persistence",
        "navigation.autocd",
        "environment.path",
        "environment.cdpath",
        "environment.home",
        "environment.exported-home",
        "environment.ifs",
    ] {
        let entry = lookup(NATIVE, Category::Setting, id)
            .unwrap_or_else(|| panic!("missing canonical setting topic {id}"));
        assert!(entry.setting.is_some(), "{id} missing setting metadata");
    }
}

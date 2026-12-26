use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
enum TokenKind {
    Ident(String),
    ColonColon,
    Punct(char),
}

#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    line: usize,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn tokenize_rust(source: &str) -> Vec<Token> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];

        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Nested block comment.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Raw string / raw byte string / raw C-string literal: r#"..."#, br#"..."#, cr#"..."#.
        if let Some(raw_start) = match_raw_string_prefix(bytes, i) {
            let hashes = raw_start.1;
            i = raw_start.0;
            while i < len {
                if bytes[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if bytes[i] == b'"' {
                    i += 1;
                    let mut matched = 0;
                    while matched < hashes && i + matched < len && bytes[i + matched] == b'#' {
                        matched += 1;
                    }
                    if matched == hashes {
                        i += matched;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Byte / C string literal: b"...", c"...".
        if (b == b'b' || b == b'c') && i + 1 < len && bytes[i + 1] == b'"' {
            i += 2;
            skip_quoted_string(bytes, &mut i, &mut line);
            continue;
        }

        // Normal string literal: "...".
        if b == b'"' {
            i += 1;
            skip_quoted_string(bytes, &mut i, &mut line);
            continue;
        }

        // Byte char literal: b'x' or b'\x..'.
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'\'' {
            if let Some(end) = match_char_literal(source, i + 1) {
                i = end;
                continue;
            }
        }

        // Char literal vs lifetime: 'a' vs 'a.
        if b == b'\'' {
            if let Some(end) = match_char_literal(source, i) {
                i = end;
                continue;
            }
            tokens.push(Token {
                kind: TokenKind::Punct('\''),
                line,
            });
            i += 1;
            continue;
        }

        // Raw identifier r#ident.
        if b == b'r' && i + 2 < len && bytes[i + 1] == b'#' && is_ident_start(bytes[i + 2]) {
            let start = i + 2;
            i = start + 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Ident(source[start..i].to_string()),
                line,
            });
            continue;
        }

        // Identifier.
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Ident(source[start..i].to_string()),
                line,
            });
            continue;
        }

        // Path separator ::
        if b == b':' && i + 1 < len && bytes[i + 1] == b':' {
            tokens.push(Token {
                kind: TokenKind::ColonColon,
                line,
            });
            i += 2;
            continue;
        }

        // Single ASCII punctuation / non-ASCII fallback.
        if b.is_ascii() {
            tokens.push(Token {
                kind: TokenKind::Punct(b as char),
                line,
            });
            i += 1;
        } else {
            let ch = source[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }

    tokens
}

fn match_raw_string_prefix(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let len = bytes.len();
    let mut j = i;
    if bytes[j] == b'b' || bytes[j] == b'c' {
        j += 1;
    }
    if j >= len || bytes[j] != b'r' {
        return None;
    }
    j += 1;
    let hash_start = j;
    while j < len && bytes[j] == b'#' {
        j += 1;
    }
    if j < len && bytes[j] == b'"' {
        Some((j + 1, j - hash_start))
    } else {
        None
    }
}

fn skip_quoted_string(bytes: &[u8], i: &mut usize, line: &mut usize) {
    let len = bytes.len();
    while *i < len {
        let b = bytes[*i];
        if b == b'\\' {
            *i += 1;
            if *i < len {
                if bytes[*i] == b'\n' {
                    *line += 1;
                }
                *i += 1;
            }
        } else if b == b'"' {
            *i += 1;
            break;
        } else {
            if b == b'\n' {
                *line += 1;
            }
            *i += 1;
        }
    }
}

fn match_char_literal(source: &str, quote_pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = quote_pos + 1;
    if i >= len {
        return None;
    }
    if bytes[i] == b'\\' {
        i += 1;
        if i >= len || bytes[i] == b'\n' {
            return None;
        }
        // Consume the escaped byte (handles '\'' and '\\') before scanning to closing `'`.
        i += 1;
        while i < len && bytes[i] != b'\'' && bytes[i] != b'\n' {
            i += 1;
        }
        return (i < len && bytes[i] == b'\'').then_some(i + 1);
    }
    if bytes[i] == b'\'' || bytes[i] == b'\n' {
        return None;
    }
    let ch = source[i..].chars().next()?;
    let after = i + ch.len_utf8();
    (after < len && bytes[after] == b'\'').then_some(after + 1)
}

/// Returns `(non_test_tokens, external_cfg_test_mod_names)`.
fn strip_cfg_test_items(tokens: &[Token]) -> (Vec<Token>, BTreeSet<String>) {
    let mut out = Vec::with_capacity(tokens.len());
    let mut external_test_mods = BTreeSet::new();
    let mut i = 0;

    while i < tokens.len() {
        if let Some(after_attr) = match_cfg_test_attr(tokens, i) {
            i = after_attr;
            // Skip any chained attributes on the same item (e.g., `#[test]`, `#[allow(...)]`).
            while let Some(next) = skip_outer_attr(tokens, i) {
                i = next;
            }
            // Check for external `#[cfg(test)] [pub(...)] mod <name>;` before skipping the item.
            let item_start = i;
            let mut paren = 0usize;
            let mut bracket = 0usize;
            while i < tokens.len() {
                match tokens[i].kind {
                    TokenKind::Punct('(') => paren += 1,
                    TokenKind::Punct(')') => paren = paren.saturating_sub(1),
                    TokenKind::Punct('[') => bracket += 1,
                    TokenKind::Punct(']') => bracket = bracket.saturating_sub(1),
                    TokenKind::Punct(';') if paren == 0 && bracket == 0 => {
                        if let Some(name) = external_mod_name(&tokens[item_start..i]) {
                            external_test_mods.insert(name);
                        }
                        i += 1;
                        break;
                    }
                    TokenKind::Punct('{') if paren == 0 && bracket == 0 => {
                        i = skip_brace_block(tokens, i);
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }

        out.push(tokens[i].clone());
        i += 1;
    }

    (out, external_test_mods)
}

fn match_cfg_test_attr(tokens: &[Token], i: usize) -> Option<usize> {
    // Matches `# [ cfg ( test ) ]`
    if i + 6 >= tokens.len() {
        return None;
    }
    if tokens[i].kind == TokenKind::Punct('#')
        && tokens[i + 1].kind == TokenKind::Punct('[')
        && matches!(&tokens[i + 2].kind, TokenKind::Ident(s) if s == "cfg")
        && tokens[i + 3].kind == TokenKind::Punct('(')
        && matches!(&tokens[i + 4].kind, TokenKind::Ident(s) if s == "test")
        && tokens[i + 5].kind == TokenKind::Punct(')')
        && tokens[i + 6].kind == TokenKind::Punct(']')
    {
        Some(i + 7)
    } else {
        None
    }
}

fn skip_outer_attr(tokens: &[Token], i: usize) -> Option<usize> {
    if i + 1 >= tokens.len()
        || tokens[i].kind != TokenKind::Punct('#')
        || tokens[i + 1].kind != TokenKind::Punct('[')
    {
        return None;
    }
    let mut j = i + 2;
    let mut depth = 1usize;
    while j < tokens.len() && depth > 0 {
        match tokens[j].kind {
            TokenKind::Punct('[') => depth += 1,
            TokenKind::Punct(']') => depth -= 1,
            _ => {}
        }
        j += 1;
    }
    Some(j)
}

fn external_mod_name(item_tokens: &[Token]) -> Option<String> {
    let mut j = 0;
    while j < item_tokens.len() {
        if matches!(&item_tokens[j].kind, TokenKind::Ident(s) if s == "mod") {
            if let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = item_tokens.get(j + 1)
            {
                return Some(name.clone());
            }
        }
        j += 1;
    }
    None
}

fn skip_brace_block(tokens: &[Token], open_brace: usize) -> usize {
    let mut j = open_brace + 1;
    let mut depth = 1usize;
    while j < tokens.len() && depth > 0 {
        match tokens[j].kind {
            TokenKind::Punct('{') => depth += 1,
            TokenKind::Punct('}') => depth -= 1,
            _ => {}
        }
        j += 1;
    }
    j
}

fn lib_modules(lib_rs: &str) -> BTreeSet<String> {
    let raw = tokenize_rust(lib_rs);
    let (tokens, _) = strip_cfg_test_items(&raw);
    let mut modules = BTreeSet::new();
    let mut depth = 0usize;
    let mut i = 0;

    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::Punct('{') => depth += 1,
            TokenKind::Punct('}') => depth = depth.saturating_sub(1),
            TokenKind::Ident(s) if depth == 0 && s == "mod" => {
                if let Some(Token {
                    kind: TokenKind::Ident(name),
                    ..
                }) = tokens.get(i + 1)
                {
                    if matches!(
                        tokens.get(i + 2).map(|t| &t.kind),
                        Some(TokenKind::Punct(';')) | Some(TokenKind::Punct('{'))
                    ) {
                        modules.insert(name.clone());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    modules
}

fn extract_edges(
    source: &str,
    owner: &str,
    modules: &BTreeSet<String>,
) -> (Vec<(usize, String)>, BTreeSet<String>) {
    let raw = tokenize_rust(source);
    let (tokens, external_test_mods) = strip_cfg_test_items(&raw);
    let mut edges = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        if matches!(&tokens[i].kind, TokenKind::Ident(s) if s == "crate")
            && matches!(
                tokens.get(i + 1).map(|t| &t.kind),
                Some(TokenKind::ColonColon)
            )
        {
            match tokens.get(i + 2) {
                Some(Token {
                    kind: TokenKind::Ident(target),
                    line,
                }) => {
                    if target != owner && modules.contains(target) {
                        edges.push((*line, target.clone()));
                    }
                    i += 3;
                    continue;
                }
                Some(Token {
                    kind: TokenKind::Punct('{'),
                    ..
                }) => {
                    // Grouped import: `crate::{foo::Bar, baz::{A, B}}`.
                    let mut j = i + 3;
                    let mut depth = 1usize;
                    let mut expect_root = true;
                    while j < tokens.len() && depth > 0 {
                        match &tokens[j].kind {
                            TokenKind::Punct('{') => {
                                depth += 1;
                                expect_root = false;
                            }
                            TokenKind::Punct('}') => {
                                depth -= 1;
                                expect_root = false;
                            }
                            TokenKind::Punct(',') if depth == 1 => {
                                expect_root = true;
                            }
                            TokenKind::Ident(target) if depth == 1 && expect_root => {
                                if target != owner && modules.contains(target) {
                                    edges.push((tokens[j].line, target.clone()));
                                }
                                expect_root = false;
                            }
                            _ if depth == 1 => {
                                expect_root = false;
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
                _ => {}
            }
        }
        i += 1;
    }

    (edges, external_test_mods)
}

fn find_cycle(
    nodes: &BTreeSet<String>,
    edges: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
) -> Option<Vec<String>> {
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Color {
        White,
        Gray,
        Black,
    }

    fn dfs(
        node: &str,
        edges: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
        color: &mut BTreeMap<String, Color>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        color.insert(node.to_string(), Color::Gray);
        stack.push(node.to_string());

        if let Some(neighbors) = edges.get(node) {
            for next in neighbors.keys() {
                match color.get(next).copied().unwrap_or(Color::White) {
                    Color::Gray => {
                        let start = stack.iter().position(|n| n == next).unwrap();
                        let mut cycle = stack[start..].to_vec();
                        cycle.push(next.clone());
                        return Some(cycle);
                    }
                    Color::White => {
                        if let Some(cycle) = dfs(next, edges, color, stack) {
                            return Some(cycle);
                        }
                    }
                    Color::Black => {}
                }
            }
        }

        stack.pop();
        color.insert(node.to_string(), Color::Black);
        None
    }

    let mut color = BTreeMap::new();
    let mut stack = Vec::new();
    for node in nodes {
        if color.get(node).copied().unwrap_or(Color::White) == Color::White {
            if let Some(cycle) = dfs(node, edges, &mut color, &mut stack) {
                return Some(cycle);
            }
        }
    }
    None
}

fn collect_module_files(src_dir: &Path, module: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let file_path = src_dir.join(format!("{module}.rs"));
    if file_path.is_file() {
        files.push(file_path);
    }
    let dir_path = src_dir.join(module);
    if dir_path.is_dir() {
        walk_rs_files(&dir_path, &mut files);
    }
    files.sort();
    files
}

fn walk_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read src module directory")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn external_mod_targets(parent_file: &Path, mod_name: &str) -> (PathBuf, PathBuf) {
    let dir = if parent_file.file_name().and_then(|n| n.to_str()) == Some("mod.rs") {
        parent_file.parent().unwrap().to_path_buf()
    } else {
        parent_file.with_extension("")
    };
    (dir.join(format!("{mod_name}.rs")), dir.join(mod_name))
}

#[test]
fn scanner_detects_direct_and_transitive_cycles_and_handles_cfg_test_forms() {
    let modules: BTreeSet<String> = ["a", "b", "c", "d"]
        .into_iter()
        .map(str::to_string)
        .collect();

    let lib_sample = r#"
        pub mod a;
        mod b;
        #[doc(hidden)]
        pub mod c;
        #[cfg(test)]
        mod ignored_test_mod;
    "#;
    assert_eq!(
        lib_modules(lib_sample),
        ["a", "b", "c"].into_iter().map(str::to_string).collect()
    );

    let source = r##"
        // crate::b::comment_edge
        /* nested /* crate::b::nested_comment */ crate::c::comment_edge */
        const S: &str = "crate::b::string_edge";
        const R: &str = r#"crate::c::raw_string_edge"#;
        const CH: char = '\'';

        #[cfg(test)]
        mod tests;

        use crate::b::RealEdgeAfterExternalCfgTest;
        use crate::{c::GroupedEdge, a::SelfIgnored};

        #[cfg(test)]
        mod inline_tests {
            use crate::d::InlineTestOnlyEdge;
        }

        #[cfg(test)]
        #[test]
        fn single_test_fn() {
            let _ = crate::d::FnTestOnlyEdge;
        }

        fn after_inline_tests<'a>(_x: &'a str) {
            let _ = crate::d::RealEdgeAfterInlineTests;
        }
    "##;

    let (found, external_mods) = extract_edges(source, "a", &modules);
    let targets: Vec<&str> = found.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(targets, vec!["b", "c", "d"]);
    assert!(external_mods.contains("tests"));

    // Direct 2-node cycle: a <-> b.
    let mut direct = BTreeMap::new();
    direct
        .entry("a".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("b".to_string(), vec!["a.rs:1".to_string()]);
    direct
        .entry("b".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("a".to_string(), vec!["b.rs:1".to_string()]);
    assert_eq!(
        find_cycle(&modules, &direct),
        Some(vec!["a".into(), "b".into(), "a".into()])
    );

    // Transitive 3-node cycle: a -> b -> c -> a.
    let mut transitive = BTreeMap::new();
    transitive
        .entry("a".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("b".to_string(), vec!["a.rs:1".to_string()]);
    transitive
        .entry("b".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("c".to_string(), vec!["b.rs:1".to_string()]);
    transitive
        .entry("c".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("a".to_string(), vec!["c.rs:1".to_string()]);
    assert_eq!(
        find_cycle(&modules, &transitive),
        Some(vec!["a".into(), "b".into(), "c".into(), "a".into()])
    );

    // Pure DAG: a -> b -> c, a -> c.
    let mut dag = BTreeMap::new();
    dag.entry("a".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("b".to_string(), vec!["a.rs:1".to_string()]);
    dag.entry("a".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("c".to_string(), vec!["a.rs:2".to_string()]);
    dag.entry("b".to_string())
        .or_insert_with(BTreeMap::new)
        .insert("c".to_string(), vec!["b.rs:1".to_string()]);
    assert_eq!(find_cycle(&modules, &dag), None);
}

#[test]
fn scanner_handles_escaped_quote_char_literals_adjacent_to_strings() {
    let modules: BTreeSet<String> = ["a", "b"].into_iter().map(str::to_string).collect();
    let source = r#"
        const Q: [char; 2] = ['\'','"'];
        use crate::b::AfterCharLiteral;
        const B: [u8; 2] = [b'\'',b'"'];
        use crate::b::AfterByteLiteral;
    "#;
    let (found, _) = extract_edges(source, "a", &modules);
    let targets: Vec<&str> = found.iter().map(|(_, t)| t.as_str()).collect();
    assert_eq!(targets, vec!["b", "b"]);
}

#[test]
fn library_module_graph_is_acyclic_and_respects_layer_boundaries() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let lib_rs = fs::read_to_string(src_dir.join("lib.rs")).expect("read src/lib.rs");
    let modules = lib_modules(&lib_rs);

    assert!(
        modules.contains("actions")
            && modules.contains("analysis")
            && modules.contains("completion")
            && modules.contains("core")
            && modules.contains("data")
            && modules.contains("editor")
            && modules.contains("help_catalog")
            && modules.contains("themes")
            && modules.contains("unix"),
        "expected core library modules in src/lib.rs, found: {modules:?}"
    );

    let mut edges: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();

    for module in &modules {
        let files = collect_module_files(&src_dir, module);
        let mut excluded_test_files: BTreeSet<PathBuf> = BTreeSet::new();
        let mut excluded_test_dirs: BTreeSet<PathBuf> = BTreeSet::new();
        let mut parsed_files: Vec<(PathBuf, Vec<(usize, String)>)> = Vec::new();

        for path in files {
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
            let (file_edges, external_test_mods) = extract_edges(&source, module, &modules);
            for test_mod in external_test_mods {
                let (file_candidate, dir_candidate) = external_mod_targets(&path, &test_mod);
                excluded_test_files.insert(file_candidate);
                excluded_test_dirs.insert(dir_candidate);
            }
            parsed_files.push((path, file_edges));
        }

        for (path, file_edges) in parsed_files {
            if excluded_test_files.contains(&path)
                || excluded_test_dirs.iter().any(|dir| path.starts_with(dir))
            {
                continue;
            }
            let rel = path
                .strip_prefix(manifest_dir)
                .unwrap_or(&path)
                .display()
                .to_string();
            for (line, target) in file_edges {
                edges
                    .entry(module.clone())
                    .or_default()
                    .entry(target)
                    .or_default()
                    .push(format!("{rel}:{line}"));
            }
        }
    }

    if let Some(cycle) = find_cycle(&modules, &edges) {
        let mut details = String::new();
        for pair in cycle.windows(2) {
            let from = &pair[0];
            let to = &pair[1];
            let sites = edges
                .get(from)
                .and_then(|m| m.get(to))
                .cloned()
                .unwrap_or_default();
            details.push_str(&format!("\n  {from} -> {to}: {}", sites.join(", ")));
        }
        panic!(
            "library module dependency cycle detected: {}{details}",
            cycle.join(" -> ")
        );
    }

    assert!(
        edges.get("data").is_none_or(BTreeMap::is_empty),
        "data must be a pure Layer 0 leaf with zero outgoing internal edges, found: {:?}",
        edges.get("data")
    );

    let incoming_to_editor: BTreeMap<&String, &Vec<String>> = edges
        .iter()
        .filter_map(|(from, targets)| targets.get("editor").map(|sites| (from, sites)))
        .collect();
    assert!(
        incoming_to_editor.is_empty(),
        "editor must be a Layer 6 top module with zero incoming internal edges, found: {incoming_to_editor:?}"
    );

    let analysis_edges = edges.get("analysis");
    let forbidden_analysis_targets: Vec<(&str, &Vec<String>)> = ["completion", "editor"]
        .into_iter()
        .filter_map(|target| {
            analysis_edges
                .and_then(|m| m.get(target))
                .map(|sites| (target, sites))
        })
        .collect();
    assert!(
        forbidden_analysis_targets.is_empty(),
        "analysis must not depend on completion or editor, found: {forbidden_analysis_targets:?}"
    );
}

fn syntax_boundary_violations(
    source: &str,
    allow_single_super: bool,
    allowed_submods: &[(&str, Option<&str>)],
) -> Vec<(usize, String)> {
    let lines: Vec<&str> = source.lines().collect();
    let raw = tokenize_rust(source);
    let (tokens, _) = strip_cfg_test_items(&raw);
    let mut violations = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        // Detect `#[path = "..."]` attributes and allow only explicitly listed submodule paths.
        if tokens[i].kind == TokenKind::Punct('#')
            && matches!(
                tokens.get(i + 1).map(|t| &t.kind),
                Some(TokenKind::Punct('['))
            )
            && matches!(
                tokens.get(i + 2).map(|t| &t.kind),
                Some(TokenKind::Ident(attr)) if attr == "path"
            )
        {
            let attr_line = tokens[i].line;
            let after_attr = skip_outer_attr(&tokens, i).unwrap_or(i + 1);
            let allowed = matches!(
                (
                    tokens.get(after_attr).map(|t| &t.kind),
                    tokens.get(after_attr + 1).map(|t| &t.kind),
                    tokens.get(after_attr + 2).map(|t| &t.kind),
                ),
                (
                    Some(TokenKind::Ident(kw)),
                    Some(TokenKind::Ident(name)),
                    Some(TokenKind::Punct(';')),
                ) if kw == "mod"
                    && allowed_submods.iter().any(|(allowed_name, expected_path)| {
                        allowed_name == &name.as_str()
                            && expected_path.is_some_and(|path| {
                                lines
                                    .get(attr_line.saturating_sub(1))
                                    .is_some_and(|line| line.contains(&format!("\"{path}\"")))
                            })
                    })
            );
            if !allowed {
                violations.push((attr_line, "#[path]".to_string()));
            }
            i = after_attr;
            continue;
        }

        // Detect any non-test `mod <name>` outside the allowed submodule list.
        if matches!(&tokens[i].kind, TokenKind::Ident(s) if s == "mod")
            && let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(i + 1)
        {
            if !allowed_submods
                .iter()
                .any(|(allowed_name, _)| allowed_name == &name.as_str())
            {
                violations.push((tokens[i].line, format!("mod {name}")));
            }
            i += 2;
            continue;
        }

        let prev_is_use =
            i > 0 && matches!(&tokens[i - 1].kind, TokenKind::Ident(prev) if prev == "use");
        let next_is_colon = matches!(
            tokens.get(i + 1).map(|t| &t.kind),
            Some(TokenKind::ColonColon)
        );
        match &tokens[i].kind {
            TokenKind::Ident(s) if s == "crate" && (next_is_colon || prev_is_use) => {
                violations.push((tokens[i].line, "crate".to_string()));
                i += if next_is_colon { 2 } else { 1 };
            }
            TokenKind::Ident(s) if s == "super" && (next_is_colon || prev_is_use) => {
                if !allow_single_super {
                    violations.push((tokens[i].line, "super".to_string()));
                    i += if next_is_colon { 2 } else { 1 };
                    while matches!(tokens.get(i).map(|t| &t.kind), Some(TokenKind::Ident(s)) if s == "super")
                    {
                        i += 1;
                        if matches!(tokens.get(i).map(|t| &t.kind), Some(TokenKind::ColonColon)) {
                            i += 1;
                        }
                    }
                } else if next_is_colon
                    && matches!(
                        tokens.get(i + 2).map(|t| &t.kind),
                        Some(TokenKind::Ident(next)) if next == "super"
                    )
                {
                    violations.push((tokens[i].line, "super::super".to_string()));
                    i += 3;
                    while matches!(
                        (
                            tokens.get(i).map(|t| &t.kind),
                            tokens.get(i + 1).map(|t| &t.kind),
                        ),
                        (Some(TokenKind::ColonColon), Some(TokenKind::Ident(next))) if next == "super"
                    ) {
                        i += 2;
                    }
                    if matches!(tokens.get(i).map(|t| &t.kind), Some(TokenKind::ColonColon)) {
                        i += 1;
                    }
                } else if next_is_colon
                    && matches!(
                        tokens.get(i + 2).map(|t| &t.kind),
                        Some(TokenKind::Punct('{'))
                    )
                {
                    let end = skip_brace_block(&tokens, i + 2);
                    let mut j = i + 3;
                    while j < end {
                        match &tokens[j].kind {
                            TokenKind::Ident(inner) if inner == "crate" => {
                                violations.push((tokens[j].line, "crate".to_string()));
                                j += 1;
                            }
                            TokenKind::Ident(inner) if inner == "super" => {
                                violations.push((tokens[j].line, "super::super".to_string()));
                                j += 1;
                                while matches!(
                                    (
                                        tokens.get(j).map(|t| &t.kind),
                                        tokens.get(j + 1).map(|t| &t.kind),
                                    ),
                                    (Some(TokenKind::ColonColon), Some(TokenKind::Ident(next))) if next == "super"
                                ) {
                                    j += 2;
                                }
                            }
                            _ => j += 1,
                        }
                    }
                    i = end;
                } else {
                    i += if next_is_colon { 2 } else { 1 };
                }
            }
            _ => i += 1,
        }
    }

    violations
}

#[test]
fn syntax_boundary_scanner_detects_forbidden_crate_and_outer_super_paths() {
    let sample = r##"
        // crate::data::Value
        const S: &str = "super::Error";
        #[path = "syntax/layout.rs"]
        mod layout;
        pub(crate) struct Word;
        pub(super) fn parse() {}
        use super::{Command, Dialect};
        use crate::core::Dialect as OuterDialect;
        fn helper() {
            let _ = crate::data::Value;
            let _ = super::Error;
            let _ = super::super::format::function_body;
        }
        use super::{Error, super::Other, super::super::Deep};

        #[cfg(test)]
        mod tests {
            use crate::data::Value;
            use super::super::format;
        }
    "##;

    let strict = syntax_boundary_violations(sample, false, &[("layout", Some("syntax/layout.rs"))]);
    assert_eq!(
        strict
            .iter()
            .map(|(_, kind)| kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "super", "crate", "crate", "super", "super", "super", "super", "super",
        ]
    );

    let submodule =
        syntax_boundary_violations(sample, true, &[("layout", Some("syntax/layout.rs"))]);
    assert_eq!(
        submodule
            .iter()
            .map(|(_, kind)| kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "crate",
            "crate",
            "super::super",
            "super::super",
            "super::super"
        ]
    );

    let bypasses = r##"
        use super::super as core_mod;
        use super::{self, super as core_mod2};
        use crate as root_mod;
        use super as parent_mod;
        #[path = "../format.rs"]
        mod sneaky;
        #[path = "../format.rs"]
        mod layout;
        mod inline_sneaky {}
    "##;
    let strict_bypasses =
        syntax_boundary_violations(bypasses, false, &[("layout", Some("syntax/layout.rs"))]);
    assert_eq!(
        strict_bypasses
            .iter()
            .map(|(_, kind)| kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "super",
            "super",
            "crate",
            "super",
            "#[path]",
            "mod sneaky",
            "#[path]",
            "mod inline_sneaky",
        ]
    );
    let sub_bypasses = syntax_boundary_violations(bypasses, true, &[]);
    assert_eq!(
        sub_bypasses
            .iter()
            .map(|(_, kind)| kind.as_str())
            .collect::<Vec<_>>(),
        vec![
            "super::super",
            "super::super",
            "crate",
            "#[path]",
            "mod sneaky",
            "#[path]",
            "mod layout",
            "mod inline_sneaky",
        ]
    );
}

#[test]
fn syntax_module_has_no_internal_crate_dependencies() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let syntax_dir = manifest_dir.join("src/core/syntax");
    let mut subfiles = Vec::new();
    walk_rs_files(&syntax_dir, &mut subfiles);
    assert_eq!(
        subfiles,
        vec![syntax_dir.join("layout.rs")],
        "unexpected files under src/core/syntax/; update syntax_module_has_no_internal_crate_dependencies to audit them"
    );

    for (rel, allow_single_super, allowed_submods) in [
        (
            "src/core/syntax.rs",
            false,
            &[("layout", Some("syntax/layout.rs"))][..],
        ),
        ("src/core/syntax/layout.rs", true, &[][..]),
    ] {
        let path = manifest_dir.join(rel);
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let violations = syntax_boundary_violations(&source, allow_single_super, allowed_submods);
        assert!(
            violations.is_empty(),
            "{rel} must not depend on internal crate or outer parent modules outside #[cfg(test)], found: {violations:?}"
        );
    }
}

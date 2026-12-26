use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: u64,
}

impl Client {
    fn spawn(params: Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rcrs"))
            .arg("--lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut client = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 0,
        };
        let initialize = client.request("initialize", params);
        assert_eq!(initialize["capabilities"]["experimental"]["rcrsHelp"], 1);
        assert_eq!(
            initialize["capabilities"]["documentFormattingProvider"],
            true
        );
        client.notify("initialized", json!({}));
        client
    }

    fn send(&mut self, packet: Value) {
        let json = packet.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{json}", json.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut header = String::new();
        let mut length = None;
        loop {
            header.clear();
            assert_ne!(
                self.output.read_line(&mut header).unwrap(),
                0,
                "LSP stream closed"
            );
            if header == "\r\n" {
                break;
            }
            if let Some(number) = header.strip_prefix("Content-Length: ") {
                length = Some(number.trim().parse::<usize>().unwrap());
            }
        }
        let mut bytes = vec![0; length.unwrap()];
        self.output.read_exact(&mut bytes).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}));
        loop {
            let reply = self.receive();
            if reply["id"] == id {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc":"2.0", "method":method, "params":params}));
    }

    fn open(&mut self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"languageId":"rcrs","version":1,"text":text}}),
        );
    }

    fn diagnostics(&mut self) -> Value {
        let packet = self.receive();
        assert_eq!(packet["method"], "textDocument/publishDiagnostics");
        packet["params"].clone()
    }

    fn stop(mut self) {
        assert_eq!(self.request("shutdown", Value::Null), Value::Null);
        self.notify("exit", Value::Null);
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn at(uri: &str, line: u32, character: u32) -> Value {
    json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}})
}

fn byte_offset(text: &str, position: &Value) -> usize {
    let line = position["line"].as_u64().unwrap() as usize;
    let column = position["character"].as_u64().unwrap() as usize;
    let mut start = 0;
    for _ in 0..line {
        let end = start + text[start..].find(['\r', '\n']).unwrap();
        start = end
            + if text[end..].starts_with("\r\n") {
                2
            } else {
                1
            };
    }
    let content = text[start..].split(['\r', '\n']).next().unwrap();
    let mut utf16 = 0;
    for (offset, ch) in content.char_indices() {
        if utf16 == column {
            return start + offset;
        }
        utf16 += ch.len_utf16();
    }
    assert_eq!(utf16, column);
    start + content.len()
}

fn apply_text_edits(source: &str, result: &Value) -> String {
    let edits = result.as_array().unwrap();
    let mut actual = source.to_owned();
    let mut next_start = source.len();
    for edit in edits.iter().rev() {
        let start = byte_offset(source, &edit["range"]["start"]);
        let end = byte_offset(source, &edit["range"]["end"]);
        assert!(end <= next_start);
        actual.replace_range(start..end, edit["newText"].as_str().unwrap());
        next_start = start;
    }
    actual
}

#[test]
fn formats_unsaved_buffers_with_utf16_edits() {
    use rcrs::core::{Dialect, source_format::format_source};

    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///unsaved.rc";
    let params = json!({"textDocument":{"uri":uri},"options":{"tabSize":8,"insertSpaces":false}});
    let mut version = 1;
    for source in [
        "echo '😀'   first\r\nfn f { echo  ok }\r\n",
        "echo '😀'   first\r\nfn f { echo  ok }\n",
    ] {
        if version == 1 {
            client.open(uri, source);
        } else {
            client.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":source}]}));
        }
        assert_eq!(client.diagnostics()["diagnostics"], json!([]));
        let result = client.request("textDocument/formatting", params.clone());
        assert!(!result.as_array().unwrap().is_empty());
        let actual = apply_text_edits(source, &result);
        let expected = format_source(source.as_bytes(), Dialect::Plan9Port, true).unwrap();
        assert_eq!(actual.as_bytes(), expected.bytes);
        assert!(actual.contains("    echo ok"));

        version += 1;
        client.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":actual}]}));
        assert_eq!(client.diagnostics()["diagnostics"], json!([]));
        assert_eq!(
            client.request("textDocument/formatting", params.clone()),
            json!([])
        );
        version += 1;
    }

    client.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":"fn f {\r\n    echo '😀'\r\n"}]}));
    assert!(
        !client.diagnostics()["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(client.request("textDocument/formatting", params), json!([]));
    client.stop();
}

#[test]
fn formats_edits_after_a_lone_carriage_return() {
    use rcrs::core::{Dialect, source_format::format_source};

    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///lone-cr.rc";
    let source = "echo a\rb   c\n";
    client.open(uri, source);
    client.diagnostics();
    let result = client.request(
        "textDocument/formatting",
        json!({"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}}),
    );
    let expected = format_source(source.as_bytes(), Dialect::Plan9Port, true).unwrap();
    assert_eq!(apply_text_edits(source, &result).as_bytes(), expected.bytes);
    client.stop();
}

#[test]
fn formatting_follows_live_syntax_settings() {
    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///syntax-settings.rc";
    let source = "echo hi |>  :to json\n";
    let params = json!({"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}});
    client.open(uri, source);
    client.diagnostics();
    let native = client.request("textDocument/formatting", params.clone());
    assert_eq!(apply_text_edits(source, &native), "echo hi |> :to json\n");

    client.notify(
        "workspace/didChangeConfiguration",
        json!({"settings":{"rcrs":{"rc_compat":true}}}),
    );
    client.diagnostics();
    let classic = client.request("textDocument/formatting", params);
    assert_eq!(
        apply_text_edits(source, &classic),
        "echo hi | >  :to json\n"
    );
    client.stop();
}

#[test]
fn catalog_is_available_before_opening_documents() {
    let mut client =
        Client::spawn(json!({"capabilities":{}, "initializationOptions":{"rc_compat":true}}));
    let action = client.request(
        "rcrs/help",
        json!({"category":"action","name":"editor push-line"}),
    );
    assert_eq!(action[0]["name"], "editor push-line");
    let search = client.request("rcrs/help", json!({"query":"save draft"}));
    assert!(
        search
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry == &action[0])
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rcrs"))
        .args([
            "--structured-data",
            "-c",
            "help search save draft |> :to json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let shell: Value = serde_json::from_slice(&output.stdout).unwrap();
    let shell_topic = shell
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == action[0]["name"])
        .unwrap();
    assert_eq!(action[0]["usage"], shell_topic["usage"]);
    assert_eq!(action[0]["summary"], shell_topic["summary"]);
    let pipe = client.request("rcrs/help", json!({"category":"syntax","name":"data-pipe"}));
    assert_eq!(pipe[0]["available"], false);
    client.stop();
}

#[test]
fn hover_definition_and_symbols_report_source_and_catalog_together() {
    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///rcrc";
    client.open(uri, "fn cd { builtin cd $* }\ncd /tmp\nfn cd { builtin cd $* }\ncd /opt\nfn cd\ncd /var\nbind emacs ctrl-o editor push-line\n");
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    let hover = client.request("textDocument/hover", at(uri, 1, 1));
    let content = hover["contents"]["value"].as_str().unwrap();
    assert!(content.contains("cd [DIRECTORY]"), "{content}");
    assert!(content.contains("Function defined in source"), "{content}");
    for (call, definition) in [(1, 0), (3, 2)] {
        let result = client.request("textDocument/definition", at(uri, call, 1));
        assert_eq!(
            result[0]["range"]["start"],
            json!({"line":definition,"character":3})
        );
    }
    assert_eq!(
        client.request("textDocument/definition", at(uri, 5, 1)),
        json!([])
    );
    let symbols = client.request(
        "textDocument/documentSymbol",
        json!({"textDocument":{"uri":uri}}),
    );
    assert_eq!(symbols.as_array().unwrap().len(), 2);
    let hover = client.request("textDocument/hover", at(uri, 6, 2));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("bind MAP KEYS")
    );
    client.stop();
}

#[test]
fn utf16_diagnostics_and_completion_follow_document_changes() {
    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///rcrc";
    client.open(
        uri,
        "echo '😀e\u{301}' )\r\nbind emacs ctrl-o editor 'push-l'\r\n",
    );
    let diagnostics = client.diagnostics();
    assert_eq!(
        diagnostics["diagnostics"][0]["range"]["start"],
        json!({"line":0,"character":12})
    );
    let items = client.request("textDocument/completion", at(uri, 1, 30));
    let item = items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["label"] == "push-line")
        .unwrap();
    assert_eq!(
        item["textEdit"]["range"],
        json!({"start":{"line":1,"character":25},"end":{"line":1,"character":33}})
    );
    let shell_source = "bind emacs ctrl-o editor 'push-l'";
    let completion = rcrs::completion::Registry::default()
        .complete_without_worker(shell_source, 30, &rcrs::completion::Environment::default())
        .unwrap();
    let shell_choice = completion
        .choices
        .iter()
        .find(|choice| choice.display == "push-line")
        .unwrap();
    assert_eq!(item["detail"], shell_choice.description.as_deref().unwrap());
    let resolved = client.request("completionItem/resolve", item.clone());
    assert!(
        resolved["documentation"]["value"]
            .as_str()
            .unwrap()
            .contains("editor push-line")
    );
    client.notify("textDocument/didChange", json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"echo '😀e\u{301}'\r\n"}]}));
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    client.notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}));
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    client.stop();
}

#[test]
fn branches_and_deferred_calls_expose_possible_definitions() {
    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///branches.rc";
    client.open(
        uri,
        concat!(
            "fn invoke { target }\n",
            "if (true) { fn target { echo yes } }\n",
            "target\n",
            "fn target { echo later }\n",
        ),
    );
    assert_eq!(client.diagnostics()["diagnostics"], json!([]));
    let branch = client.request("textDocument/definition", at(uri, 2, 1));
    assert_eq!(branch.as_array().unwrap().len(), 1);
    assert_eq!(branch[0]["range"]["start"]["line"], 1);
    let hover = client.request("textDocument/hover", at(uri, 2, 1));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("may be absent")
    );
    let deferred = client.request("textDocument/definition", at(uri, 0, 14));
    assert_eq!(deferred.as_array().unwrap().len(), 2);
    client.stop();
}

#[test]
fn workspace_sources_are_bounded_and_cycles_terminate() {
    use std::{fs, os::unix::fs::symlink};
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("rcrs-lsp-{}", std::process::id()));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    let _cleanup = Cleanup(root.clone());
    fs::write(
        workspace.join("first.rc"),
        ". ./second.rc\nfn first { echo first }\n",
    )
    .unwrap();
    fs::write(
        workspace.join("second.rc"),
        ". ./first.rc\nfn second { echo second }\n",
    )
    .unwrap();
    fs::write(
        workspace.join("computed.rc"),
        "fn computed { echo wrong }\n",
    )
    .unwrap();
    fs::write(root.join("outside.rc"), "fn outside { echo wrong }\n").unwrap();
    symlink(root.join("outside.rc"), workspace.join("escape.rc")).unwrap();

    let root_uri = format!("file://{}", workspace.display());
    let entry = format!("{root_uri}/rcrc");
    let second = format!("{root_uri}/second.rc");
    let mut client = Client::spawn(json!({"capabilities":{}, "rootUri": root_uri}));
    client.open(
        &entry,
        ". ./first.rc\nfile=./computed.rc\n. $file\n. ./escape.rc\nsecond\ncomputed\noutside\n",
    );
    client.diagnostics();
    let definition = client.request("textDocument/definition", at(&entry, 4, 2));
    assert_eq!(definition[0]["uri"], second);
    assert_eq!(definition[0]["range"]["start"]["line"], 1);
    assert_eq!(
        client.request("textDocument/definition", at(&entry, 5, 2)),
        json!([])
    );
    assert_eq!(
        client.request("textDocument/definition", at(&entry, 6, 2)),
        json!([])
    );

    client.open(
        &second,
        ". ./first.rc\n# unsaved edit\nfn second { echo updated }\n",
    );
    client.diagnostics();
    let updated = client.request("textDocument/definition", at(&entry, 4, 2));
    assert_eq!(updated[0]["range"]["start"]["line"], 2);
    client.stop();
}

struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn newer_versions_survive_back_to_back_changes_and_cancel_requests() {
    let mut client = Client::spawn(json!({"capabilities":{}}));
    let uri = "file:///rapid.rc";
    client.open(uri, "echo old\n");
    client.diagnostics();
    for (version, source) in [
        (2, "echo )\n"),
        (3, "fn newest { echo ok }\n"),
        (2, "fn stale { echo old }\n"),
    ] {
        client.notify(
            "textDocument/didChange",
            json!({
                "textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":source}]
            }),
        );
    }
    client.send(json!({"jsonrpc":"2.0","id":"cancel-me","method":"textDocument/documentSymbol","params":{"textDocument":{"uri":uri}}}));
    client.notify("$/cancelRequest", json!({"id":"cancel-me"}));
    loop {
        let reply = client.receive();
        if reply["id"] == "cancel-me" {
            // A request finishing ahead of the cancel notification may respond normally.
            assert!(
                reply["error"]["code"] == -32800 || reply["result"][0]["name"] == "newest",
                "{reply}"
            );
            break;
        }
    }
    let symbols = client.request(
        "textDocument/documentSymbol",
        json!({"textDocument":{"uri":uri}}),
    );
    assert_eq!(symbols[0]["name"], "newest");
    client.stop();
}

#[test]
fn native_advisories_keep_severity_and_utf16_spans() {
    let mut client = Client::spawn(json!({}));
    let uri = "file:///native-advisories.rcrs";
    client.open(uri, "echo '😀'; :read json path | cat\n:parse json 42\n");
    let packet = client.receive();
    assert_eq!(packet["method"], "textDocument/publishDiagnostics");
    let diagnostics = packet["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 2, "{packet}");
    assert_eq!(diagnostics[0]["code"], "structured-command-application");
    assert_eq!(diagnostics[0]["severity"], 2);
    assert_eq!(
        diagnostics[0]["range"],
        json!({
            "start":{"line":0,"character":11},
            "end":{"line":0,"character":16},
        })
    );
    assert_eq!(diagnostics[1]["code"], "unused-structured-result");
    assert_eq!(diagnostics[1]["severity"], 3);
}

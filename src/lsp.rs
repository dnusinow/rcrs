//! LSP 3.17 stdio adapter for the shared analyzer.
mod text;
mod transport;
mod workspace;

use rcrs::analysis::{self, Analysis, Options};
use rcrs::core::{Dialect, source_format::format_source};
use rcrs::help_catalog::{self, Category, Entry};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use text::{Lines, Position};
use workspace::Workspace;

struct Document {
    text: String,
    version: Option<i64>,
    lines: Lines,
    analysis: Analysis,
}

impl Document {
    fn new(text: String, version: Option<i64>, options: Options) -> Self {
        let lines = Lines::new(&text);
        let analysis = analysis::analyze(text.as_bytes(), options, analysis::Input::File);
        Self {
            text,
            version,
            lines,
            analysis,
        }
    }

    fn diagnostics(&self, uri: &str) -> Value {
        let diagnostics: Vec<_> = self
            .analysis
            .diagnostics
            .iter()
            .map(|entry| {
                json!({
                    "range": self.lines.range(&self.text, entry.range.clone()),
                    "severity": match entry.severity {
                        "warning" => 2,
                        "information" => 3,
                        _ => 1,
                    },
                    "code": entry.code,
                    "source": "rcrs",
                    "message": entry.message,
                })
            })
            .collect();
        notification(
            "textDocument/publishDiagnostics",
            json!({
                "uri":uri, "version": self.version, "diagnostics": diagnostics,
            }),
        )
    }
}

#[derive(Default)]
struct QueueState {
    pending: BTreeSet<String>,
    canceled: BTreeSet<String>,
    revisions: BTreeMap<String, (u64, Option<i64>)>,
}

impl QueueState {
    fn record(&mut self, packet: &Value, sequence: u64) {
        match packet["method"].as_str() {
            Some("$/cancelRequest") => {
                let id = packet["params"]["id"].to_string();
                if self.pending.contains(&id) {
                    self.canceled.insert(id);
                }
            }
            Some("textDocument/didOpen" | "textDocument/didChange" | "textDocument/didClose") => {
                let text = &packet["params"]["textDocument"];
                if let Some(uri) = text["uri"].as_str() {
                    let version = text["version"].as_i64();
                    let current = self.revisions.get(uri).and_then(|(_, version)| *version);
                    if version.zip(current).is_none_or(|(next, old)| next > old) {
                        self.revisions.insert(uri.to_owned(), (sequence, version));
                    }
                }
            }
            Some(_) => {
                if let Some(id) = packet.get("id") {
                    self.pending.insert(id.to_string());
                }
            }
            _ => {}
        }
    }

    fn stale(&self, uri: &str, sequence: u64) -> bool {
        self.revisions
            .get(uri)
            .is_some_and(|(latest, _)| *latest > sequence)
    }
}

enum Wire {
    Packet(u64, Value),
    ParseError,
    Io(io::Error),
}

pub(super) fn serve(
    mut input: impl BufRead + Send + 'static,
    mut output: impl Write,
    options: Options,
) -> io::Result<i32> {
    let queue = Arc::new(Mutex::new(QueueState::default()));
    let reader_state = Arc::clone(&queue);
    let (tx, rx) = mpsc::sync_channel(32);
    thread::Builder::new()
        .name("rcrs-lsp-input".into())
        .spawn(move || {
            for sequence in 1.. {
                let message = match transport::read(&mut input) {
                    Ok(Some(Ok(packet))) => {
                        reader_state.lock().unwrap().record(&packet, sequence);
                        Wire::Packet(sequence, packet)
                    }
                    Ok(Some(Err(_))) => Wire::ParseError,
                    Ok(None) => break,
                    Err(error) => {
                        let _ = tx.send(Wire::Io(error));
                        break;
                    }
                };
                if tx.send(message).is_err() {
                    break;
                }
            }
        })?;

    let mut server = Server {
        base: options,
        options,
        workspace: Workspace::default(),
        open: BTreeMap::new(),
        phase: Phase::Starting,
    };
    for message in rx {
        let (sequence, message) = match message {
            Wire::Packet(sequence, message) => (sequence, message),
            Wire::ParseError => {
                transport::write(&mut output, &error(Value::Null, -32700, "invalid JSON"))?;
                continue;
            }
            Wire::Io(error) => return Err(error),
        };
        let id = message.get("id").cloned();
        let method = message["method"].as_str();
        if message["jsonrpc"] != "2.0"
            || method.is_none()
            || id
                .as_ref()
                .is_some_and(|id| !id.is_string() && !id.is_i64() && !id.is_null())
        {
            transport::write(
                &mut output,
                &error(id.unwrap_or(Value::Null), -32600, "invalid request"),
            )?;
            continue;
        }
        let method = method.unwrap();
        let params = &message["params"];
        if let Some(id) = id {
            let key = id.to_string();
            let lifecycle = matches!(method, "initialize" | "shutdown");
            let early_error = {
                let state = queue.lock().unwrap();
                if !lifecycle && state.canceled.contains(&key) {
                    Some((-32800, "request canceled"))
                } else if method.starts_with("textDocument/")
                    && uri_from(params).is_some_and(|uri| state.stale(uri, sequence))
                {
                    Some((-32801, "document changed"))
                } else {
                    None
                }
            };
            let outcome = early_error.map_or_else(|| server.request(method, params), Err);
            let mut state = queue.lock().unwrap();
            state.pending.remove(&key);
            let canceled = state.canceled.remove(&key);
            let modified = method.starts_with("textDocument/")
                && uri_from(params).is_some_and(|uri| state.stale(uri, sequence));
            let response = match outcome {
                Ok(_) if canceled && !lifecycle => error(id, -32800, "request canceled"),
                Ok(_) if modified => error(id, -32801, "document changed"),
                Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                Err((code, message)) => error(id, code, message),
            };
            drop(state);
            transport::write(&mut output, &response)?;
        } else if method == "exit" {
            return Ok(i32::from(server.phase != Phase::Stopped));
        } else if server.phase == Phase::Ready {
            for packet in server.notify(method, params) {
                let is_latest = uri_from_diagnostic(&packet)
                    .is_none_or(|uri| !queue.lock().unwrap().stale(uri, sequence));
                if is_latest {
                    transport::write(&mut output, &packet)?;
                }
            }
        }
    }
    Ok(i32::from(server.phase != Phase::Stopped))
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn uri_from(params: &Value) -> Option<&str> {
    params["textDocument"]["uri"].as_str()
}

fn uri_from_diagnostic(packet: &Value) -> Option<&str> {
    packet["params"]["uri"].as_str()
}

#[derive(PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    Stopped,
}

struct Server {
    base: Options,
    options: Options,
    workspace: Workspace,
    open: BTreeMap<String, Document>,
    phase: Phase,
}

type RequestResult<T = Value> = std::result::Result<T, (i32, &'static str)>;
const INVALID_PARAMS: (i32, &str) = (-32602, "invalid parameters");

#[derive(Default, Deserialize)]
#[serde(default)]
struct Settings {
    dialect: Option<String>,
    #[serde(alias = "rcCompat")]
    rc_compat: Option<bool>,
    cwd: Option<PathBuf>,
    path: Option<Vec<PathBuf>>,
}

impl Settings {
    fn apply(self, base: Options, workspace: &mut Workspace) -> Option<Options> {
        let dialect = match self.dialect.as_deref() {
            None => base.dialect,
            Some("plan9port") => Dialect::Plan9Port,
            Some("rakitzis") => Dialect::Rakitzis,
            _ => return None,
        };
        if self.cwd.as_ref().is_some_and(|cwd| !cwd.is_absolute()) {
            return None;
        }
        workspace.cwd = self.cwd;
        workspace.path = self.path.unwrap_or_default();
        Some(Options {
            dialect,
            rc_compat: self.rc_compat.unwrap_or(base.rc_compat),
        })
    }
}

impl Server {
    fn request(&mut self, method: &str, params: &Value) -> RequestResult {
        match (method, &self.phase) {
            ("initialize", Phase::Starting) => {
                let mut workspace = Workspace {
                    roots: workspace::roots(params),
                    ..Workspace::default()
                };
                let settings: Settings = if params["initializationOptions"].is_null() {
                    Settings::default()
                } else {
                    serde_json::from_value(params["initializationOptions"].clone())
                        .map_err(|_| INVALID_PARAMS)?
                };
                self.options = settings
                    .apply(self.base, &mut workspace)
                    .ok_or(INVALID_PARAMS)?;
                self.workspace = workspace;
                self.phase = Phase::Ready;
                return Ok(json!({
                    "serverInfo":{"name":"rcrs", "version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{
                        "positionEncoding":"utf-16",
                        "textDocumentSync":{"openClose":true,"change":1},
                        "hoverProvider":true,
                        "definitionProvider":true,
                        "documentSymbolProvider":true,
                        "documentFormattingProvider":true,
                        "completionProvider":{"resolveProvider":true},
                        "experimental":{"rcrsHelp":1}
                    }
                }));
            }
            (_, Phase::Starting) => return Err((-32002, "server not initialized")),
            (_, Phase::Stopped) | ("initialize", _) => {
                return Err((-32600, "invalid lifecycle request"));
            }
            ("shutdown", Phase::Ready) => {
                self.phase = Phase::Stopped;
                return Ok(Value::Null);
            }
            _ => {}
        }
        match method {
            "rcrs/help" => self.help(params),
            "completionItem/resolve" => self.resolve(params),
            "textDocument/documentSymbol" => self.symbols(params),
            "textDocument/formatting" => self.format_document(params),
            "textDocument/completion" => self.complete(params),
            "textDocument/hover" | "textDocument/definition" => self.inspect(method, params),
            _ => Err((-32601, "method not found")),
        }
    }

    fn notify(&mut self, method: &str, params: &Value) -> Vec<Value> {
        let document = &params["textDocument"];
        match (method, document["uri"].as_str()) {
            ("textDocument/didOpen", Some(uri)) => {
                let (Some(text), Some(version)) =
                    (document["text"].as_str(), document["version"].as_i64())
                else {
                    return Vec::new();
                };
                if self.open.contains_key(uri) {
                    return Vec::new();
                }
                let document = Document::new(text.to_owned(), Some(version), self.options);
                let diagnostics = document.diagnostics(uri);
                self.open.insert(uri.to_owned(), document);
                vec![diagnostics]
            }
            ("textDocument/didChange", Some(uri)) => {
                let Some(change) = params["contentChanges"]
                    .as_array()
                    .and_then(|changes| changes.last())
                else {
                    return Vec::new();
                };
                if change.get("range").is_some() {
                    return Vec::new();
                }
                let (Some(previous), Some(text), Some(version)) = (
                    self.open.get_mut(uri),
                    change["text"].as_str(),
                    document["version"].as_i64(),
                ) else {
                    return Vec::new();
                };
                if previous.version.is_some_and(|previous| version <= previous) {
                    return Vec::new();
                }
                *previous = Document::new(text.to_owned(), Some(version), self.options);
                vec![previous.diagnostics(uri)]
            }
            ("textDocument/didClose", Some(uri)) => {
                self.open.remove(uri);
                vec![notification(
                    "textDocument/publishDiagnostics",
                    json!({"uri":uri,"diagnostics":[]}),
                )]
            }
            ("workspace/didChangeConfiguration", _) => {
                let config = params["settings"]
                    .get("rcrs")
                    .unwrap_or(&params["settings"]);
                let Ok(settings) = serde_json::from_value::<Settings>(config.clone()) else {
                    return Vec::new();
                };
                let Some(options) = settings.apply(self.base, &mut self.workspace) else {
                    return Vec::new();
                };
                self.options = options;
                self.open
                    .iter_mut()
                    .map(|(uri, document)| {
                        document.analysis = analysis::analyze(
                            document.text.as_bytes(),
                            options,
                            analysis::Input::File,
                        );
                        document.diagnostics(uri)
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn help(&self, params: &Value) -> RequestResult {
        let catalog = self.options.catalog();
        let entries = match (
            params["query"].as_str(),
            params["category"].as_str(),
            params["name"].as_str(),
        ) {
            (Some(query), None, None) => help_catalog::search(catalog, query),
            (None, Some(category), Some(name)) => help_catalog::lookup(
                catalog,
                parse_category(category).ok_or(INVALID_PARAMS)?,
                name,
            )
            .into_iter()
            .collect(),
            _ => return Err(INVALID_PARAMS),
        };
        Ok(Value::Array(entries.iter().map(record).collect()))
    }

    fn format_document(&self, params: &Value) -> RequestResult {
        let uri = uri_from(params).ok_or(INVALID_PARAMS)?;
        let Some(document) = self.open.get(uri) else {
            return Ok(json!([]));
        };
        let Ok(formatted) = format_source(
            document.text.as_bytes(),
            self.options.dialect,
            !self.options.rc_compat,
        ) else {
            return Ok(json!([]));
        };
        let edits = document
            .lines
            .format_edits(&document.text, formatted.edits)
            .map_err(|_| (-32603, "formatter returned invalid UTF-8"))?;
        Ok(json!(edits))
    }

    fn symbols(&self, params: &Value) -> RequestResult {
        let uri = uri_from(params).ok_or(INVALID_PARAMS)?;
        let Some(document) = self.open.get(uri) else {
            return Ok(json!([]));
        };
        Ok(json!(document.analysis.symbols.iter().map(|symbol| {
            let range = document.lines.range(&document.text, symbol.extent.clone());
            let selection = document.lines.range(&document.text, symbol.definition.clone());
            json!({"name":symbol.name,"kind":if symbol.kind == "function" { 12 } else { 13 },
                "range":range,"selectionRange":selection})
        }).collect::<Vec<_>>()))
    }

    fn cursor(&self, params: &Value) -> RequestResult<Option<(&str, &Document, usize)>> {
        let uri = uri_from(params).ok_or(INVALID_PARAMS)?;
        let Some((uri, document)) = self.open.get_key_value(uri) else {
            return Ok(None);
        };
        let position: Position =
            serde_json::from_value(params["position"].clone()).map_err(|_| INVALID_PARAMS)?;
        let cursor = document
            .lines
            .offset(&document.text, position)
            .ok_or(INVALID_PARAMS)?;
        Ok(Some((uri, document, cursor)))
    }

    fn inspect(&self, method: &str, params: &Value) -> RequestResult {
        let definition = method == "textDocument/definition";
        let empty = if definition { json!([]) } else { Value::Null };
        let Some((uri, document, cursor)) = self.cursor(params)? else {
            return Ok(empty);
        };
        let mut loaded = BTreeMap::new();
        let links = self
            .workspace
            .resolve_sources(uri, &self.open, &mut loaded, self.options);
        let get_document = |uri: &str| self.open.get(uri).or_else(|| loaded.get(uri));
        let mut sources = |uri: &str, path: &[u8]| {
            let target = links.get(&(uri.to_owned(), path.to_vec()))?;
            Some((target.clone(), &get_document(target)?.analysis))
        };
        let Some(result) = document
            .analysis
            .help_at(&document.text, cursor, uri, &mut sources)
        else {
            return Ok(empty);
        };
        let definitions: Vec<_> = result
            .resolution
            .as_ref()
            .into_iter()
            .flat_map(|resolution| &resolution.definitions)
            .filter_map(|location| {
                let source = get_document(&location.document)?;
                let range = source.lines.range(&source.text, location.range());
                Some(json!({"uri":location.document,"range":range}))
            })
            .collect();
        if definition {
            return Ok(Value::Array(definitions));
        }
        let mut documentation = String::new();
        if !definitions.is_empty() {
            documentation.push_str("Function defined in source.\n\n");
            if result
                .resolution
                .as_ref()
                .is_some_and(|resolution| resolution.possibly_absent)
            {
                documentation.push_str("The function may be absent on some paths.\n\n");
            }
            documentation.push_str("Use Go to Definition to open the source.\n\n");
        }
        if let Some(topic) = &result.topic {
            documentation.push_str(&markdown(topic));
        }
        if documentation.is_empty() {
            return Ok(Value::Null);
        }
        Ok(json!({"contents":{"kind":"markdown","value":documentation},
            "range":document.lines.range(&document.text,result.range)}))
    }

    fn complete(&self, params: &Value) -> RequestResult {
        let Some((_, document, cursor)) = self.cursor(params)? else {
            return Ok(json!([]));
        };
        let Some(context) = analysis::completion_context(&document.text, cursor, self.options)
        else {
            return Ok(json!([]));
        };
        let range = document
            .lines
            .range(&document.text, context.replace.clone());
        let items =
            analysis::static_completions(&context, self.options, &document.analysis.symbols);
        Ok(json!(
            items
                .into_iter()
                .map(|item| {
                    let edit = analysis::completion_edit(
                        &item,
                        &context,
                        context.replace.end == document.text.len(),
                    );
                    let data = item
                        .topic
                        .as_ref()
                        .map(|topic| json!({"category":topic.category.as_str(),"name":topic.name}));
                    let kind = match item.kind {
                        "function" | "action" => 3,
                        "variable" => 6,
                        _ => 14,
                    };
                    json!({"label":item.name,"kind":kind,"detail":item.detail,"data":data,
                "textEdit":{"range":range,"newText":edit}})
                })
                .collect::<Vec<_>>()
        ))
    }

    fn resolve(&self, params: &Value) -> RequestResult {
        let mut item = params.as_object().cloned().ok_or(INVALID_PARAMS)?;
        let data = &params["data"];
        if let Some(topic) = data["category"]
            .as_str()
            .and_then(parse_category)
            .zip(data["name"].as_str())
            .and_then(|(category, name)| analysis::lookup(self.options, category, name))
        {
            item.insert(
                "documentation".into(),
                json!({"kind":"markdown","value":markdown(&topic)}),
            );
        }
        Ok(Value::Object(item))
    }
}

fn parse_category(name: &str) -> Option<Category> {
    Some(match name {
        "command" => Category::Command,
        "action" => Category::Action,
        "setting" => Category::Setting,
        "syntax" => Category::Syntax,
        _ => return None,
    })
}

fn record(entry: &Entry) -> Value {
    let mut value = json!({"name":entry.name,"category":entry.category.as_str(),
        "summary":entry.summary,"details":entry.details,"usage":entry.usage,
        "examples":entry.examples,"available":entry.available,
        "related":entry.related.iter().map(|(category,name)| json!({"category":category,"name":name})).collect::<Vec<_>>(),
    });
    if let Some(setting) = entry.setting {
        value["default"] = json!(setting.default);
        value["accepted"] = json!(setting.accepted);
        value["timing"] = json!(setting.timing);
    }
    value
}

fn markdown(entry: &Entry) -> String {
    let mut blocks = vec![entry.summary.to_owned()];
    if !entry.available {
        blocks.push("Unavailable in the selected shell mode.".into());
    }
    if let Some(usage) = &entry.usage {
        blocks.push(format!("~~~rc\n{usage}\n~~~"));
    }
    if !entry.details.is_empty() {
        blocks.push(entry.details.into());
    }
    if let Some(setting) = entry.setting {
        blocks.push(format!(
            "**Default** {}\n\n**Accepted** {}\n\n**Read** {}",
            setting.default, setting.accepted, setting.timing
        ));
    }
    if !entry.examples.is_empty() {
        blocks.push(format!(
            "**Examples**\n\n~~~rc\n{}\n~~~",
            entry.examples.join("\n")
        ));
    }
    if !entry.related.is_empty() {
        let related: Vec<_> = entry
            .related
            .iter()
            .map(|(category, name)| format!("`{category} {name}`"))
            .collect();
        blocks.push(format!("**Related** {}", related.join(", ")));
    }
    blocks.join("\n\n")
}

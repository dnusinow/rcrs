//! Render stored rc functions for inspection and export.
use super::Dialect;
use super::syntax::{Command, Op, Redirect, RedirectKind, Subscript, Word, WordKind};

pub(super) fn function_body(command: &Command, dialect: Dialect) -> Vec<u8> {
    let mut output = Formatter {
        bytes: Vec::new(),
        here: Vec::new(),
        dialect,
    };
    output.group(command);
    for (marker, body) in output.here {
        output.bytes.push(b'\n');
        output.bytes.extend(body);
        output.bytes.extend(marker);
    }
    output.bytes
}

pub(super) fn quote_word(word: &[u8]) -> Vec<u8> {
    let quote = word.is_empty()
        || matches!(
            word,
            b"if" | b"else" | b"for" | b"in" | b"while" | b"switch" | b"case" | b"fn" | b"not"
        )
        || word
            .iter()
            .any(|b| b" \t\r\n'`{}()<>|=;!@~^$#&*?[".contains(b));
    if !quote {
        return word.to_vec();
    }
    quote_literal(word)
}

fn quote_literal(word: &[u8]) -> Vec<u8> {
    let mut quoted = Vec::with_capacity(word.len() + 2);
    quoted.push(b'\'');
    for &byte in word {
        quoted.push(byte);
        if byte == b'\'' {
            quoted.push(byte);
        }
    }
    quoted.push(b'\'');
    quoted
}

struct Formatter {
    bytes: Vec<u8>,
    here: Vec<(Vec<u8>, Vec<u8>)>,
    dialect: Dialect,
}

impl Formatter {
    fn append(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    fn descriptor(&mut self, descriptor: i32) {
        self.append(descriptor.to_string().as_bytes());
    }

    fn word(&mut self, word: &Word) {
        match &word.kind {
            WordKind::Literal(bytes, true) => self.append(&quote_literal(bytes)),
            WordKind::Literal(bytes, false) => self.append(bytes),
            WordKind::Home(suffix) => {
                self.append(b"~");
                self.append(suffix);
            }
            WordKind::Data(value) => self.append(
                crate::data::encode("rcrs", value)
                    .expect("parsed data literal can be printed in native syntax")
                    .as_bytes(),
            ),
            WordKind::Lambda(command) => {
                self.append(b"lam");
                self.group(command);
            }
            WordKind::Unpack(mode, operand) => {
                use super::syntax::{UnpackMode, UnpackOperand};
                self.append(match mode {
                    UnpackMode::OneLevel => b"*{",
                    UnpackMode::Recursive => b"*_{",
                });
                self.append(b" ");
                match operand {
                    UnpackOperand::Value(word) => self.word(word),
                    UnpackOperand::Call(command) => self.command(command),
                }
                self.append(b" }");
            }
            WordKind::List(words) => {
                self.append(b"(");
                self.words(words);
                self.append(b")");
            }
            WordKind::Vector(words) => {
                self.append(b"{{");
                for (index, word) in words.iter().enumerate() {
                    if index != 0 {
                        self.append(b", ");
                    }
                    self.word(word);
                }
                self.append(b"}}");
            }
            WordKind::Dict(entries) => {
                self.append(b"{{");
                if entries.is_empty() {
                    self.append(b":");
                }
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index != 0 {
                        self.append(b", ");
                    }
                    self.word(key);
                    self.append(b": ");
                    self.word(value);
                }
                self.append(b"}}");
            }
            WordKind::Concat(left, right) => {
                self.word(left);
                self.append(b"^");
                self.word(right);
            }
            WordKind::Variable(operator, name, index) => {
                self.append(match operator {
                    Op::Count => b"$#",
                    Op::Join if self.dialect == Dialect::Rakitzis => b"$^",
                    Op::Join => b"$\"",
                    _ => b"$",
                });
                if let WordKind::List(words) = &name.kind
                    && let [single] = words.as_slice()
                    && let WordKind::Literal(bytes, false) = &single.kind
                    && let Some(offset) = bytes
                        .iter()
                        .position(|&b| !b.is_ascii_alphanumeric() && b != b'_')
                {
                    self.append(b"(");
                    self.append(&bytes[..offset]);
                    self.append(b"^");
                    self.append(&bytes[offset..]);
                    self.append(b")");
                } else {
                    self.word(name);
                }
                for group in index.iter().flatten() {
                    self.append(b"(");
                    match group {
                        Subscript::Positions(items) => self.words(items),
                        Subscript::Path(items) => {
                            for (idx, item) in items.iter().enumerate() {
                                if idx > 0 {
                                    self.append(b", ");
                                }
                                self.word(item);
                            }
                            // A one-component comma path must keep its path shape.
                            if items.len() == 1 {
                                self.append(b",");
                            }
                        }
                    }
                    self.append(b")");
                }
            }
            WordKind::ResultGroup(command) => {
                self.append(b"{ ");
                self.contents(command);
                self.append(b" }");
            }
            WordKind::Substitute(separator, command) => {
                self.append(b"`");
                if let Some(separator) = separator {
                    self.append(b"`");
                    self.word(separator);
                }
                self.group(command);
            }
            WordKind::ProcessSubstitute(kind, command) => {
                self.append(if *kind == RedirectKind::Read {
                    b"<"
                } else {
                    b">"
                });
                self.group(command);
            }
        }
    }

    fn words(&mut self, words: &[Word]) {
        for (index, word) in words.iter().enumerate() {
            if index != 0 {
                self.append(b" ");
            }
            self.word(word);
        }
    }

    fn redirect(&mut self, redirect: &Redirect, target: Option<&Word>) {
        self.append(match redirect.kind {
            RedirectKind::Read => b"<",
            RedirectKind::Append => b">>",
            RedirectKind::ReadWrite => b"<>",
            RedirectKind::Here => b"<<",
            RedirectKind::HereString => b"<<<",
            _ => b">",
        });
        let dup = matches!(redirect.kind, RedirectKind::Close | RedirectKind::Dup);
        if dup || redirect.fd != i32::from(!redirect.kind.input()) {
            self.append(b"[");
            self.descriptor(redirect.fd);
            if dup {
                self.append(b"=");
            }
            if let Some(source) = redirect.source {
                self.descriptor(source);
            }
            self.append(b"]");
        }
        if let Some((body, quoted)) = &redirect.here {
            let mut marker = format!("_rcrs_here_{}_", self.here.len()).into_bytes();
            while body.split(|&byte| byte == b'\n').any(|line| line == marker) {
                marker.push(b'_');
            }
            if *quoted {
                self.append(&quote_literal(&marker));
            } else {
                self.append(&marker);
            }
            self.here.push((marker, body.clone()));
        } else if let Some(target) = target {
            self.word(target);
        }
    }

    fn group(&mut self, command: &Command) {
        self.append(b"{");
        self.contents(command);
        self.append(b"}");
    }

    fn condition(&mut self, command: &Command) {
        self.append(b"(");
        self.contents(command);
        self.append(b")");
    }

    fn contents(&mut self, command: &Command) {
        if let Command::List(commands) = command {
            self.commands(commands);
        } else {
            self.command(command);
        }
    }

    fn commands(&mut self, commands: &[Command]) {
        let mut separator = false;
        for command in commands {
            if separator {
                self.append(b";");
            }
            self.command(command);
            separator = !matches!(command, Command::Background(_));
        }
    }

    fn command(&mut self, command: &Command) {
        match command {
            Command::Simple(words, redirects) => {
                self.words(words);
                for (redirect, target) in redirects {
                    self.append(b" ");
                    self.redirect(redirect, target.as_ref());
                }
            }
            Command::List(commands) => {
                self.append(b"{");
                self.commands(commands);
                self.append(b"}");
            }
            Command::Assign(name, value, body) => {
                self.word(name);
                self.append(b"=");
                self.word(value);
                if let Some(body) = body {
                    self.append(b" ");
                    self.command(body);
                }
            }
            Command::Redirect(command, redirects) => {
                for (redirect, target) in redirects {
                    self.redirect(redirect, target.as_ref());
                    self.append(b" ");
                }
                self.group(command);
            }
            Command::If(test, yes, no) => {
                self.append(b"if");
                self.condition(test);
                self.command(yes);
                if let Some(no) = no {
                    self.append(b" else ");
                    self.command(no);
                }
            }
            Command::IfNot(command) => {
                self.append(b"if not ");
                self.command(command);
            }
            Command::For(name, values, body) => {
                self.append(b"for(");
                self.word(name);
                if let Some(values) = values {
                    self.append(b" in ");
                    self.words(values);
                } else if self.dialect == Dialect::Rakitzis {
                    self.append(b" in $*");
                }
                self.append(b")");
                self.command(body);
            }
            Command::While(test, body) => {
                self.append(b"while");
                self.condition(test);
                self.command(body);
            }
            Command::Switch(value, commands) => {
                self.append(b"switch(");
                self.word(value);
                self.append(b")");
                self.append(b"{");
                self.commands(commands);
                self.append(b"}");
            }
            Command::Function(names, body, _) => {
                self.append(b"fn ");
                self.words(names);
                if let Some(body) = body {
                    self.append(b" ");
                    self.group(body);
                }
            }
            Command::Namespace(name, body) => {
                self.append(b"namespace ");
                self.word(name);
                self.append(b" ");
                self.group(body);
            }
            Command::NameFunction(name, value, _) => {
                self.append(b"fn ");
                self.word(name);
                self.append(b"=");
                self.word(value);
            }
            Command::Match(value, patterns) => {
                self.append(b"~ ");
                self.word(value);
                if !patterns.is_empty() {
                    self.append(b" ");
                    self.words(patterns);
                }
            }
            Command::And(left, right) | Command::Or(left, right) => {
                self.command(left);
                if matches!(command, Command::And(..)) {
                    self.append(b"&&");
                } else {
                    self.append(b"||");
                }
                self.command(right);
            }
            Command::Pipe(left, output, input, right) => {
                self.command(left);
                self.append(b"|");
                if *output != 1 || *input != 0 {
                    self.append(b"[");
                    if *input == 0 {
                        self.descriptor(*output);
                    } else {
                        let (first, second) = match self.dialect {
                            Dialect::Plan9Port => (*input, *output),
                            Dialect::Rakitzis => (*output, *input),
                        };
                        self.descriptor(first);
                        self.append(b"=");
                        self.descriptor(second);
                    }
                    self.append(b"]");
                }
                let right_start = self.bytes.len();
                self.command(right);
                if *output == 1 && *input == 0 && self.bytes.get(right_start) == Some(&b'>') {
                    self.bytes.insert(right_start, b' ');
                }
            }
            Command::DataPipe(left, right) => {
                self.command(left);
                self.append(b" |> ");
                self.command(right);
            }
            Command::Not(body) | Command::Subshell(body) => {
                self.append(if matches!(command, Command::Not(..)) {
                    b"! "
                } else {
                    b"@ "
                });
                self.command(body);
            }
            Command::Background(body) => {
                self.command(body);
                self.append(b"&");
            }
        }
    }
}

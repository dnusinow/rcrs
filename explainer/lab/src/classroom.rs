use std::collections::HashMap;

use crate::Dialect;
use crate::syntax::{Command, Op, Word, WordKind};

type Words = Vec<String>;
type LabResult<T> = Result<T, &'static str>;

struct Classroom {
    dialect: Dialect,
    variables: HashMap<String, Words>,
    output: String,
}

const MAX_WORDS: usize = 256;
const MAX_BYTES: usize = 16_384;

pub fn run(command: &Command, dialect: Dialect) -> LabResult<String> {
    let mut shell = Classroom {
        dialect,
        variables: HashMap::new(),
        output: String::new(),
    };
    shell.execute(command)?;
    Ok(shell.output)
}

impl Classroom {
    fn execute(&mut self, command: &Command) -> LabResult<()> {
        match command {
            Command::List(commands) => {
                for command in commands {
                    self.execute(command)?;
                }
            }
            Command::Assign(name, value, None) => {
                self.variables.insert(self.name(name)?, self.expand(value)?);
            }
            Command::Simple(words, redirects) if redirects.is_empty() => {
                let words = self.expand_list(words)?;
                let Some((name, args)) = words.split_first() else {
                    return Ok(());
                };
                if name != "echo" {
                    return Err("The classroom shell only executes echo and assignments.");
                }
                let (args, newline) = match args {
                    [option, rest @ ..] if self.dialect == Dialect::Rakitzis && option == "-n" => {
                        (rest, false)
                    }
                    [option, rest @ ..] if self.dialect == Dialect::Rakitzis && option == "--" => {
                        (rest, true)
                    }
                    _ => (args, true),
                };
                let text = args.join(" ");
                if self.output.len() + text.len() + usize::from(newline) > MAX_BYTES {
                    return Err("Classroom output limit reached.");
                }
                self.output.push_str(&text);
                if newline {
                    self.output.push('\n');
                }
            }
            _ => return Err("This command can be parsed but is outside the classroom shell."),
        }
        Ok(())
    }

    fn name(&self, word: &Word) -> LabResult<String> {
        let words = self.expand(word)?;
        let [name] = words.as_slice() else {
            return Err("A variable name must expand to one word.");
        };
        if name.is_empty() {
            return Err("A variable name must be nonempty.");
        }
        Ok(name.clone())
    }

    fn expand_list(&self, words: &[Word]) -> LabResult<Words> {
        let mut expanded = Vec::new();
        for word in words {
            expanded.extend(self.expand(word)?);
            check_budget(&expanded)?;
        }
        Ok(expanded)
    }

    fn expand(&self, word: &Word) -> LabResult<Words> {
        let result = match &word.kind {
            WordKind::Literal(bytes, quoted)
                if *quoted || !bytes.iter().any(|byte| b"*?[".contains(byte)) =>
            {
                vec![String::from_utf8_lossy(bytes).into_owned()]
            }
            WordKind::List(words) => self.expand_list(words)?,
            WordKind::Variable(operator, name, None) => {
                let name = self.name(name)?;
                let words = self
                    .variables
                    .get(&name)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                match operator {
                    Op::Var => words.to_vec(),
                    Op::Count => vec![words.len().to_string()],
                    Op::Join => vec![words.join(" ")],
                    _ => return Err("This expansion is outside the classroom shell."),
                }
            }
            WordKind::Concat(left, right) => {
                concatenate(self.expand(left)?, self.expand(right)?, self.dialect)?
            }
            _ => return Err("This word expression is outside the classroom shell."),
        };
        check_budget(&result)?;
        Ok(result)
    }
}

fn check_budget(words: &[String]) -> LabResult<()> {
    if words.len() > MAX_WORDS || words.iter().map(String::len).sum::<usize>() > MAX_BYTES {
        return Err("Classroom word expansion limit reached.");
    }
    Ok(())
}

fn concatenate(left: Words, right: Words, dialect: Dialect) -> LabResult<Words> {
    if left.len() == right.len() {
        return Ok(left.into_iter().zip(right).map(|(a, b)| a + &b).collect());
    }
    match (left.as_slice(), right.as_slice()) {
        ([], _) | (_, []) if dialect == Dialect::Rakitzis => Ok(Vec::new()),
        ([], _) | (_, []) => Err("Null list in concatenation."),
        ([prefix], words) => {
            check_broadcast(prefix, words)?;
            Ok(right
                .into_iter()
                .map(|word| prefix.clone() + &word)
                .collect())
        }
        (words, [suffix]) => {
            check_broadcast(suffix, words)?;
            Ok(left.into_iter().map(|word| word + suffix).collect())
        }
        _ => Err("Mismatched list lengths in concatenation."),
    }
}

fn check_broadcast(word: &str, words: &[String]) -> LabResult<()> {
    if word.len() * words.len() + words.iter().map(String::len).sum::<usize>() > MAX_BYTES {
        return Err("Classroom word expansion limit reached.");
    }
    Ok(())
}

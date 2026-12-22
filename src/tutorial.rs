//! Built-in learning program and optional text-only coaching.
mod coach;
mod lessons;
mod options;
mod process;
mod ui;

use coach::Coach;
use lessons::{Lesson, Track};
use options::Options;
use process::{Capture, run_process};
use rcrs::core::{Dialect, Shell, syntax};
use rcrs::help_catalog::{self, CatalogContext};
use serde::Deserialize;
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::{self, BufRead, IsTerminal, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ui::View;

const INPUT_LIMIT: usize = 32 * 1024;
const COMMANDS: &str = ":next  :back  :hint  :solution  :try  :find TOPIC  :menu  :help  :quit";

pub(crate) fn builtin(shell: &Shell, arguments: &[OsString]) -> i32 {
    if !wants_help(arguments)
        && !(shell.is_standalone_command()
            && io::stdin().is_terminal()
            && io::stdout().is_terminal())
    {
        eprintln!("tutorial: start it at a foreground terminal prompt, or run rcrs --tutorial");
        return 1;
    }
    match stdio(arguments, shell.variable(b"rcrs_tutorial_coach")) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("tutorial: {error}");
            1
        }
    }
}

fn wants_help(arguments: &[OsString]) -> bool {
    matches!(arguments, [arg] if arg == "--help" || arg == "-h")
}

pub(crate) fn stdio(
    arguments: &[OsString],
    configured: Option<Vec<OsString>>,
) -> Result<(), String> {
    if wants_help(arguments) {
        println!("{}", options::USAGE);
        return Ok(());
    }
    let options = Options::parse(arguments, configured)?;
    let color = io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && std::env::var_os("TERM").is_none_or(|terminal| terminal != "dumb");
    let (width, _) = rcrs::editor::terminal_viewport();
    let mut tutorial = Tutorial::new(options, View::new(io::stdout().lock(), color, width));
    tutorial
        .run(io::stdin().lock())
        .map_err(|error| error.to_string())
}

#[derive(Default)]
struct Progress {
    lesson: usize,
    completed: Vec<usize>,
}

#[derive(Deserialize)]
struct Drill {
    title: String,
    goal: String,
    hint: String,
    solution: String,
    expected_stdout: String,
}

impl Drill {
    fn parse(reply: &str) -> Result<Self, String> {
        let reply = reply.trim();
        let reply = if let Some(fenced) = reply.strip_prefix("```") {
            let (_, body) = fenced
                .split_once('\n')
                .ok_or("coach returned an incomplete drill")?;
            body.trim()
                .strip_suffix("```")
                .ok_or("coach returned an incomplete drill")?
                .trim()
        } else {
            reply
        };
        let drill: Self =
            serde_json::from_str(reply).map_err(|_| "coach did not return a valid drill")?;
        if drill.title.trim().is_empty()
            || drill.title.len() > 120
            || drill.goal.trim().is_empty()
            || drill.goal.len() > 800
            || drill.hint.len() > 1200
            || drill.solution.len() > 8192
            || drill.expected_stdout.len() > 8192
            || drill.solution.trim().is_empty()
        {
            return Err("coach returned a drill with missing or oversized fields".into());
        }
        syntax::check_with_data(drill.solution.as_bytes(), Dialect::Plan9Port, true)
            .map_err(|error| format!("coach drill has invalid rcrs syntax: {error}"))?;
        Ok(drill)
    }
}

struct Tutorial<W> {
    view: View<W>,
    coach: Option<Coach>,
    track: Option<Track>,
    paths: [Progress; 2],
    proposed: Option<Drill>,
    practice: Option<Drill>,
    draft: String,
    collecting: bool,
}

impl<W: Write> Tutorial<W> {
    fn new(options: Options, view: View<W>) -> Self {
        Self {
            view,
            coach: options.coach,
            track: options.track,
            paths: Default::default(),
            proposed: None,
            practice: None,
            draft: String::new(),
            collecting: false,
        }
    }

    fn run(&mut self, mut input: impl BufRead) -> io::Result<()> {
        self.show()?;
        let mut line = String::new();
        loop {
            let prompt = if self.collecting || !self.draft.is_empty() {
                "     · "
            } else if self.track.is_some() {
                "rc  › "
            } else {
                "    › "
            };
            self.view.prompt(prompt)?;
            line.clear();
            match input.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    self.draft.clear();
                    self.collecting = false;
                    self.view.line("")?;
                    continue;
                }
                Err(error) => return Err(error),
            }
            let text = line.trim_end_matches(['\r', '\n']);
            if text == ":quit" || (self.track.is_none() && matches!(text, "q" | "quit")) {
                break;
            }
            if self.collecting || !self.draft.is_empty() {
                match text {
                    ":cancel" => {
                        self.draft.clear();
                        self.collecting = false;
                        self.view.line("Draft canceled.")?;
                    }
                    ":run" if self.collecting => {
                        self.collecting = false;
                        let draft = std::mem::take(&mut self.draft);
                        if !draft.trim().is_empty() {
                            self.input(&draft)?;
                        }
                    }
                    _ => self.input(text)?,
                }
            } else if let Some(command) = text.strip_prefix(':') {
                self.action(command)?;
            } else if self.track.is_some() {
                if !text.trim().is_empty() {
                    self.input(text)?;
                }
            } else if let Some(track) = match text.trim() {
                "1" | "beginner" => Some(Track::Beginner),
                "2" | "experienced" => Some(Track::Experienced),
                _ => None,
            } {
                self.track = Some(track);
                self.show()?;
            } else if !text.trim().is_empty() {
                self.view.line("Choose 1 or 2, or type :quit.")?;
            }
        }
        self.view.line("\nBack to the shell.")?;
        self.view.flush()
    }

    fn progress(&self, track: Track) -> &Progress {
        &self.paths[usize::from(track == Track::Experienced)]
    }
    fn progress_mut(&mut self, track: Track) -> &mut Progress {
        &mut self.paths[usize::from(track == Track::Experienced)]
    }
    fn lesson(&self, track: Track) -> &'static Lesson {
        &track.lessons()[self.progress(track).lesson]
    }

    fn show(&mut self) -> io::Result<()> {
        let Some(track) = self.track else {
            self.view.header(
                "Learn the shell",
                "Choose a path. You can switch between them anytime.",
            )?;
            for (number, track, about) in [
                (
                    1,
                    Track::Beginner,
                    "Start with commands and files, then build up to data and functions.",
                ),
                (
                    2,
                    Track::Experienced,
                    "Bring your shell experience and learn the rc and rcrs differences.",
                ),
            ] {
                self.view.line(&format!(
                    "  {number}   {}  ·  {} complete",
                    track.heading(),
                    self.progress(track).completed.len()
                ))?;
                self.view.paragraph(about)?;
                self.view.line("")?;
            }
            self.view.line(if self.coach.is_some() {
                "AI coach configured. Ask from any lesson."
            } else {
                "All lessons are available offline."
            })?;
            return Ok(());
        };
        let lesson = self.lesson(track);
        if let Some(drill) = &self.practice {
            let title = rcrs::core::display_text(drill.title.as_bytes());
            self.view.header(
                &title,
                "Personalized practice  ·  :lesson returns to the course",
            )?;
            self.view.inspect("Your turn", &drill.goal)?;
            self.view.paragraph("Review the suggested code before submitting it. Practice commands use your normal account permissions.")?;
            return self.view.line(COMMANDS);
        }
        let progress = self.progress(track);
        let subtitle = format!(
            "{}  ·  Lesson {} of {}  ·  {} complete",
            track.heading(),
            progress.lesson + 1,
            track.lessons().len(),
            progress.completed.len()
        );
        self.view.header(lesson.title, &subtitle)?;
        self.view.paragraph(lesson.concept)?;
        self.view.paragraph(lesson.walkthrough)?;
        self.view.inspect("Example", lesson.example)?;
        self.view.label("Your turn")?;
        self.view.paragraph(lesson.goal)?;
        self.view.paragraph("Type a practice command and press Enter. Each attempt starts in a fresh practice directory and uses your normal account permissions. Use :begin and :run for a block of several commands.")?;
        self.view.line(COMMANDS)?;
        if self.coach.is_some() {
            self.view
                .line("Coach  :ask QUESTION  :code REQUEST  :adapt GOAL")?;
        }
        Ok(())
    }

    fn action(&mut self, command: &str) -> io::Result<()> {
        let (name, rest) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        let argument = rest.trim();
        if name == "menu" {
            self.track = None;
            self.practice = None;
            self.proposed = None;
            return self.show();
        }
        if name == "help" {
            self.view.line(COMMANDS)?;
            return self.view.paragraph(
                "Practice runs the code you submit with your normal shell permissions. :begin collects several lines, :run submits them, and :try runs the shipped solution. :ask answers a question, :code requests code, and :adapt drafts an exercise. :use opens a proposed drill, :lesson returns to the course, and :cancel drops a multiline draft.",
            );
        }
        let Some(track) = self.track else {
            return self.view.line("Choose a learning path first.");
        };
        let lesson = self.lesson(track);
        match name {
            "begin" => {
                self.collecting = true;
                self.view.line("Enter or paste your code. Type :run on its own line to submit it, or :cancel to discard it.")
            }
            "next" | "back" => {
                self.practice = None;
                self.proposed = None;
                let progress = self.progress_mut(track);
                if name == "next" && progress.lesson + 1 == track.lessons().len() {
                    self.view.header("End of this path", "Use :menu to try the other path, :back to review, or :quit to return to the shell.")
                } else {
                    progress.lesson = if name == "next" { progress.lesson + 1 } else { progress.lesson.saturating_sub(1) };
                    self.show()
                }
            }
            "hint" => self.view.inspect("Hint", self.practice.as_ref().map_or(lesson.hint, |drill| &drill.hint)),
            "solution" => self.view.inspect("Solution", self.practice.as_ref().map_or(lesson.solution, |drill| &drill.solution)),
            "try" if self.practice.is_some() => self.view.line("Use :solution to review the suggestion, then type or paste the code you want to run."),
            "try" => self.attempt(lesson.solution),
            "find" => self.find(argument),
            "ask" | "code" | "adapt" => self.ask(track, name, argument),
            "use" => {
                if let Some(drill) = self.proposed.take() {
                    self.practice = Some(drill);
                    self.show()
                } else {
                    self.view.line("Use :adapt GOAL to propose a drill first.")
                }
            }
            "lesson" => { self.practice = None; self.show() }
            _ => self.view.line("Unknown tutorial command. Type :help for controls."),
        }
    }

    fn input(&mut self, text: &str) -> io::Result<()> {
        if !self.draft.is_empty() {
            self.draft.push('\n');
        }
        if self.draft.len().saturating_add(text.len()) > INPUT_LIMIT {
            self.draft.clear();
            self.collecting = false;
            return self.view.line("Practice input exceeded the size limit.");
        }
        self.draft.push_str(text);
        if self.collecting {
            return Ok(());
        }
        match syntax::check_with_data(self.draft.as_bytes(), Dialect::Plan9Port, true) {
            Err(error) if error.is_incomplete() => Ok(()),
            Err(error) => {
                self.draft.clear();
                self.view.inspect("Syntax", &error.to_string())?;
                self.view.line("Try again or type :hint.")
            }
            Ok(()) => {
                let draft = std::mem::take(&mut self.draft);
                self.attempt(&draft)
            }
        }
    }

    fn attempt(&mut self, text: &str) -> io::Result<()> {
        let track = self.track.expect("practice requires a track");
        let expected = self
            .practice
            .as_ref()
            .map_or(self.lesson(track).expected, |drill| &drill.expected_stdout);
        let result = (|| {
            let dir = PracticeDir::new().map_err(|error| error.to_string())?;
            let executable = std::env::current_exe().map_err(|error| error.to_string())?;
            run_process(
                Command::new(executable)
                    .current_dir(&dir.0)
                    .args([
                        "--dialect=plan9port",
                        "--structured-data",
                        "--clean",
                        "-c",
                        text,
                    ])
                    .env("LC_ALL", "C"),
                &[],
                Duration::from_secs(6),
            )
        })();
        let result = match result {
            Ok(result) => result,
            Err(error) => return self.view.inspect("Practice command failed", &error),
        };
        let output = String::from_utf8_lossy(&result.stdout);
        if !output.is_empty() {
            self.view.inspect("Output", &output)?;
        }
        if !result.stderr.is_empty() {
            self.view
                .inspect("Diagnostics", &String::from_utf8_lossy(&result.stderr))?;
        }
        if result.status.success()
            && output.trim_end_matches(['\r', '\n']) == expected.trim_end_matches(['\r', '\n'])
        {
            if self.practice.is_none() {
                let progress = self.progress_mut(track);
                if !progress.completed.contains(&progress.lesson) {
                    progress.completed.push(progress.lesson);
                }
            }
            self.view.label("Well done.")?;
            self.view.line(if self.practice.is_some() {
                "Type :lesson to return to the course."
            } else {
                "Type :next when you're ready."
            })
        } else {
            if !result.status.success() {
                self.view.line(&format!(
                    "The practice command exited with {}.",
                    result.status
                ))?;
            }
            self.view.inspect("Expected output", expected)?;
            self.view.line("Try again, or use :hint or :solution.")
        }
    }

    fn find(&mut self, query: &str) -> io::Result<()> {
        if query.is_empty() {
            return self
                .view
                .line("Use :find with a topic or task, such as :find data pipe.");
        }
        let hits = help_catalog::search(catalog_context(), query);
        if hits.is_empty() {
            return self.view.line("No matching help topics.");
        }
        for entry in hits.iter().filter(|entry| entry.available).take(5) {
            self.view.label(&entry.name)?;
            self.view.paragraph(entry.summary)?;
            if let Some(usage) = &entry.usage {
                self.view.inspect("Usage", usage)?;
            }
        }
        Ok(())
    }

    fn ask(&mut self, track: Track, kind: &str, question: &str) -> io::Result<()> {
        if question.is_empty() {
            return self
                .view
                .line("Add a question or goal after the coach command.");
        }
        let Some(coach) = &self.coach else {
            return self.view.line("No AI coach is configured. Use :hint, :solution or :find, or see tutorial --help for coach options.");
        };
        let lesson = self.lesson(track);
        let mut prompt = format!(
            "You coach a learner using the rcrs shell in native Plan9Port mode. Use rcrs syntax, keep explanations concrete, and never offer to execute commands yourself.\nPath: {}\nLesson: {}\nConcept: {}\nExample:\n{}\nPractice goal: {}\n",
            track.heading(),
            lesson.title,
            lesson.concept,
            lesson.example,
            self.practice
                .as_ref()
                .map_or(lesson.goal, |drill| &drill.goal),
        );
        for entry in help_catalog::search(catalog_context(), question)
            .into_iter()
            .filter(|entry| entry.available)
            .take(4)
        {
            let usage = entry.usage.as_deref().unwrap_or(&entry.name);
            prompt.push_str(&format!("Reference: {usage} — {}\n", entry.summary));
        }
        if kind == "adapt" {
            prompt.push_str("Return only a JSON object with string fields title, goal, hint, solution, expected_stdout. Give one short self-contained exercise with a fully specified expected standard output. Use a deterministic command that succeeds. Fixture files: notes.txt contains red, blue, red on separate lines; words.txt contains oak and pine on separate lines; settings.json has project=orchard and ports=[80,443].\n");
        } else if kind == "code" {
            prompt.push_str("Write a short rcrs code example and explain how to use it.\n");
        }
        prompt.push_str(&format!("REQUEST: {kind}\n{question}\n"));
        self.view.label(&format!(
            "Sending lesson context and your request to {}…",
            coach.destination()
        ))?;
        self.view.flush()?;
        let result = PracticeDir::new()
            .map_err(|error| error.to_string())
            .and_then(|dir| coach.ask(&dir.0, &prompt));
        match result {
            Ok(reply) if kind == "adapt" => match Drill::parse(&reply) {
                Ok(drill) => {
                    self.view.inspect(
                        "Proposed drill",
                        &format!("{}\n{}", drill.title, drill.goal),
                    )?;
                    self.proposed = Some(drill);
                    self.view
                        .line("Type :use to try it, or carry on with this lesson.")
                }
                Err(error) => self.view.inspect("Could not use coach drill", &error),
            },
            Ok(reply) => self.view.inspect("Coach", &reply),
            Err(error) => self.view.inspect("Coach unavailable", &error),
        }
    }
}

fn catalog_context() -> CatalogContext {
    CatalogContext {
        dialect: Dialect::Plan9Port,
        native: true,
        interactive: true,
    }
}

struct PracticeDir(PathBuf);

impl PracticeDir {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rcrs-tutorial-{}-{timestamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        DirBuilder::new().mode(0o700).create(&path)?;
        let directory = Self(path);
        write_fixtures(&directory.0)?;
        Ok(directory)
    }
}

fn write_fixtures(path: &Path) -> io::Result<()> {
    fs::write(path.join("notes.txt"), "red\nblue\nred\n")?;
    fs::write(path.join("words.txt"), "oak\npine\n")?;
    fs::write(
        path.join("settings.json"),
        "{\"project\":\"orchard\",\"ports\":[80,443]}\n",
    )?;
    fs::create_dir(path.join("examples"))
}

impl Drop for PracticeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

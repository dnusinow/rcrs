use rcrs::core::display_text;
use std::io::{self, Write};
use unicode_width::UnicodeWidthStr;

pub(super) struct View<W> {
    output: W,
    styled: bool,
    width: usize,
}

impl<W: Write> View<W> {
    pub(super) fn new(output: W, styled: bool, width: usize) -> Self {
        Self {
            output,
            styled,
            width: width.clamp(24, 88),
        }
    }

    fn style(&self, ansi: &str, text: &str) -> String {
        if self.styled {
            format!("\x1b[{ansi}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    pub(super) fn line(&mut self, text: &str) -> io::Result<()> {
        writeln!(self.output, "{text}")
    }

    pub(super) fn header(&mut self, title: &str, subtitle: &str) -> io::Result<()> {
        self.line("")?;
        let accent = self.style("1;96", &format!("rcrs  ╱  {title}"));
        self.line(&accent)?;
        self.paragraph(subtitle)?;
        let rule = self.style("36", &"─".repeat(self.width));
        self.line(&rule)
    }

    pub(super) fn label(&mut self, text: &str) -> io::Result<()> {
        self.line(&self.style("1;95", text))
    }

    pub(super) fn inspect(&mut self, label: &str, text: &str) -> io::Result<()> {
        self.label(label)?;
        for line in text.lines() {
            let prefix = self.style("36", "  │ ");
            self.line(&format!("{prefix}{}", display_text(line.as_bytes())))?;
        }
        Ok(())
    }

    pub(super) fn paragraph(&mut self, text: &str) -> io::Result<()> {
        for paragraph in text.lines() {
            let mut line = String::new();
            let mut width = 0;
            for word in paragraph.split_whitespace() {
                let next_width = word.width();
                if width > 0 && width + 1 + next_width > self.width {
                    self.line(&line)?;
                    line.clear();
                    width = 0;
                }
                if width > 0 {
                    line.push(' ');
                    width += 1;
                }
                line.push_str(word);
                width += next_width;
            }
            self.line(&line)?;
        }
        Ok(())
    }

    pub(super) fn prompt(&mut self, text: &str) -> io::Result<()> {
        write!(self.output, "{}", self.style("1;96", text))?;
        self.output.flush()
    }

    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

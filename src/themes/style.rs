use super::StyledRun;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorCapability {
    Plain,
    Ansi16,
    Indexed256,
    TrueColor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Color {
    Default,
    Indexed(u8),
    Rgb([u8; 3]),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Style {
    fg: Option<Color>,
    bg: Option<Color>,
    attributes: Vec<u8>,
}

const NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];
const ANSI: [[u8; 3]; 16] = [
    [0, 0, 0],
    [128, 0, 0],
    [0, 128, 0],
    [128, 128, 0],
    [0, 0, 128],
    [128, 0, 128],
    [0, 128, 128],
    [192, 192, 192],
    [128, 128, 128],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [0, 0, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];

fn color(text: &str) -> Result<Color, String> {
    if text == "default" {
        return Ok(Color::Default);
    }
    let (bright, name) = text
        .strip_prefix("bright-")
        .map_or((0, text), |name| (8, name));
    if let Some(index) = NAMES.iter().position(|color| *color == name) {
        return Ok(Color::Indexed(index as u8 + bright));
    }
    if let Some(hex) = text
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.is_ascii())
        && let Ok(value) = u32::from_str_radix(hex, 16)
    {
        return Ok(Color::Rgb([
            (value >> 16) as u8,
            (value >> 8) as u8,
            value as u8,
        ]));
    }
    Err(format!("unknown color {text:?}"))
}

impl Style {
    pub(crate) fn from_options(options: &[(&str, &std::ffi::OsStr)]) -> Result<Self, String> {
        let mut style = Self::default();
        for (key, raw) in options {
            let value = raw
                .to_str()
                .ok_or_else(|| format!("invalid {key} {raw:?}"))?;
            match *key {
                "fg" => style.fg = Some(color(value)?),
                "bg" => style.bg = Some(color(value)?),
                "attr" => {
                    let attribute = match value {
                        "bold" => 1,
                        "dim" => 2,
                        "italic" => 3,
                        "underline" => 4,
                        "reverse" => 7,
                        _ => return Err(format!("unknown attribute {value:?}")),
                    };
                    if !style.attributes.contains(&attribute) {
                        style.attributes.push(attribute);
                    }
                }
                _ => unreachable!("style options checked by schema"),
            }
        }
        Ok(style)
    }
}

fn palette(index: u8) -> [u8; 3] {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match index {
        0..=15 => ANSI[index as usize],
        16..=231 => {
            let index = usize::from(index - 16);
            [LEVELS[index / 36], LEVELS[index / 6 % 6], LEVELS[index % 6]]
        }
        _ => [8 + 10 * (index - 232); 3],
    }
}

fn nearest(rgb: [u8; 3], size: u16) -> u8 {
    (0..size)
        .map(|index| index as u8)
        .min_by_key(|index| {
            palette(*index)
                .into_iter()
                .zip(rgb)
                .map(|(a, b)| (i32::from(a) - i32::from(b)).pow(2))
                .sum::<i32>()
        })
        .unwrap_or_default()
}

fn sequence(color: Color, background: bool, capability: ColorCapability) -> String {
    let base = if background { 40 } else { 30 };
    match color {
        Color::Default => (base + 9).to_string(),
        Color::Indexed(index) if index < 8 => (base + index).to_string(),
        Color::Indexed(index) if index < 16 => (base + 60 + index - 8).to_string(),
        Color::Indexed(index) if capability == ColorCapability::Ansi16 => sequence(
            Color::Indexed(nearest(palette(index), 16)),
            background,
            capability,
        ),
        Color::Indexed(index) => format!("{};5;{index}", base + 8),
        Color::Rgb([r, g, b]) if capability == ColorCapability::TrueColor => {
            format!("{};2;{r};{g};{b}", base + 8)
        }
        Color::Rgb(rgb) if capability == ColorCapability::Indexed256 => {
            format!("{};5;{}", base + 8, nearest(rgb, 256))
        }
        Color::Rgb(rgb) => sequence(Color::Indexed(nearest(rgb, 16)), background, capability),
    }
}

impl Style {
    pub(super) fn apply_sgr(&mut self, parameters: &[u8]) {
        let mut codes = parameters.split(|&byte| byte == b';').map(|code| {
            if code.is_empty() {
                Some(0)
            } else {
                std::str::from_utf8(code).ok()?.parse::<u8>().ok()
            }
        });
        while let Some(code) = codes.next() {
            match code {
                Some(0) => *self = Self::default(),
                Some(attribute @ (1..=5 | 7..=9)) => {
                    if !self.attributes.contains(&attribute) {
                        self.attributes.push(attribute);
                    }
                }
                Some(code @ (22..=25 | 27..=29)) => {
                    self.attributes.retain(|&attribute| {
                        attribute != code - 20 && !(code == 22 && attribute == 1)
                    });
                }
                Some(code @ (30..=37 | 90..=97)) => {
                    self.fg = Some(Color::Indexed(if code < 90 {
                        code - 30
                    } else {
                        code - 82
                    }));
                }
                Some(code @ (40..=47 | 100..=107)) => {
                    self.bg = Some(Color::Indexed(if code < 100 {
                        code - 40
                    } else {
                        code - 92
                    }));
                }
                Some(39) => self.fg = None,
                Some(49) => self.bg = None,
                Some(code @ (38 | 48)) => {
                    let color = match codes.next().flatten() {
                        Some(5) => codes.next().flatten().map(Color::Indexed),
                        Some(2) => {
                            match (
                                codes.next().flatten(),
                                codes.next().flatten(),
                                codes.next().flatten(),
                            ) {
                                (Some(r), Some(g), Some(b)) => Some(Color::Rgb([r, g, b])),
                                _ => None,
                            }
                        }
                        _ => break,
                    };
                    if let Some(color) = color {
                        if code == 38 {
                            self.fg = Some(color);
                        } else {
                            self.bg = Some(color);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn separator(left: &Self, right: Option<&Self>) -> Self {
        let visible_background = |style: &Self| {
            if style.attributes.contains(&7) {
                style.fg
            } else {
                style.bg
            }
        };
        Self {
            fg: Some(visible_background(left).unwrap_or(Color::Default)),
            bg: Some(right.and_then(visible_background).unwrap_or(Color::Default)),
            attributes: Vec::new(),
        }
    }

    pub fn ansi_prefix(&self, capability: ColorCapability, no_color: bool) -> String {
        if capability == ColorCapability::Plain {
            return String::new();
        }
        let mut params: Vec<_> = self.attributes.iter().map(u8::to_string).collect();
        if !no_color {
            if let Some(color) = self.fg {
                params.push(sequence(color, false, capability));
            }
            if let Some(color) = self.bg {
                params.push(sequence(color, true, capability));
            }
        }
        if params.is_empty() {
            String::new()
        } else {
            format!("\x1b[{}m", params.join(";"))
        }
    }
}

pub fn ansi(runs: &[StyledRun], capability: ColorCapability, no_color: bool) -> String {
    let mut output = String::new();
    for run in runs {
        let prefix = run.style.ansi_prefix(capability, no_color);
        output.push_str(&prefix);
        output.push_str(&run.text);
        if !prefix.is_empty() {
            output.push_str("\x1b[0m");
        }
    }
    output
}

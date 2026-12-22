//! Manual page operands from the local manual search path.
use super::{Candidate, Context, Environment, Output, command_output, paths, provider};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

// Keep even an empty-prefix result within the editor worker reply limit.
const MAX_PAGES: usize = 512;

const SECTIONS: &[(&str, &str)] = &[
    ("0", "Header files"),
    ("1", "User commands"),
    ("2", "System calls"),
    ("3", "Library functions"),
    ("4", "Devices and interfaces"),
    ("5", "File formats"),
    ("6", "Games"),
    ("7", "Conventions and miscellaneous"),
    ("8", "System administration"),
    ("9", "Kernel interfaces"),
    ("l", "Local manuals"),
    ("n", "Tcl commands"),
];

#[derive(Default)]
pub(super) struct Search<'a> {
    path: Option<&'a str>,
    section: Option<&'a str>,
    has_topic: bool,
}

impl<'a> Search<'a> {
    pub(super) fn option(&mut self, action: &str, value: &'a str) {
        match action {
            "@manual-path" => self.path = Some(value),
            "@manual-sections" => self.section = Some(value),
            _ => {}
        }
    }

    pub(super) fn operand(&mut self, value: &'a str) {
        if self.section.is_none() && !self.has_topic && is_section(value) {
            self.section = Some(value);
        } else {
            self.has_topic = true;
        }
    }

    pub(super) fn complete(
        &self,
        ctx: &Context,
        env: &Environment,
        home_path: bool,
        allow_dynamic: bool,
        allow_external: bool,
        local_file: bool,
    ) -> Output {
        if local_file || ctx.prefix.contains('/') {
            return Output {
                candidates: paths(ctx, env, home_path),
                fallback: false,
                category: None,
            };
        }
        let mut candidates = if self.section.is_none() && !self.has_topic {
            sections("")
        } else {
            Vec::new()
        };
        if allow_dynamic && provider::check_cancellation().is_ok() {
            let roots = self.roots(env, allow_external);
            let default_sections = std::env::var("MANSECT")
                .ok()
                .filter(|value| !value.is_empty());
            candidates.extend(page_candidates(
                roots,
                self.section.or(default_sections.as_deref()),
                ctx,
            ));
        }
        Output {
            candidates,
            fallback: false,
            category: None,
        }
    }

    fn roots(&self, env: &Environment, allow_external: bool) -> BTreeSet<PathBuf> {
        let configured = self.path.map(str::to_owned).or_else(|| {
            if !allow_external {
                return std::env::var("MANPATH")
                    .ok()
                    .filter(|path| !path.is_empty());
            }
            let program = super::super::executable_path("manpath", env)?;
            let output = command_output(env, program.to_str()?, &[])?;
            let value = String::from_utf8(output).ok()?;
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        });
        let mut roots = BTreeSet::new();
        if let Some(configured) = &configured {
            for path in
                std::env::split_paths(configured).filter(|path| !path.as_os_str().is_empty())
            {
                roots.insert(env.cwd.join(path));
            }
            if configured.split(':').all(|path| !path.is_empty()) {
                return roots;
            }
        }
        roots.extend(
            ["/usr/share/man", "/usr/local/share/man", "/usr/local/man"].map(PathBuf::from),
        );
        for bin in &env.path {
            let bin = env.cwd.join(bin);
            if let Some(prefix) = bin.parent() {
                roots.insert(prefix.join("share/man"));
                roots.insert(prefix.join("man"));
            }
        }
        roots
    }
}

pub(super) fn sections(prefix: &str) -> Vec<Candidate> {
    let head = prefix
        .rfind([',', ':'])
        .map_or("", |separator| &prefix[..=separator]);
    SECTIONS
        .iter()
        .filter(|(value, _)| !head.split([',', ':']).any(|used| used == *value))
        .map(|(value, description)| Candidate {
            group: Some("manual sections".into()),
            description: Some((*description).into()),
            ..Candidate::word(format!("{head}{value}"))
        })
        .collect()
}

fn is_section(value: &str) -> bool {
    value == "n"
        || value == "l"
        || (matches!(value.as_bytes().first(), Some(b'0'..=b'9'))
            && value[1..].bytes().all(|byte| byte.is_ascii_alphabetic()))
}

fn page_candidates(
    roots: BTreeSet<PathBuf>,
    sections: Option<&str>,
    ctx: &Context,
) -> Vec<Candidate> {
    let mut pages = BTreeMap::<(u8, String), BTreeSet<String>>::new();
    let folded_prefix = ctx.prefix.to_lowercase();
    for root in roots {
        if provider::check_cancellation().is_err() {
            return Vec::new();
        }
        for dir in fs::read_dir(root).into_iter().flatten().flatten() {
            let name = dir.file_name();
            let Some((section, formatted)) = name
                .to_str()
                .and_then(|name| {
                    name.strip_prefix("man")
                        .map(|section| (section, false))
                        .or_else(|| name.strip_prefix("cat").map(|section| (section, true)))
                })
                .filter(|(section, _)| is_section(section))
            else {
                continue;
            };
            for page in fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                if provider::check_cancellation().is_err() {
                    return Vec::new();
                }
                let filename = page.file_name();
                let Some(filename) = filename.to_str() else {
                    continue;
                };
                let uncompressed = [".gz", ".bz2", ".xz", ".zst", ".Z", ".lz", ".lzma"]
                    .iter()
                    .find_map(|extension| filename.strip_suffix(extension))
                    .unwrap_or(filename);
                let Some((topic, suffix)) = uncompressed.rsplit_once('.') else {
                    continue;
                };
                let section = if suffix == "0" && formatted {
                    section
                } else {
                    suffix
                };
                if topic.is_empty()
                    || !is_section(section)
                    || ctx.arguments.iter().any(|value| value == topic)
                    || sections.is_some_and(|sections| {
                        !sections.split([',', ':']).any(|requested| {
                            section == requested
                                || (requested.len() == 1 && section.starts_with(requested))
                        })
                    })
                {
                    continue;
                }
                let rank = if topic.starts_with(&ctx.prefix) {
                    0
                } else {
                    let folded = topic.to_lowercase();
                    if folded.starts_with(&folded_prefix) {
                        1
                    } else if folded.contains(&folded_prefix) {
                        2
                    } else {
                        continue;
                    }
                };
                pages
                    .entry((rank, topic.into()))
                    .or_default()
                    .insert(section.into());
            }
        }
    }
    pages
        .into_iter()
        .take(MAX_PAGES)
        .map(|((_, topic), sections)| Candidate {
            group: Some("manual pages".into()),
            description: Some(format!(
                "Section {}",
                sections.into_iter().collect::<Vec<_>>().join(", ")
            )),
            ..Candidate::word(topic)
        })
        .collect()
}

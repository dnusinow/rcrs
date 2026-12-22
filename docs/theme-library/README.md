# Bundled prompt themes

Built-in Git-aware ports now use passive branch metadata. Worktree cleanliness,
staged counts and ahead/behind status are unknown, so corresponding badges
are omitted. The individual port descriptions record the original layouts.


rcrs ships 50 prompt ports in addition to its own `rc` and `workbench`
themes. Run `theme browse` and press `/` to search by name. Enter applies the
highlighted theme for the session. Put `theme use NAME` in your rc file to
use it on startup.

The ports use rcrs theme definitions and preserve recognizable prompt
layouts, colors, and glyphs. The binary bundles their native rcrs data and
prompt functions. A startup definition can override a port of the same name.
Thirty-three of the ports use programmable layouts for features such as
clocks, conditional colors, earlier-line alignment, and Powerline separators.

Try these from an interactive rcrs session:

```rc
false
theme preview atomic
theme preview bureau
rcrs_keymap=vi
rcrs_prompt_glyphs=powerline
theme preview bobthefish
```

Atomic shows its failure marker and right-aligned clock. Bureau keeps the
clock on the first content line and shows a Git badge beside the input line
when previewed inside a Git checkout. Bobthefish shows the vi insert badge
and uses the background-aware separators with a Powerline-capable font.
The default `rcrs_prompt_glyphs=plain` uses portable separators.

| Collection | Ports | Sources and per-theme differences |
| --- | ---: | --- |
| Oh My Zsh | 40 | [First 20](oh-my-zsh-core.md) · [Next 20](oh-my-zsh-more.md) |
| Bash-it | 8 | [Bash-it ports](bash-it.md) |
| Fish | 2 | [bobthefish and Tide Lean](fish.md) |

All four upstream projects publish these sources under the MIT license.
Their notices are included in the source distribution and compiled into
the binary. Run `theme licenses` to read them from an installed copy.
[Third-party notices](../../src/themes/catalog/THIRD-PARTY.txt)

## Remaining porting opportunities

See the [programmable prompt spec](../specs/programmable-themes.md) for
the callback API used by these ports.

- **Environment segments.** Shared providers for Ruby, language runtime,
  cloud, and battery indicators would give several ports more of their
  upstream fields.
- **Richer Git state.** Several ports use staged, unstaged, untracked, and
  tracking counts. Stash and in-progress operations can add more detail.
- **Path abbreviation.** Per-component and project-aware paths would
  improve path-heavy layouts.
- **Terminal and editor context.** Session counters, shell nesting,
  transient prompts, and additional VCS backends are opportunities
  for the ports that use them.

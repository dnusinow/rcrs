# Bundled prompt themes

rcrs ships 50 prompt ports in addition to its own `rc` and `workbench`
themes. Run `theme browse` and press `/` to search by name. Enter applies the
highlighted theme for the session. Put `theme use NAME` in your rc file to
use it on startup.

The ports use rcrs theme definitions and preserve recognizable prompt
layouts, colors, and glyphs. They are loaded locally from the binary as
native rcrs data. A startup definition can override a port of the same name.

| Collection | Ports | Sources and per-theme differences |
| --- | ---: | --- |
| Oh My Zsh | 40 | [First 20](oh-my-zsh-core.md) · [Next 20](oh-my-zsh-more.md) |
| Bash-it | 8 | [Bash-it ports](bash-it.md) |
| Fish | 2 | [bobthefish and Tide Lean](fish.md) |

All four upstream projects publish these sources under the MIT license.
Their notices are included in the source distribution and compiled into
the binary. Run `theme licenses` to read them from an installed copy.
[Third-party notices](../../src/themes/catalog/THIRD-PARTY.txt)

## Opportunities identified by the ports

The [programmable prompt proposal](../specs/programmable-themes.md) specifies
the shared callback and layout primitives for the next round of ports.

- **Clock and environment segments.** Several prompts show a formatted
  clock, Python environment, Ruby version, battery level, or SSH context.
  A common set of bounded context providers would make those segments
  portable between themes.
- **Richer Git state.** rcrs shows the branch or detached commit and a
  tracked-change marker. Separate staged, unstaged, untracked, stash,
  ahead/behind, and in-progress operation fields would make the Git-heavy
  prompts more faithful.
- **Conditional styles.** Complementary success and failure predicates,
  privilege and remote context, and finer vi-mode choices would let themes
  change a single marker or color with the shell state.
- **Layout and path primitives.** Powerline transitions need to know
  neighboring segment colors and whether each segment is visible.
  Full-width rules, right alignment on a chosen line, and per-component
  path abbreviation would restore other recognizable layouts.
- **Terminal and editor context.** Session counters, shell nesting,
  transient prompts, and additional VCS backends are opportunities
  for the ports that use them.

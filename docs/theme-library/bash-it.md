# Bash-it prompt ports

These eight layouts come from the [Bash-it theme gallery](https://bash-it.github.io/bash-it/docs/themes-list/index.html)
and its pinned prompt definitions. [Upstream MIT license](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/LICENSE)

| Theme | Source | Porting gaps |
| --- | --- | --- |
| `atomic` | [Atomic](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/atomic/atomic.theme.bash), credited upstream to lfelipe and based on MunifTanjim's Brainy | Keeps the box and circle. Omits the terminal-width rule, clock, battery, and privilege-dependent marker. |
| `bobby` | [Bobby](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/bobby/bobby.theme.bash) | Omits battery, clock, and Ruby version. The shared Git dirty marker replaces the separate tick and cross. |
| `doubletime` | [Doubletime](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/doubletime/doubletime.theme.bash) | Omits the clock, Python and Ruby environments, and non-Git VCS symbols. |
| `modern` | [Modern](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/modern/modern.theme.bash) | Uses a right-side exit code in place of recoloring the frame on failure. Omits terminal titles, Vim context, environments, and non-Git VCS. |
| `nwinkler` | [nwinkler](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/nwinkler/nwinkler.theme.bash) | Omits the clock. The arrow stays green, with a separate red failure status. Git uses the shared dirty marker. |
| `powerline` | [Powerline](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/powerline/powerline.theme.bash) | Uses static color bands and a standard triangle. Omits transition glyphs, Git state colors, language environments, and configurable segments. |
| `redline` | [Redline](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/redline/redline.theme.bash) | Uses fixed red and charcoal bands. Omits the OS, privilege, and runtime badges, as well as Powerline separators and Git state colors. |
| `simple` | [Simple](https://github.com/Bash-it/bash-it/blob/0191fca5df3ee8528786af1cd70eef5f900b4410/themes/simple/simple.theme.bash) | Keeps the green path and blue Git parentheses. Omits the terminal title and uses the shared dirty marker. |

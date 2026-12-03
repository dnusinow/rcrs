# Demo themes

From the checkout root, source a theme and preview or select it in interactive
rcrs:

```rc
. ./examples/themes/ridgeline.rc
theme preview ridgeline
theme use ridgeline
```

Ridgeline uses a two-line prompt and right-aligned failure status, inspired by
[Powerlevel10k](https://github.com/romkatv/powerlevel10k) for Zsh. Branchline
uses a single-line colored identity, directory, and Git branch, inspired by
[sexy-bash-prompt](https://github.com/twolfson/sexy-bash-prompt) for Bash.

```rc
. ./examples/themes/branchline.rc
theme preview branchline
theme use branchline
```

Put the source and selection commands in your interactive startup file to
reuse a theme. Use `theme use rc` to restore the stock rc prompt.

Source both files before running `theme browse` to compare the demos and
the built-in themes in one picker.

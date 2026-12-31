# Install rcrs

The release workflow builds ready-to-run binaries for macOS and Linux. The
[GitHub releases](https://github.com/dnusinow/rcrs/releases) page lists the
available versions and checksums. Rust and Node.js are used to build releases.

## Choose an installation

| Platform | Release archive suffix |
| --- | --- |
| macOS, Apple Silicon | `aarch64-apple-darwin.tar.gz` |
| macOS, Intel | `x86_64-apple-darwin.tar.gz` |
| Linux, x86-64 | `x86_64-unknown-linux-gnu.tar.gz` |
| Linux, ARM64 | `aarch64-unknown-linux-gnu.tar.gz` |

Run `uname -m` to check your architecture. The Linux archives target
glibc-based distributions. The initial build baseline is Ubuntu 22.04.
The release workflow tests Ubuntu 22.04 on both architectures, and also
exercises the x86-64 archive on Ubuntu 24.04, Debian 12, and Fedora 44.
macOS builds target macOS 13 and are tested in CI on macOS 15.

These are the planned release targets. The first release depends on
successful builds and tests on these platforms.

### Homebrew

Once the first release and tap have been published, install on either macOS
or Linux with Homebrew.

```sh
brew install dnusinow/rcrs/rcrs
rcrs --init
rcrs
```

Run `brew upgrade rcrs` to update and `brew uninstall rcrs` to remove the
package.

### Release archive

Download the archive for your platform and the `SHA256SUMS` file from the
same [release](https://github.com/dnusinow/rcrs/releases). Check the archive's
SHA-256 digest against its entry in that file. On Linux use `sha256sum`,
and on macOS use `shasum -a 256`.

Extract the downloaded archive. For example, for an x86-64 Linux release
of version 0.2.0:

```sh
tar -xzf rcrs-0.2.0-x86_64-unknown-linux-gnu.tar.gz
cd rcrs-0.2.0-x86_64-unknown-linux-gnu
./install.sh
```

By default the installer uses `~/.local`. Pass an absolute
`--prefix DIRECTORY` to choose another location, for example
`/usr/local` for a system-wide installation with appropriate privileges.
The prefix contains:

- `bin/rcrs`
- `share/man/man1/rcrs.1`
- `share/rcrs/menus/` and `share/rcrs/themes/`
- `share/rcrs/LICENSE`, `THIRD-PARTY.txt`, `ZSH-LICENSE`, `COMPLETION-PROVENANCE.md`, and `RUST-LICENSES.txt`

Add the prefix's `bin` directory to your current shell's `PATH` if needed.

```sh
export PATH="$HOME/.local/bin:$PATH"
rcrs --init
man rcrs
rcrs
```

If your system's `man` does not discover this prefix, run
`man -M "$HOME/.local/share/man" rcrs`.

For upgrades, extract the new version and rerun its `install.sh` with
the same prefix. To remove the package, run the installer from an extracted
archive with `--uninstall` and the same prefix:

```sh
./install.sh --uninstall
```

The installer manages the files under its prefix. Keep edited menu or theme
scripts in your rcrs config directory and use a single installation method
per prefix. The installer serializes changes under `share/.rcrs-install-lock`.
If it is forcibly killed, remove that empty lock directory before retrying
once you have confirmed the installer is no longer running.

### Developer install

From a checkout with Rust and Cargo installed:

```sh
cargo install --locked --path .
rcrs --init
rcrs
```

Cargo installs the executable, including its embedded help, completions,
tutorial and themes. To install the manual and optional scripts from the
checkout as well, see [Building a release locally](release.md).

## Enable optional menus and themes

The shipped menu scripts are opt-in. In an archive installation with the
default prefix, load the palette in rcrs with:

```rc
. ~/.local/share/rcrs/menus/palette.rc
```

Press Alt-X to use it. Add that line to your startup file to keep the
palette in future sessions. The other scripts are `grid.rc`, `details.rc`,
`ribbon.rc` and `finder.rc`. The palette and grid use the system `awk`.
The finder and ribbon's foreground selection require an installed version
of `fzf` that supports `--accept-nth`.

For Homebrew use the path returned by `brew --prefix rcrs` in the
installation shell followed by `/share/rcrs/menus/palette.rc`.
For example, on a standard Apple Silicon Homebrew installation,
the rcrs source command is:

```rc
. /opt/homebrew/opt/rcrs/share/rcrs/menus/palette.rc
```

The starter config lives under `$XDG_CONFIG_HOME/rcrs/rc` or
`~/.config/rcrs/rc`. The history journal lives under
`$XDG_STATE_HOME/rcrs/history` or `~/.local/state/rcrs/history`.
These files persist through package upgrades and removal.

## Try rcrs as your everyday shell

Start a nested session from your current shell or point a new terminal
profile at the installed executable. See the [trial guide](specs/trial.md)
for Ghostty setup, history import, and examples.

For more help, open `man rcrs` or run `help` or `tutorial` in rcrs.
The [internals guide](https://dnusinow.github.io/rcrs/) will be available
after the release website is deployed.

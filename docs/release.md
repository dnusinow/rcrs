# Building and publishing a release

The release workflow uses one package layout for raw archives and Homebrew.
The native executable remains a normal Cargo build. The website, including
the WebAssembly lab, is built from the same release revision.

## Building a release locally

Build the native release binary and package it for the host target.

```sh
cargo test --locked -- --test-threads=1
cargo build --locked --release
target=$(rustc -vV | sed -n 's/^host: //p')
scripts/release/package.sh target/release/rcrs "$target" /tmp/rcrs-release
python3 scripts/release/smoke.py /tmp/rcrs-release/*.tar.gz
```

The smoke test extracts the archive into a temporary directory with spaces
in its installation prefix. It checks the binary, manual, shipped scripts,
menu loading, completion, foreground interruption, upgrade and removal.
It uses isolated configuration and history.

Run the tests serially in CPU-constrained containers because the interactive
callback tests exercise real deadlines. On minimized Ubuntu images, the
release workflow restores the real `man` executable after installing
`man-db` when `/usr/bin/man` has been diverted to a stub.

To build and verify the documentation:

```sh
mandoc -T lint docs/man/rcrs.1
rustup target add wasm32-unknown-unknown
sh explainer/lab/build.sh
node explainer/lab/smoke.mjs
npm ci --prefix explainer
EXPLAINER_SITE=https://dnusinow.github.io/rcrs/ npm run build --prefix explainer
python3 scripts/release/check_site.py explainer/dist https://dnusinow.github.io/rcrs/
```

The release archive is suitable for testing a complete install without
building any tooling on the destination system.

## Release workflow

The [GitHub Actions release workflow](../.github/workflows/release.yml)
builds all four target archives on pull requests and manual runs, tests
the Linux archive on the additional distributions, and builds the explainer.
The `release-assets` workflow artifact contains the target archives,
explainer archive, checksums, and generated Homebrew formula.

Before the first release, run the workflow manually and inspect all results.
Also try the extracted package on real macOS and Linux systems, including
the terminal profile setup and manual discovery. Record the OS versions
actually tested.

When ready to release, update the version in `Cargo.toml` and `Cargo.lock`
as needed, then create and push a matching `vVERSION` tag. A tag that
matches the version publishes a GitHub Release after all tests pass. Expose
the same release version in the selection of available packages.

## Homebrew tap

Create the public repository `dnusinow/homebrew-rcrs` with a `Formula/`
directory. After the GitHub Release is published, download its generated
`rcrs.rb` and put it in `Formula/rcrs.rb` in the tap. Commit and push
the formula to the tap. Test the actual download:

```sh
brew install dnusinow/rcrs/rcrs
brew test rcrs
man -w rcrs
```

Each release generates a fresh formula from the actual archives, with the
four download URLs and SHA-256 hashes. Update the tap from that formula
for each published version.

## Explainer hosting

The default release URL is `https://dnusinow.github.io/rcrs/`.
The static site also supports a root domain or another project path via
the `EXPLAINER_SITE` repository variable. The URL must include the
deployment path when serving from a subdirectory.

In the GitHub repository settings under Pages, select GitHub Actions as the
publishing source. GitHub Actions builds the Astro site and deploys its
generated files whenever changes are pushed to `main`. The `github-pages`
environment must allow deployments from `main`.

To deploy a particular release's explainer after the packages are published,
also allow release tags in the environment and set the repository variable
`PUBLISH_EXPLAINER` to `true`.

The release workflow also publishes the built site as an archive for use
with another static host. The hosting path must agree with the URL selected
at build time.

## Deferred distribution

Debian and RPM packages, Alpine/musl targets, crates.io publication and
editor marketplaces can follow once the first release archives and
Homebrew installs are stable.

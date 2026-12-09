<p align="center">
  <img src="docs/assets/banner.svg" alt="fagia — see what's eating your disk and RAM, and reclaim it safely" width="100%">
</p>

<p align="center">
  <a href="https://github.com/Chatelo/fagia/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/Chatelo/fagia/ci.yml?branch=main&style=flat-square&label=CI&logo=github"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-stable-f74c00?style=flat-square&logo=rust&logoColor=white">
  <img alt="Linux" src="https://img.shields.io/badge/platform-linux-22d3ee?style=flat-square&logo=linux&logoColor=white">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-a78bfa?style=flat-square"></a>
</p>

<p align="center">
  <b>fagia</b> <i>(Swahili: “sweep”)</i> finds the build folders, caches, duplicates and forgotten
  processes filling your machine, <b>proves</b> each one is safe to remove, and cleans up without risking your work.
</p>

<p align="center">
  <img src="docs/assets/demo.svg" alt="fagia summary in a terminal" width="100%">
</p>

## ✨ Highlights

- 🔍 **Finds real junk.** Cleanable suspects have evidence; Rust `target/` build output is listed, while dependency trees, virtual environments, and package caches are sized in the largest-folders view instead.
- 🧹 **Cleans safely.** Dry run first, then the trash; `fagia undo` puts it back. Nothing outside the scanned folder, nothing git tracks, nothing in use.
- 🪞 **Finds every kind of duplicate.** Identical files and whole folders (removable, keeping your best copy), plus look-alike photos, one song in two formats and edited versions of a document with `--similar`.
- 🧠 **Shows RAM honestly.** Apps ranked by fair share, forgotten dev servers, leak detection, safe quit/pause.
- ⚡ **Fast and accurate.** 1.4 M files in ~4 s, totals within 1% of `du`, hard links counted once.
- 🖥️ **CLI and TUI.** Colourful tables, `--json` for scripts, and a full-screen interface with `fagia ui`.

## 📦 Install

```sh
cargo install --git https://github.com/Chatelo/fagia fagia
```

Linux only for now. Optional helpers: `ffprobe` (ffmpeg) for media, `pdftotext` (poppler-utils) for comparing PDFs, `fpcalc` (chromaprint) for matching songs by sound.

## 🚀 Usage

```sh
fagia                      # disk and RAM at a glance, top suspects
fagia suspects ~/code      # regenerable junk by category
fagia clean ~/code         # dry run → pick → confirm → trash
fagia undo                 # restore the last clean
fagia dupes --similar      # identical and look-alike files, folders
fagia dupes --clean        # keep one copy of each identical set
fagia trash --empty        # trashed items still use space until this
fagia mem                  # apps by memory; --watch 30m finds leaks
fagia ui                   # interactive Disk · RAM · History
```

Run `fagia --help` for every command and flag.

## 🛡️ Safety

Every delete goes through one gate that re-checks each item right before acting: path, evidence, size, git state and open files. Permanent deletes and emptying the trash need a typed confirmation, and every action is logged to `~/.local/state/fagia/actions.jsonl`.

fagia cleans evidenced project build output, never installed programs or dependency trees. Report-only paths still contribute to folder sizes but never appear as cleanable suspects:

- **Disk:** home toolchains and app-data folders, dependency trees (`node_modules`, virtual environments), and package caches are report-only. Project-local build output such as Rust `target/` is a cleanable suspect when its project marker is present. The gate refuses report-only paths even if selected by hand. Other protected paths include system folders (`/usr`, `/bin`, `/etc`, `/opt`, ...), XDG data/config/cache dirs, SDK roots, and anything below `site-packages`, `bin` or `.git`. See `[installed]` and `report_only` in [`crates/fagia-core/rules/builtin.toml`](crates/fagia-core/rules/builtin.toml).
- **RAM:** system processes, desktop services (settings daemons, input methods, keyring, portals) and anything systemd runs as a service are never signalled; `fagia kill` names the `systemctl` command instead.

## ⚙️ Configuration

Optional. `fagia config init` writes a commented `~/.config/fagia/config.toml`:

```toml
[protect]
paths = ["~/Documents"]      # never cleaned

[[rule]]                     # teach fagia a new kind of junk
id = "elixir-build"
category = "Elixir build"
kind = "dir"
names = ["_build", "deps"]
require_sibling = ["mix.exs"]
regenerable = true
risk = "low"
```

<details>
<summary><b>🧑‍💻 Development</b></summary>

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
scripts/check-platform-boundary.sh
```

Built-in rules live in [`crates/fagia-core/rules/builtin.toml`](crates/fagia-core/rules/builtin.toml); benchmarks in [`docs/performance.md`](docs/performance.md). Pull requests are welcome.

</details>

## 📄 License

[MIT](LICENSE) © Benard Ronoh

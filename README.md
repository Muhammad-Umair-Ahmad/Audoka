<div align="center">
  <img src="apps/audoka-desktop/src-tauri/icons/icon.png" alt="Audoka macOS application icon: rounded dark graphite square with a segmented vault ring and amber-silver audio waveform bars" width="96" height="96" />
  <h1>Audoka</h1>
  <p><strong>Ableton Live studio lockfile, encrypted snapshot engine, and post-reset rebuild verifier for macOS.</strong></p>
  <p>Built in Rust and Tauri v2. Native speed, zero VM overhead, zero background sync during audio sessions.</p>
  <p>
    <a href="#why-audoka">Why Audoka</a> &middot;
    <a href="#how-it-works">How It Works</a> &middot;
    <a href="#architecture">Architecture</a> &middot;
    <a href="#quick-start">Quick Start</a> &middot;
    <a href="#cli-reference">CLI Reference</a> &middot;
    <a href="#measured-performance">Performance</a>
  </p>
</div>

---

## Why Audoka

Resetting a Mac or moving an Ableton Live studio to a fresh machine breaks projects in predictable ways:

- **Format mismatches:** A song saved with the `AU` version of a plugin fails to load when only the `VST3` build is reinstalled.
- **Version and architecture drift:** Reinstalling a newer major version or mixing `arm64` and Intel `x86_64` (Rosetta) builds causes crashes or silent "Missing Plug-In" errors.
- **Uncollected external samples:** Audio clips pulled from `~/Downloads` or `~/Desktop` without running `Collect All and Save` disappear after a wipe.
- **DRM reality:** Suites like Waves Central, Native Access, Arturia Software Center, iLok/PACE, IK Product Manager, and iZotope write machine-bound activation tokens and system support files that cannot simply be copy-pasted across resets.

Audoka treats your Ableton studio like a reproducible environment: it inspects every `.als` Live Set and installed plugin bundle to produce a version-locked `audoka.lock` manifest, backs up all portable assets in encrypted deduplicated snapshots (`restic` + `rclone`), and verifies your restored machine before you open Ableton Live.

---

## How It Works

```mermaid
flowchart LR
    A["1. Studio Audit<br/>Parse .als sets &amp; scan AU/VST3/VST2/CLAP"] --> B["2. Lockfile &amp; Snapshot<br/>Write audoka.lock + encrypted restic push"]
    B --> C["External SSD or Google Drive<br/>via rclone (zero sync while Live runs)"]
    C --> D["3. Fresh macOS Restore<br/>Restore projects, samples, presets &amp; portable plugins"]
    D --> E["4. Verify &amp; Checklist<br/>Flag missing formats/versions/arch &amp; refresh AU cache"]
    E --> F["Open Ableton Live<br/>Zero missing-plugin surprises"]
```

### What Gets Snapshotted vs. What Stays Protected

| Studio Asset | Handled By | Behavior |
|---|---|---|
| **Ableton Live Sets (`.als`)** | `audoka-als` + `audoka-backup` | Parsed for plugin dependencies and uncollected external sample warnings; included in snapshots. |
| **User Library, Racks &amp; Samples** | `audoka-daw` + `audoka-backup` | Included in deduplicated encrypted snapshots (`restic`). |
| **Ableton Preferences &amp; `Options.txt`** | `audoka-daw` | Staged and backed up safely without moving or symlinking host folders. |
| **Machine-Bound Auth (`Unlock.cfg`, `Unlock.json`)** | `audoka-daw` | Explicitly excluded so Ableton authorizes cleanly on new or reset hardware. |
| **Self-Contained Plugins** | `audoka-scanner` + `audoka-backup` | Backed up directly and restored into per-user `~/Library/Audio/Plug-Ins/` preserving POSIX symlinks. |
| **DRM / Helper Suites** | `audoka-scanner` + `audoka-core` | Tracked in `audoka.lock` with exact format, version, architecture, and vendor helper checklist. |

---

## Architecture

```mermaid
flowchart TD
    UI["apps/audoka-desktop<br/>Tauri v2 macOS App (.app / .dmg)"] --> BACKUP
    CLI["crates/audoka-cli<br/>audoka CLI binary"] --> BACKUP

    BACKUP["crates/audoka-backup<br/>Studio Collector, restic &amp; rclone Wrapper"] --> CORE["crates/audoka-core<br/>audoka.lock Schema &amp; Verification Engine"]
    BACKUP --> ALS["crates/audoka-als<br/>Streaming Gzip-XML .als Parser (Rayon)"]
    BACKUP --> SCAN["crates/audoka-scanner<br/>Multi-Component AU/VST3/CLAP + Mach-O Scanner"]
    BACKUP --> DAW["crates/audoka-daw<br/>Ableton Adapter, Live Process Guard &amp; AU Refresh"]

    ALS --> CORE
    SCAN --> CORE
    DAW --> CORE
```

### Workspace Crates

| Crate / App | Responsibility |
|---|---|
| `crates/audoka-core` | `audoka.lock` TOML schema, audit report builder, and plugin matching (exact `(format, id)` with normalized `(format, name)` fallback for `.als` VST3/VST2 references). |
| `crates/audoka-als` | Streaming `GzDecoder` + `quick-xml` parser for `.als` projects (`Backup/` skipped automatically), parallelized with `rayon`, detecting uncollected external samples. |
| `crates/audoka-scanner` | Parallel macOS bundle scanner (`/Library/Audio/Plug-Ins/` and `~/Library/Audio/Plug-Ins/`), full multi-component `AudioComponents` expansion, pure-Rust Mach-O header architecture inspection (`arm64`, `x86_64`, `universal`), hardware-accelerated SHA-256 (`sha2` `asm`), and DRM helper classification. |
| `crates/audoka-daw` | Ableton Live environment discovery, live process guard (`pgrep -x Live`), symlink-preserving safe tree copy (excluding `Unlock.cfg`/`Unlock.json`), and `AudioComponentRegistrar` + `auval -al` refresh. |
| `crates/audoka-backup` | Shared studio lock collector and encrypted snapshot/restore orchestration over `restic` and `rclone`. |
| `crates/audoka-cli` | Command-line interface (`audit`, `snapshot`, `snapshots`, `restore`, `verify`, `checklist`). |
| `apps/audoka-desktop` | Native macOS Tauri v2 desktop app with async IPC commands, Dark and Light macOS appearance toggle, searchable paginated Plugins Vault, interactive snapshot history, and keyboard-accessible modals. |

---

## Quick Start

### Prerequisites (macOS)

Install Rust, `restic`, and `rclone` (for Google Drive / Google One Pro remotes):

```sh
brew install rust restic rclone
```

If you want to push encrypted snapshots to Google Drive, configure a personal `rclone` remote once:

```sh
rclone config
```

### Run the Desktop App

Open the packaged installer in `dist/Audoka-0.1.0-arm64.dmg` and drag `Audoka.app` into `Applications`, or build from source:

```sh
cargo test --workspace
cargo build --release --workspace
```

---

## CLI Reference

| Command | Purpose |
|---|---|
| `audoka audit --out-lock audoka.lock` | Scan Ableton projects and installed plugins; report uncollected samples, arch mismatches, and DRM plugins. Add `--hash` for SHA-256 binary fingerprints or `--json` for machine output. |
| `audoka snapshot --repo <target> --password <pass>` | Stage `audoka.lock`, sanitized Preferences, Projects, User Library, Samples, and portable plugins into an encrypted `restic` snapshot. Supports `--dry-run` and `--extra-samples <dir>`. |
| `audoka snapshots --repo <target> --password <pass>` | List encrypted snapshots stored in a local SSD or `rclone:` repository. |
| `audoka restore --repo <target> --password <pass> --target <dir>` | Restore a snapshot (default `latest`). Pass `--apply-plugins` to copy restored portable bundles into `~/Library/Audio/Plug-Ins/`. |
| `audoka verify --lock audoka.lock` | Compare the current machine against a saved `audoka.lock` file before opening Ableton Live. |
| `audoka checklist --lock audoka.lock --refresh-au` | Display remaining DRM plugins to reinstall/activate and refresh macOS `AudioComponentRegistrar` via `auval -al`. |

### Typical Reset Workflow

```sh
# 1. Audit your studio and save a lockfile before resetting macOS
./target/release/audoka audit --out-lock ~/Desktop/audoka.lock

# 2. Preview what will be backed up (Ableton Live must be closed)
./target/release/audoka snapshot \
  --repo rclone:gdrive:audoka-vault \
  --password "your-passphrase" \
  --dry-run

# 3. Push an encrypted snapshot to Google Drive or an external SSD
./target/release/audoka snapshot \
  --repo rclone:gdrive:audoka-vault \
  --password "your-passphrase"

# 4. After resetting macOS, restore and verify before opening Ableton
./target/release/audoka restore \
  --repo rclone:gdrive:audoka-vault \
  --password "your-passphrase" \
  --target ~/AudokaRestore \
  --apply-plugins

./target/release/audoka verify --lock ~/AudokaRestore/audoka.lock
./target/release/audoka checklist --lock ~/AudokaRestore/audoka.lock --refresh-au
```

---

## Measured Performance

Measured locally on macOS Apple Silicon (`arm64`) against a real plugin library of **1,164** expanded AU/VST3/VST2/CLAP entries (`release` build):

| Operation | Measured Result | Notes |
|---|---|---|
| `audoka audit --json` (default fast scan) | `21.04 ms` median (`20.53 ms` min) | Parallel `rayon` bundle scanning + Mach-O header reads (5 runs). |
| `audoka audit --hash` (full SHA-256) | `2.14 s` | Hardware-accelerated `sha2` (`asm`) + 256 KiB read buffers across all executables. |
| Packaged macOS `.dmg` size | `5.0 MB` | `dist/Audoka-0.1.0-arm64.dmg` containing `Audoka.app` (`audoka-desktop` + `audoka` CLI). |
| Workspace unit test suite (`cargo test --workspace`) | `11` passed, `0` failed | Covers `.als` parsing, lockfile matching, multi-component AU scanning, symlink-safe copy, and staging. |

---

## Desktop App Highlights

- **macOS Native Window Chrome:** Recessed sidebar, `Overlay` titlebar, grouped inset settings panels, and working Dark and Light appearance modes.
- **Accessible by Default:** Visible keyboard focus indicators (`:focus-visible`), `Escape`-closable dialogs, semantic landmarks, pointer cursors on enabled controls, and WCAG AA contrast ratios (`>= 5.17:1` across tested dark and light pairings).
- **Live Session Guard:** Automatically checks whether Ableton Live is running and blocks snapshot/restore operations until Live is closed.
- **Responsive Plugins Vault:** Debounced search, segmented class filters (`All`, `Portable`, `DRM`, `Intel x86_64`), and paginated rendering (`75` rows per page) so large plugin libraries stay responsive.

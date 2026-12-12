<div align="center">
  <img src="apps/audoka-desktop/src-tauri/icons/icon.png" alt="Audoka macOS application icon: rounded dark graphite square with a segmented vault ring and amber-silver audio waveform bars" width="96" height="96" />
  <h1>Audoka</h1>
  <p><strong>Project containerizer, studio lockfile, and post-reset rebuild verifier for Ableton Live on macOS.</strong></p>
  <p>Written in Rust and Tauri v2. Native execution, no virtual machine, and no background disk sync while Ableton Live is open.</p>
  <p>
    <a href="#why-audoka">Why Audoka</a> &middot;
    <a href="#project-workflow">Project Workflow</a> &middot;
    <a href="#architecture">Architecture</a> &middot;
    <a href="#quick-start">Quick Start</a> &middot;
    <a href="#cli-reference">CLI Reference</a> &middot;
    <a href="#measured-performance">Performance</a>
  </p>
</div>

---

## Why Audoka

Resetting macOS or moving an Ableton Live studio to a fresh machine breaks songs in predictable ways:

- **Format mismatches:** A Live Set saved with an `AU` plugin fails to load when only the `VST3` build is reinstalled.
- **Version and architecture drift:** Mixing newer major versions or `arm64` and Intel `x86_64` (Rosetta) builds leads to crashes or silent "Missing Plug-In" errors.
- **Uncollected external samples:** Audio files dragged from `~/Downloads` or `~/Desktop` without running `Collect All and Save` vanish after a wipe.
- **DRM and helper suites:** Vendors such as Waves Central, Native Access, Arturia Software Center, iLok/PACE, IK Product Manager, KORG Software Pass, and iZotope store machine-bound activation tokens that require re-authorization after a reset.

Audoka keeps both older songs and new sessions intact. Drop an existing Ableton project into Audoka or start a new one from the app: Audoka checks plugin health before launching Ableton Live, stays out of the way while you produce, and automatically captures a deduplicated, versioned project image (`v1`, `v2`, `v3`) when Ableton closes.

---

## Project Workflow

```mermaid
flowchart LR
    A["1. New or Dropped Project<br/>Create project or drop .als / folder"] --> B["2. Preflight Gate<br/>Verify AU/VST3/VST2, version &amp; arch"]
    B --> C["3. Launch Ableton Live<br/>Zero background I/O during session"]
    C --> D["4. Close Ableton Live<br/>Auto-capture v1/v2/v3 project image"]
    D --> E["Shared Deduplicated Vault<br/>Local SSD or Google Drive via restic + rclone"]
```

### What Gets Containerized per Project

| Asset | Handled By | Behavior |
|---|---|---|
| **Project Folder (`.als`, `Samples/`, `.amxd`)** | `audoka-als` + `audoka-backup` | Parsed for plugin and sample references without mutating `.als` XML; backed up in full. |
| **External Samples** | `audoka-als` + `audoka-backup` | Every external audio file referenced by `.als` (even from `~/Downloads` or `~/Desktop`) is captured automatically into the project image. |
| **All Referenced Plugins** | `audoka-scanner` + `audoka-backup` | Captures every referenced `AU`, `VST3`, `VST2`, and `CLAP` bundle (portable and DRM) into the shared deduplicated `restic` store so shared plugins are only stored once across all songs. |
| **Presets, User Library &amp; Preferences** | `audoka-daw` + `audoka-backup` | Captures `~/Library/Audio/Presets`, Ableton User Library, and sanitized Ableton Preferences (`Preferences.cfg`, `Options.txt`). |
| **Machine-Bound Auth (`Unlock.cfg`, `Unlock.json`)** | `audoka-daw` | Explicitly excluded so Ableton authorizes cleanly on a wiped or new Mac. |
| **DRM Re-Activation Checklist** | `audoka-scanner` + `audoka-core` | Flags DRM suites in `audoka.lock` and the Preflight Gate so you know which vendor managers need sign-in after a reset. |

---

## Architecture

```mermaid
flowchart TD
    UI["apps/audoka-desktop<br/>Tauri v2 macOS App (.app / .dmg)"] --> BACKUP
    CLI["crates/audoka-cli<br/>audoka CLI binary"] --> BACKUP

    BACKUP["crates/audoka-backup<br/>Project Registry, Studio Collector, restic &amp; rclone"] --> CORE["crates/audoka-core<br/>audoka.lock Schema, Project Models &amp; Verifier"]
    BACKUP --> ALS["crates/audoka-als<br/>Streaming Gzip-XML .als Parser (Rayon)"]
    BACKUP --> SCAN["crates/audoka-scanner<br/>Multi-Component AU/VST3/CLAP + Mach-O Scanner"]
    BACKUP --> DAW["crates/audoka-daw<br/>Ableton Launcher, Live Process Guard &amp; AU Refresh"]

    ALS --> CORE
    SCAN --> CORE
    DAW --> CORE
```

### Workspace Crates

| Crate / App | Responsibility |
|---|---|
| `crates/audoka-core` | `audoka.lock` TOML schema, `ManagedProject` and `ProjectPreflightReport` models, audit report builder, and plugin matching (exact `(format, id)` with normalized `(format, name)` fallback for `.als` VST3/VST2 references). |
| `crates/audoka-als` | Streaming `GzDecoder` + `quick-xml` parser for `.als` Live Sets (skipping `Backup`, `Factory Packs`, and `User Library` automatically), parallelized with `rayon`, detecting uncollected external samples. |
| `crates/audoka-scanner` | Parallel macOS bundle scanner (`/Library/Audio/Plug-Ins/` and `~/Library/Audio/Plug-Ins/`), multi-component `AudioComponents` expansion, pure-Rust Mach-O header architecture inspection (`arm64`, `x86_64`, `universal`), hardware-accelerated SHA-256 (`sha2` `asm`), and DRM helper classification. |
| `crates/audoka-daw` | Ableton Live discovery, native `open -a` launcher (`launch_ableton`), live process guard (`pgrep -x Live`), symlink-preserving safe tree copy (excluding `Unlock.cfg`/`Unlock.json`), and `AudioComponentRegistrar` + `auval -al` refresh. |
| `crates/audoka-backup` | Project registry (`~/.audoka/projects.json`), per-project full-container capture (`v1`, `v2`, `v3`), revision listing, and full-studio snapshot/restore over `restic` and `rclone`. |
| `crates/audoka-cli` | Command-line interface (`audit`, `snapshot`, `snapshots`, `restore`, `verify`, `checklist`). |
| `apps/audoka-desktop` | Native macOS Tauri v2 desktop app with drag-and-drop project import, Pre-Launch Preflight Gate, session auto-capture watcher, revision rollback modal, searchable paginated Plugins Vault, and Dark/Light appearance toggle. |

---

## Quick Start

### Prerequisites (macOS)

Install Rust, `restic`, and `rclone` (for Google Drive / Google One Pro remotes):

```sh
brew install rust restic rclone
```

To push encrypted snapshots to Google Drive, configure a personal `rclone` remote once:

```sh
rclone config
```

### Run the Desktop App

Open `dist/Audoka-0.1.0-arm64.dmg` and drag `Audoka.app` into `Applications`, or build from source:

```sh
cargo test --workspace
cargo build --release --workspace
```

Inside the app:
1. Open **Backup & Restore** once to set your vault target (local folder, external SSD, or `rclone:gdrive:audoka-vault`) and encryption passphrase.
2. In **Projects**, click **New Project** or drag an existing `.als` file / Ableton Project folder into the window.
3. Click **Open in Ableton** to run the plugin preflight check and launch Ableton Live. When you save and close Ableton, Audoka captures a new versioned snapshot (`v1`, `v2`, `v3`) automatically.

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

### Reset Recovery Commands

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

Measured locally on macOS Apple Silicon (`arm64`) against a plugin library of **1,164** expanded AU/VST3/VST2/CLAP entries (`release` build):

| Operation | Measured Result | Notes |
|---|---|---|
| `audoka audit --json` (fast scan) | `21.04 ms` median (`20.53 ms` min) | Parallel `rayon` bundle scanning + Mach-O header reads (5 runs). |
| `audoka audit --hash` (full SHA-256) | `2.14 s` | Hardware-accelerated `sha2` (`asm`) + 256 KiB read buffers across all executables. |
| Packaged macOS `.dmg` size | `5.2 MB` | `dist/Audoka-0.1.0-arm64.dmg` containing `Audoka.app` (`audoka-desktop` + `audoka` CLI). |
| Workspace unit test suite (`cargo test --workspace`) | `12` passed, `0` failed | Covers `.als` parsing, project registry, lockfile matching, multi-component AU scanning, symlink-safe copy, and staging. |

---

## Desktop App Details

- **Projects Hub:** Drag-and-drop import for `.als` files and Ableton Project folders, `New Project` creator, Pre-Launch Preflight Gate, active Ableton session watcher with auto-capture on close, and per-project version rollback (`v1`, `v2`, `v3`).
- **macOS Window Chrome:** Recessed sidebar, `Overlay` titlebar, grouped inset settings panels, and working Dark and Light appearance modes.
- **Accessibility & Contrast:** Visible keyboard focus rings (`:focus-visible`), `Escape`-closable dialogs, semantic landmarks, pointer cursors on enabled controls, and verified WCAG AA contrast ratios (`>= 5.17:1` across tested dark and light pairings).
- **Paginated Plugins Vault:** Debounced search, segmented filters (`All`, `Portable`, `DRM`, `Intel x86_64`), and fixed-layout pagination (`75` rows per page).

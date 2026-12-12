# Audoka

Ableton Live studio lockfile, encrypted snapshot engine, and post-reset rebuild verifier built in Rust and Tauri.

## Workspace Layout

- `crates/audoka-core`: `audoka.lock` schema, TOML serialization, and lockfile verification engine
- `crates/audoka-als`: Gzip-XML `.als` Live Set parser (plugin format/UID extraction and uncollected sample detector)
- `crates/audoka-scanner`: Plugin bundle discovery, `Info.plist` version extraction, pure-Rust Mach-O architecture inspection (`arm64` / `x86_64` / `universal`), and DRM/helper classification
- `crates/audoka-daw`: `DawAdapter` trait and Ableton Live adapter (safe preferences capture excluding `Unlock.cfg`/`Unlock.json`, live process check, macOS `AudioComponentRegistrar` + `auval` refresh)
- `crates/audoka-backup`: Deduplicated encrypted snapshot wrapper over `restic` and `rclone`
- `crates/audoka-cli`: `audoka` CLI binary
- `apps/audoka-desktop`: Lightweight Tauri v2 desktop application (`.app` / `.dmg`)

## Prerequisites

- Rust (`cargo`, `rustc`)
- `restic`
- `rclone` (for Google One Pro / Google Drive remote `rclone:gdrive:audoka-vault`)

## CLI Usage

```sh
# 1. Audit current Ableton projects and plugins before resetting
cargo run -p audoka-cli -- audit --out-lock audoka.lock

# 2. Dry-run encrypted snapshot to an external SSD or Google Drive remote
cargo run -p audoka-cli -- snapshot --repo /Volumes/StudioSSD/audoka-repo --password "your-passphrase" --dry-run

# 3. Create snapshot
cargo run -p audoka-cli -- snapshot --repo rclone:gdrive:audoka-vault --password "your-passphrase"

# 4. On a fresh machine after restore, verify installed plugins against audoka.lock
cargo run -p audoka-cli -- verify --lock audoka.lock

# 5. View remaining DRM plugins (Waves, iLok, Native Access) and refresh AU cache
cargo run -p audoka-cli -- checklist --lock audoka.lock --refresh-au
```

## Building the macOS `.dmg`

```sh
npx @tauri-apps/cli icon apps/audoka-desktop/src-tauri/icons/icon.png
npx @tauri-apps/cli build
```
# Audoka
# Audoka

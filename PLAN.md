# Audoka - Revised Architecture and Build Plan

Personal, native-speed Ableton Live studio lockfile, encrypted snapshot, and post-reset rebuild verifier built in Rust and Tauri.

## 1. Core Principles (Post-Audit)

- **Lockfile + Preflight First, Not Magic Binary Cloning:** Commercial DRM suites (Waves, Native Access/Kontakt, iLok/PACE, UAD) write machine-bound tokens, Registry/Application Support state, and background daemons. Audoka captures all portable assets (including self-contained plugins) and enforces an exact `audoka.lock` contract (plugin format, UID, version, CPU architecture) so resets never cause silent mismatches or crashed `.als` projects.
- **Native Filesystems Only (No `.sparsebundle`, `.vhdx`, or Live exFAT):** Live binaries and Ableton assets stay on the native local filesystem (APFS on macOS). Backups and cross-machine transfers use deduplicated, encrypted snapshot packs (`restic` + `rclone`).
- **Host Safety via Native Ableton Settings:** Never hijack or symlink-stash `/Library/Audio/Plug-Ins/` or Ableton core folders. Use Ableton's native User Library location, Priority 1 per-user plugin paths (`~/Library/Audio/Plug-Ins/VST3/`), and non-destructive restore/verification.
- **Zero Background Interference:** Snapshots and Google Drive pushes (`rclone` + `restic`) run only on explicit command or after Ableton exits, never during live audio sessions.
- **Personal Scope:** Built strictly for your own macOS machines (no commercial billing, no Google CASA audit, no public store overhead).
- **Strict UI Standard:** Clean typography and vector icons only. Zero emojis anywhere in the UI, CLI output, logs, or documentation.

---

## 2. Rust Workspace Structure

```text
audoka/
  Cargo.toml                  # Rust workspace root
  crates/
    audoka-core/              # `audoka.lock` schema, diffing, studio state model
    audoka-als/               # `.als` gzip-XML parser (plugins, formats, arch, sample paths)
    audoka-scanner/           # OS plugin discovery (Info.plist versions, AU/VST3/VST2/CLAP, DRM classifier)
    audoka-daw/               # Ableton Live adapter (User Library, Preferences, Options.txt; skips Unlock.cfg/json)
    audoka-backup/            # Wrapper over `restic` + `rclone` (External SSD + Google One Pro) + studio collector
    audoka-cli/               # `audoka` CLI binary
  apps/
    audoka-desktop/           # Tauri v2 desktop app (macOS .app / .dmg)
```

---

## 3. What `audoka.lock` Captures and Verifies

1. **Ableton Live Projects (`.als` Dependency Graph):**
   - Every referenced plugin: exact format (`AU`, `VST3`, `VST2`), plugin name, manufacturer/subtype/UID, and required CPU architecture (`arm64` vs `x86_64` / Rosetta).
   - Every referenced sample path, flagging external samples outside the Project folder that have not had `Collect All and Save` run.
2. **Installed Plugins Inventory:**
   - Version (`Info.plist` `CFBundleShortVersionString` / `CFBundleVersion` on macOS), binary architectures (Mach-O headers on macOS), optional SHA-256 fingerprint, and classification:
     - **Portable (Auto-Snapshotted):** Self-contained `.vst3` / `.component` / `.clap` / `.vst` bundles.
     - **Helper / DRM-Locked (Guided Reinstall):** Plugins tied to Waves Central, iLok/PACE, Native Access, Arturia Software Center, iZotope, IK Product Manager, KORG Software Pass, UAD, etc.
3. **Ableton Environment:**
   - Ableton Live version, `Preferences.cfg`, `Options.txt`, User Library (racks, templates, presets, grooves), and sample libraries.
   - Explicitly **excludes** machine-bound `Unlock.cfg` / `Unlock.json` authorization files.

---

## 4. Storage, Encryption, and Google One Pro Sync

- **Engine:** `restic` (content-defined chunking, SHA-256 deduplication, encryption, snapshot history) paired with `rclone`.
- **Destinations:**
  - **Local / External SSD:** Fast offline restic repository.
  - **Google One Pro:** Personal OAuth desktop client via `rclone` (`rclone:gdrive:audoka-vault`), pushed cleanly on demand or after Ableton closes.

---

## 5. Core CLI and Desktop Workflows

- `audoka audit` - Scan all `.als` projects and local plugins; warn about uncollected samples, Rosetta/arm64 mismatches, and DRM-locked plugins before a reset.
- `audoka snapshot` - Generate updated `audoka.lock` and push an encrypted, deduplicated snapshot (Projects, Samples, User Library, Presets, Preferences, portable plugins) to External SSD and/or Google Drive.
- `audoka snapshots` - List snapshots in the configured repository.
- `audoka restore` - Pull latest snapshot onto a wiped/new machine and restore User Library, Samples, Preferences, and portable plugins safely without touching Ableton auth.
- `audoka verify` - Compare newly restored/reinstalled machine against `audoka.lock` and `.als` dependencies; report exact missing plugins, wrong formats (`AU` vs `VST3`), wrong CPU arch, or version mismatches before opening Ableton.
- `audoka checklist` - List DRM plugins remaining to install/authorize via Waves Central, Native Access, iLok, etc., and refresh macOS `AudioComponentRegistrar` + `auval -al` caches.

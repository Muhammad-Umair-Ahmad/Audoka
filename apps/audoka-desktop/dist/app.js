const invoke =
  window.__TAURI__ && window.__TAURI__.core
    ? window.__TAURI__.core.invoke
    : null;

const PAGE_SIZE = 75;

const state = {
  audit: null,
  filteredPlugins: [],
  filterKind: "all",
  searchQuery: "",
  page: 0,
  theme: "dark",
  isScanning: false,
};

const VIEW_TITLES = {
  overview: "Overview",
  plugins: "Plugins Vault",
  backup: "Backup & Restore",
  verify: "Verify & Rebuild",
};

function showToast(message) {
  const el = document.getElementById("toast");
  el.textContent = message;
  el.classList.add("show");
  clearTimeout(showToast._timer);
  showToast._timer = setTimeout(() => el.classList.remove("show"), 3600);
}

function setGlobalError(msg) {
  const el = document.getElementById("global-error");
  if (!msg) {
    el.textContent = "";
    el.classList.add("hidden");
  } else {
    el.textContent = msg;
    el.classList.remove("hidden");
  }
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function parseCommaPaths(raw) {
  return raw
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

function switchView(viewName) {
  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.view === viewName);
  });
  document.querySelectorAll(".view").forEach((sec) => {
    sec.classList.toggle("active", sec.id === `view-${viewName}`);
  });
  document.getElementById("toolbar-title").textContent = VIEW_TITLES[viewName] || "Audoka";
  closeMobileSidebar();
}

function closeMobileSidebar() {
  const sidebar = document.getElementById("sidebar");
  const trigger = document.getElementById("btn-mobile-nav");
  if (sidebar.classList.contains("open")) {
    sidebar.classList.remove("open");
    trigger.setAttribute("aria-expanded", "false");
  }
}

async function runAudit() {
  if (!invoke) {
    setGlobalError("Tauri IPC bridge unavailable outside the desktop shell.");
    return;
  }
  if (state.isScanning) return;

  state.isScanning = true;
  setGlobalError(null);
  const scanBtn = document.getElementById("btn-run-audit");
  const stateLabel = document.getElementById("scan-state-label");
  scanBtn.disabled = true;
  stateLabel.textContent = "Scanning Ableton projects and plugins...";

  try {
    const extraProjectRoots = parseCommaPaths(
      document.getElementById("input-project-roots").value
    );
    const t0 = performance.now();
    const payload = await invoke("run_studio_audit", { extraProjectRoots });
    const elapsedMs = Math.round(performance.now() - t0);
    state.audit = payload;
    renderAuditPayload(payload);
    stateLabel.textContent = `Scanned in ${elapsedMs} ms`;
  } catch (err) {
    stateLabel.textContent = "Scan failed";
    setGlobalError(`Studio scan failed: ${err}`);
  } finally {
    state.isScanning = false;
    scanBtn.disabled = false;
  }
}

function renderAuditPayload(payload) {
  const dot = document.getElementById("ableton-dot");
  dot.className = `status-dot ${payload.ableton_running ? "dot-warn" : "dot-ok"}`;
  document.getElementById("ableton-status").textContent = payload.ableton_running
    ? "Ableton: Running (sync locked)"
    : "Ableton: Closed (sync ready)";
  document.getElementById("host-meta").textContent = `Host: ${payload.machine_os} (${payload.machine_arch})`;

  const versions =
    payload.ableton_versions && payload.ableton_versions.length > 0
      ? payload.ableton_versions.join(", ")
      : "No Ableton Live installation detected";
  document.getElementById("hero-ableton-version").textContent = versions;
  document.getElementById("hero-user-library").textContent = payload.user_library_path
    ? `User Library: ${payload.user_library_path}`
    : "User Library: not detected in default location";

  document.getElementById("kpi-projects").textContent = payload.total_projects;
  document.getElementById("kpi-portable").textContent = payload.portable_plugins_count;
  document.getElementById("kpi-drm").textContent = payload.drm_plugins_count;
  document.getElementById("kpi-samples").textContent = payload.uncollected_samples.length;
  document.getElementById("nav-badge-plugins").textContent = payload.plugins.length;

  renderProjectsTable(payload.projects);
  renderUncollectedSamples(payload.uncollected_samples);
  renderBrokenProjectRefs(payload.broken_project_refs);

  state.page = 0;
  applyPluginFilter();
}

function renderProjectsTable(projects) {
  const container = document.getElementById("overview-projects");
  if (!projects || projects.length === 0) {
    container.className = "table-container empty-state";
    container.textContent =
      "No .als projects found. Add a project folder above and click Apply & Rescan.";
    return;
  }
  container.className = "table-container";
  const rows = projects
    .slice(0, 100)
    .map((p) => {
      const sampleBadge =
        p.external_samples_count > 0
          ? `<span class="badge badge-warn">${p.external_samples_count} external</span>`
          : '<span class="badge badge-ok">Collected</span>';
      return `<tr>
        <td title="${escapeHtml(p.name)}">${escapeHtml(p.name)}</td>
        <td title="${escapeHtml(p.ableton_creator || "Unknown")}">${escapeHtml(p.ableton_creator || "Unknown")}</td>
        <td class="mono">${p.plugins_count}</td>
        <td class="cell-badge">${sampleBadge}</td>
      </tr>`;
    })
    .join("");
  container.innerHTML = `<table>
    <colgroup>
      <col style="width: 30%" />
      <col style="width: 24%" />
      <col style="width: 68px" />
      <col style="width: 112px" />
    </colgroup>
    <thead><tr><th>Live Set</th><th>Creator</th><th>Plugins</th><th class="cell-badge">Samples</th></tr></thead>
    <tbody>${rows}</tbody>
  </table>`;
}

function renderUncollectedSamples(samples) {
  const container = document.getElementById("overview-samples");
  if (!samples || samples.length === 0) {
    container.className = "list-container empty-state";
    container.textContent = "All scanned project samples are collected inside project folders.";
    return;
  }
  container.className = "list-container";
  container.innerHTML = samples
    .slice(0, 120)
    .map(
      (s) =>
        `<div class="list-item"><div><span class="badge badge-warn">External</span> <strong>${escapeHtml(
          s.project_name
        )}</strong></div><span class="mono sample-path">${escapeHtml(s.sample_path)}</span></div>`
    )
    .join("");
}

function renderBrokenProjectRefs(issues) {
  const container = document.getElementById("overview-broken-refs");
  if (!issues || issues.length === 0) {
    container.className = "list-container empty-state";
    container.textContent = "All plugins referenced by scanned .als projects match installed plugins.";
    return;
  }
  container.className = "list-container";
  container.innerHTML = issues
    .slice(0, 100)
    .map((i) => {
      const projects = (i.affected_projects || []).join(", ") || "Unknown";
      return `<div class="list-item"><span class="badge badge-err">${escapeHtml(
        i.expected_format
      )}</span> <strong>${escapeHtml(i.expected_name)}</strong> (${escapeHtml(
        formatIssue(i.issue)
      )}) in ${escapeHtml(projects)}</div>`;
    })
    .join("");
}

function applyPluginFilter() {
  const plugins = state.audit ? state.audit.plugins : [];
  const q = state.searchQuery.trim().toLowerCase();
  const kind = state.filterKind;

  state.filteredPlugins = plugins.filter((p) => {
    const isDrm = Boolean(p.portability && p.portability.drm_helper);
    if (kind === "portable" && isDrm) return false;
    if (kind === "drm" && !isDrm) return false;
    if (kind === "x86_64" && p.arch !== "x86_64") return false;
    if (!q) return true;
    const hay = `${p.name} ${p.format} ${p.vendor || ""} ${p.version || ""}`.toLowerCase();
    return hay.includes(q);
  });

  const maxPage = Math.max(0, Math.ceil(state.filteredPlugins.length / PAGE_SIZE) - 1);
  if (state.page > maxPage) state.page = maxPage;
  renderPluginsPage();
}

function renderPluginsPage() {
  const wrap = document.getElementById("plugins-table-wrap");
  const rangeEl = document.getElementById("plugins-range");
  const prevBtn = document.getElementById("btn-page-prev");
  const nextBtn = document.getElementById("btn-page-next");

  const list = state.filteredPlugins;
  const total = list.length;

  if (!state.audit) {
    rangeEl.textContent = "0 plugins";
    prevBtn.disabled = true;
    nextBtn.disabled = true;
    wrap.className = "table-container empty-state";
    wrap.textContent = "Run Scan Studio to index installed audio plugins.";
    return;
  }

  if (total === 0) {
    rangeEl.textContent = "0 matching plugins";
    prevBtn.disabled = true;
    nextBtn.disabled = true;
    wrap.className = "table-container empty-state";
    wrap.textContent = "No plugins match the current search or filter.";
    return;
  }

  const start = state.page * PAGE_SIZE;
  const end = Math.min(start + PAGE_SIZE, total);
  const slice = list.slice(start, end);

  rangeEl.textContent = `${start + 1}-${end} of ${total}`;
  prevBtn.disabled = state.page === 0;
  nextBtn.disabled = end >= total;

  wrap.className = "table-container";
  const rows = slice
    .map((p) => {
      const helper = p.portability && p.portability.drm_helper
        ? p.portability.drm_helper.helper_name
        : null;
      const classBadge = helper
        ? `<span class="badge badge-warn" title="${escapeHtml(helper)}">${escapeHtml(helper)}</span>`
        : '<span class="badge badge-ok">Portable</span>';
      return `<tr>
        <td title="${escapeHtml(p.name)}">${escapeHtml(p.name)}</td>
        <td class="mono">${escapeHtml(p.format)}</td>
        <td class="mono">${escapeHtml(p.version || "-")}</td>
        <td class="mono">${escapeHtml(p.arch)}</td>
        <td>${classBadge}</td>
      </tr>`;
    })
    .join("");

  wrap.innerHTML = `<table>
    <colgroup>
      <col style="width: 32%" />
      <col style="width: 72px" />
      <col style="width: 15%" />
      <col style="width: 96px" />
      <col style="width: 26%" />
    </colgroup>
    <thead><tr><th>Plugin</th><th>Format</th><th>Version</th><th>Arch</th><th>Portability</th></tr></thead>
    <tbody>${rows}</tbody>
  </table>`;
}

function formatIssue(issue) {
  if (issue === "missing_completely") return "Missing";
  if (issue && issue.wrong_format_only) {
    return `Installed only as ${(issue.wrong_format_only.available_formats || []).join(", ")}`;
  }
  if (issue && issue.incompatible_arch) {
    return `Installed arch: ${issue.incompatible_arch.installed_arch}`;
  }
  if (issue && issue.version_mismatch) {
    return `Installed version: ${issue.version_mismatch.installed_version || "unknown"}`;
  }
  return "Mismatch";
}

function setupNavigationAndToolbar() {
  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => switchView(btn.dataset.view));
  });

  const mobileTrigger = document.getElementById("btn-mobile-nav");
  mobileTrigger.addEventListener("click", () => {
    const sidebar = document.getElementById("sidebar");
    const open = sidebar.classList.toggle("open");
    mobileTrigger.setAttribute("aria-expanded", String(open));
  });

  document.getElementById("btn-theme-toggle").addEventListener("click", () => {
    state.theme = state.theme === "dark" ? "light" : "dark";
    document.documentElement.setAttribute("data-theme", state.theme);
    document.getElementById("theme-label").textContent =
      state.theme === "dark" ? "Appearance: Dark" : "Appearance: Light";
  });

  document.getElementById("btn-run-audit").addEventListener("click", runAudit);
  document.getElementById("btn-rescan-roots").addEventListener("click", runAudit);
}

function setupPluginControls() {
  let debounceTimer = null;
  document.getElementById("input-plugin-search").addEventListener("input", (e) => {
    clearTimeout(debounceTimer);
    const val = e.target.value;
    debounceTimer = setTimeout(() => {
      state.searchQuery = val;
      state.page = 0;
      applyPluginFilter();
    }, 90);
  });

  document.querySelectorAll(".seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".seg-btn").forEach((b) => {
        b.classList.remove("active");
        b.setAttribute("aria-selected", "false");
      });
      btn.classList.add("active");
      btn.setAttribute("aria-selected", "true");
      state.filterKind = btn.dataset.filter;
      state.page = 0;
      applyPluginFilter();
    });
  });

  document.getElementById("btn-page-prev").addEventListener("click", () => {
    if (state.page > 0) {
      state.page -= 1;
      renderPluginsPage();
    }
  });
  document.getElementById("btn-page-next").addEventListener("click", () => {
    if ((state.page + 1) * PAGE_SIZE < state.filteredPlugins.length) {
      state.page += 1;
      renderPluginsPage();
    }
  });
}

function setupExportDialog() {
  const dialog = document.getElementById("dialog-export");
  const openBtn = document.getElementById("btn-open-export");
  const cancelBtn = document.getElementById("btn-cancel-export");
  const form = document.getElementById("form-export");
  const errBox = document.getElementById("export-error");

  openBtn.addEventListener("click", () => {
    errBox.classList.add("hidden");
    dialog.showModal();
  });

  cancelBtn.addEventListener("click", () => {
    dialog.close();
    openBtn.focus();
  });

  dialog.addEventListener("close", () => openBtn.focus());

  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!invoke) return;
    const outPath = document.getElementById("input-export-path").value.trim();
    const includeSha256 = document.getElementById("chk-export-hash").checked;
    const extraProjectRoots = parseCommaPaths(
      document.getElementById("input-project-roots").value
    );
    if (!outPath) {
      errBox.textContent = "Please enter an output file path.";
      errBox.classList.remove("hidden");
      return;
    }

    const confirmBtn = document.getElementById("btn-confirm-export");
    confirmBtn.disabled = true;
    errBox.classList.add("hidden");
    try {
      const saved = await invoke("export_lockfile", {
        outPath,
        extraProjectRoots,
        includeSha256,
      });
      dialog.close();
      document.getElementById("input-lock-path").value = saved;
      showToast(`Exported lockfile to ${saved}`);
    } catch (err) {
      errBox.textContent = `Export failed: ${err}`;
      errBox.classList.remove("hidden");
    } finally {
      confirmBtn.disabled = false;
    }
  });
}

function setupBackupControls() {
  document.querySelectorAll(".chip-btn").forEach((chip) => {
    chip.addEventListener("click", () => {
      document.getElementById("input-repo").value = chip.dataset.repoPreset;
    });
  });

  async function runSnap(dryRun) {
    if (!invoke) return;
    const repo = document.getElementById("input-repo").value.trim();
    const password = document.getElementById("input-pass").value;
    const extraProjectRoots = parseCommaPaths(
      document.getElementById("input-project-roots").value
    );
    const extraSamples = parseCommaPaths(
      document.getElementById("input-extra-samples").value
    );
    const log = document.getElementById("backup-output");
    log.textContent = dryRun
      ? "Running dry-run snapshot staging..."
      : "Creating and pushing encrypted snapshot...";

    try {
      const res = await invoke("run_backup_snapshot", {
        repo,
        password,
        extraProjectRoots,
        extraSamples,
        dryRun,
      });
      log.textContent = `Paths staged: ${res.files_included_count}\nPortable plugins: ${res.portable_plugins_count}\nDry run: ${res.dry_run}\n\n${res.raw_output}`;
      showToast(dryRun ? "Dry run complete." : "Snapshot complete.");
    } catch (err) {
      log.textContent = `Error: ${err}`;
    }
  }

  document.getElementById("btn-dry-run").addEventListener("click", () => runSnap(true));
  document.getElementById("btn-snapshot").addEventListener("click", () => runSnap(false));

  document.getElementById("btn-list-snaps").addEventListener("click", async () => {
    if (!invoke) return;
    const repo = document.getElementById("input-repo").value.trim();
    const password = document.getElementById("input-pass").value;
    const container = document.getElementById("snapshots-list");
    const log = document.getElementById("backup-output");
    container.className = "list-container empty-state";
    container.textContent = "Loading snapshots...";
    try {
      const snaps = await invoke("fetch_snapshots", { repo, password });
      if (!snaps || snaps.length === 0) {
        container.textContent = "No snapshots found in this repository.";
        return;
      }
      container.className = "list-container";
      container.innerHTML = snaps
        .map((s) => {
          const shortId = s.short_id || s.id.slice(0, 8);
          return `<div class="list-item" style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
            <div><strong class="mono">${escapeHtml(shortId)}</strong> <span class="mono">${escapeHtml(
            s.time
          )}</span></div>
            <button type="button" class="btn btn-quiet snap-pick-btn" data-snap-id="${escapeHtml(
              shortId
            )}">Use</button>
          </div>`;
        })
        .join("");
      container.querySelectorAll(".snap-pick-btn").forEach((b) => {
        b.addEventListener("click", () => {
          document.getElementById("input-snap-id").value = b.dataset.snapId;
          showToast(`Selected snapshot ${b.dataset.snapId}`);
        });
      });
      log.textContent = `Loaded ${snaps.length} snapshots.`;
    } catch (err) {
      container.className = "list-container empty-state";
      container.textContent = `Unable to load snapshots: ${err}`;
    }
  });

  document.getElementById("btn-restore").addEventListener("click", async () => {
    if (!invoke) return;
    const repo = document.getElementById("input-repo").value.trim();
    const password = document.getElementById("input-pass").value;
    const snapshotId = document.getElementById("input-snap-id").value.trim();
    const targetDir = document.getElementById("input-restore-target").value.trim();
    const applyPortablePlugins = document.getElementById("chk-apply-plugins").checked;
    const log = document.getElementById("backup-output");
    log.textContent = "Restoring snapshot...";
    try {
      const res = await invoke("restore_from_snapshot", {
        repo,
        password,
        snapshotId,
        targetDir,
        applyPortablePlugins,
      });
      log.textContent = `Restored to: ${res.target_dir}\nPortable plugins installed: ${res.portable_plugins_installed}\n\n${res.raw_output}`;
      showToast("Restore finished.");
    } catch (err) {
      log.textContent = `Restore error: ${err}`;
    }
  });
}

function setupVerifyControls() {
  document.getElementById("btn-verify-lock").addEventListener("click", async () => {
    if (!invoke) return;
    const lockPath = document.getElementById("input-lock-path").value.trim();
    const mismatchesEl = document.getElementById("verify-mismatches");
    const drmEl = document.getElementById("verify-drm-checklist");
    mismatchesEl.className = "list-container empty-state";
    mismatchesEl.textContent = "Verifying installed plugins against lockfile...";
    drmEl.className = "list-container empty-state";
    drmEl.textContent = "Checking DRM plugins...";

    try {
      const rep = await invoke("verify_against_lockfile", { lockPath });
      if (!rep.mismatches || rep.mismatches.length === 0) {
        mismatchesEl.className = "list-container";
        mismatchesEl.innerHTML = `<div class="list-item"><span class="badge badge-ok">Clean</span> All ${rep.matched_plugins} plugins match the lockfile.</div>`;
      } else {
        mismatchesEl.className = "list-container";
        mismatchesEl.innerHTML =
          `<div class="list-item"><strong>Matched:</strong> ${rep.matched_plugins} | <strong>Mismatches:</strong> ${rep.mismatches.length}</div>` +
          rep.mismatches
            .map(
              (m) =>
                `<div class="list-item"><span class="badge badge-err">${escapeHtml(
                  m.expected_format
                )}</span> <strong>${escapeHtml(m.expected_name)}</strong> (${escapeHtml(
                  formatIssue(m.issue)
                )})</div>`
            )
            .join("");
      }

      if (!rep.remaining_drm_checklist || rep.remaining_drm_checklist.length === 0) {
        drmEl.className = "list-container";
        drmEl.innerHTML =
          '<div class="list-item"><span class="badge badge-ok">Complete</span> No missing DRM/helper plugins remain.</div>';
      } else {
        drmEl.className = "list-container";
        drmEl.innerHTML = rep.remaining_drm_checklist
          .map((p) => {
            const helper =
              p.portability && p.portability.drm_helper
                ? p.portability.drm_helper.helper_name
                : "Manual installer";
            return `<div class="list-item"><span class="badge badge-warn">${escapeHtml(
              p.format
            )}</span> <strong>${escapeHtml(p.name)}</strong> (${escapeHtml(
              p.version || "unknown"
            )}) via ${escapeHtml(helper)}</div>`;
          })
          .join("");
      }
    } catch (err) {
      mismatchesEl.className = "list-container empty-state";
      mismatchesEl.textContent = `Verification error: ${err}`;
      drmEl.className = "list-container empty-state";
      drmEl.textContent = "Unable to build DRM checklist.";
    }
  });

  document.getElementById("btn-refresh-au").addEventListener("click", async () => {
    if (!invoke) return;
    try {
      const out = await invoke("refresh_au_cache");
      const lines = out ? out.split("\n").filter((l) => l.trim().length > 0).length : 0;
      showToast(`Refreshed AudioComponentRegistrar (${lines} validated AU entries).`);
    } catch (err) {
      showToast(`AU refresh error: ${err}`);
    }
  });
}

async function init() {
  setupNavigationAndToolbar();
  setupPluginControls();
  setupExportDialog();
  setupBackupControls();
  setupVerifyControls();

  if (invoke) {
    try {
      const [lockDefault, restoreDefault] = await invoke("get_default_paths");
      document.getElementById("input-export-path").value = lockDefault;
      document.getElementById("input-lock-path").value = lockDefault;
      document.getElementById("input-restore-target").value = restoreDefault;
    } catch (_) {
      // Ignore if default path lookup fails
    }
    runAudit();
  }
}

document.addEventListener("DOMContentLoaded", init);

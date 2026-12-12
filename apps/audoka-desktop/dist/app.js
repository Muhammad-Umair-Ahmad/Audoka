const invoke =
  window.__TAURI__ && window.__TAURI__.core
    ? window.__TAURI__.core.invoke
    : null;
const listen =
  window.__TAURI__ && window.__TAURI__.event
    ? window.__TAURI__.event.listen
    : null;

const PAGE_SIZE = 75;

const state = {
  audit: null,
  managedProjects: [],
  activePreflightProjectId: null,
  filteredPlugins: [],
  filterKind: "all",
  searchQuery: "",
  page: 0,
  theme: "dark",
  isScanning: false,
};

const VIEW_TITLES = {
  projects: "Projects",
  overview: "Studio Overview",
  plugins: "Plugins Vault",
  backup: "Backup & Restore",
  verify: "Verify & Rebuild",
};

function showToast(message) {
  const el = document.getElementById("toast");
  el.textContent = message;
  el.classList.add("show");
  clearTimeout(showToast._timer);
  showToast._timer = setTimeout(() => el.classList.remove("show"), 4200);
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

function setSessionBanner(msg) {
  const el = document.getElementById("session-banner");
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

function getVaultCredentials() {
  const repo = document.getElementById("input-repo").value.trim();
  const password = document.getElementById("input-pass").value;
  return { repo, password };
}

function updateVaultNote() {
  const { repo, password } = getVaultCredentials();
  const el = document.getElementById("projects-vault-note");
  if (repo && password) {
    el.textContent = `Vault ready: ${repo}`;
  } else if (repo) {
    el.textContent = `Vault: ${repo} (enter passphrase in Backup & Restore)`;
  } else {
    el.textContent = "Vault: configure in Backup & Restore";
  }
}

async function refreshManagedProjects() {
  if (!invoke) return;
  try {
    const list = await invoke("list_managed_projects");
    state.managedProjects = list || [];
    document.getElementById("nav-badge-projects").textContent = state.managedProjects.length;
    renderManagedProjects();
  } catch (err) {
    setGlobalError(`Failed to load managed projects: ${err}`);
  }
}

function renderManagedProjects() {
  const container = document.getElementById("managed-projects-list");
  if (!state.managedProjects || state.managedProjects.length === 0) {
    container.className = "table-container empty-state";
    container.textContent =
      "No projects added yet. Click New Project or drag an existing Ableton Project folder or .als file into this window.";
    return;
  }

  container.className = "table-container";
  const rows = state.managedProjects
    .map((p) => {
      const revBadge =
        p.revision_count > 0
          ? `<span class="badge badge-ok">v${p.revision_count}</span>`
          : '<span class="badge badge-warn">Not captured</span>';
      return `<tr>
        <td title="${escapeHtml(p.project_dir)}">
          <strong>${escapeHtml(p.name)}</strong>
          <span class="mono sample-path">${escapeHtml(p.project_dir)}</span>
        </td>
        <td class="cell-badge">${revBadge}</td>
        <td class="cell-badge">
          <div class="row-actions">
            <button type="button" class="btn btn-primary proj-open-btn" data-id="${escapeHtml(p.id)}">Open in Ableton</button>
            <button type="button" class="btn btn-secondary proj-cap-btn" data-id="${escapeHtml(p.id)}">Capture</button>
            <button type="button" class="btn btn-quiet proj-hist-btn" data-id="${escapeHtml(p.id)}">History</button>
            <button type="button" class="btn btn-quiet proj-del-btn" data-id="${escapeHtml(p.id)}">Remove</button>
          </div>
        </td>
      </tr>`;
    })
    .join("");

  container.innerHTML = `<table>
    <colgroup>
      <col style="width: 44%" />
      <col style="width: 112px" />
      <col style="width: 320px" />
    </colgroup>
    <thead><tr><th>Project</th><th class="cell-badge">Image</th><th class="cell-badge" style="text-align:right">Actions</th></tr></thead>
    <tbody>${rows}</tbody>
  </table>`;

  container.querySelectorAll(".proj-open-btn").forEach((btn) => {
    btn.addEventListener("click", () => openProjectWithPreflight(btn.dataset.id));
  });
  container.querySelectorAll(".proj-cap-btn").forEach((btn) => {
    btn.addEventListener("click", () => captureProject(btn.dataset.id));
  });
  container.querySelectorAll(".proj-hist-btn").forEach((btn) => {
    btn.addEventListener("click", () => openProjectRevisions(btn.dataset.id));
  });
  container.querySelectorAll(".proj-del-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      try {
        await invoke("delete_managed_project", { projectId: btn.dataset.id });
        await refreshManagedProjects();
        showToast("Removed project from Audoka list (files on disk untouched).");
      } catch (err) {
        showToast(`Remove error: ${err}`);
      }
    });
  });
}

async function openProjectWithPreflight(projectId) {
  if (!invoke) return;
  state.activePreflightProjectId = projectId;
  const dialog = document.getElementById("dialog-preflight");
  const summaryEl = document.getElementById("preflight-summary");
  const detailsEl = document.getElementById("preflight-details");
  const launchBtn = document.getElementById("btn-preflight-launch");

  summaryEl.textContent = "Checking project plugins and external samples...";
  detailsEl.innerHTML = "";
  launchBtn.disabled = true;
  if (!dialog.open) dialog.showModal();

  try {
    const rep = await invoke("preflight_project", { projectId });
    launchBtn.disabled = false;

    if (rep.ready_to_launch && rep.uncollected_samples.length === 0) {
      summaryEl.textContent = `${rep.project_name}: All ${rep.matched_plugins_count} required plugins match this Mac.`;
      detailsEl.innerHTML =
        '<div class="list-item"><span class="badge badge-ok">Ready</span> Safe to open in Ableton Live.</div>';
      launchBtn.textContent = "Launch Ableton";
    } else {
      const missingCount =
        rep.missing_portable_plugins.length + rep.missing_drm_or_other.length;
      summaryEl.textContent = `${rep.project_name}: ${rep.matched_plugins_count}/${rep.total_plugins_required} plugins matched, ${missingCount} missing/mismatched, ${rep.uncollected_samples.length} external samples.`;
      const rows = [];
      for (const m of rep.missing_portable_plugins) {
        rows.push(
          `<div class="list-item"><span class="badge badge-warn">Portable ${escapeHtml(
            m.expected_format
          )}</span> <strong>${escapeHtml(m.expected_name)}</strong> (${escapeHtml(
            formatIssue(m.issue)
          )})</div>`
        );
      }
      for (const m of rep.missing_drm_or_other) {
        rows.push(
          `<div class="list-item"><span class="badge badge-err">DRM ${escapeHtml(
            m.expected_format
          )}</span> <strong>${escapeHtml(m.expected_name)}</strong> (${escapeHtml(
            formatIssue(m.issue)
          )})</div>`
        );
      }
      for (const s of rep.uncollected_samples.slice(0, 12)) {
        rows.push(
          `<div class="list-item"><span class="badge badge-warn">External sample</span> <span class="mono">${escapeHtml(
            s.sample_path
          )}</span></div>`
        );
      }
      detailsEl.innerHTML = rows.join("");
      launchBtn.textContent = missingCount > 0 ? "Launch Anyway" : "Launch Ableton";
    }
  } catch (err) {
    summaryEl.textContent = `Preflight error: ${err}`;
    launchBtn.disabled = false;
    launchBtn.textContent = "Launch Anyway";
  }
}

async function launchProject(projectId) {
  if (!invoke) return;
  const { repo, password } = getVaultCredentials();
  const proj = state.managedProjects.find((p) => p.id === projectId);
  try {
    const res = await invoke("launch_project_session", { projectId, repo, password });
    showToast(res);
    setSessionBanner(
      `Ableton Live session active for "${proj ? proj.name : projectId}". Zero background disk I/O during session; Audoka will auto-capture a new revision when you close Ableton.`
    );
  } catch (err) {
    setGlobalError(`Launch failed: ${err}`);
  }
}

async function captureProject(projectId) {
  if (!invoke) return;
  const { repo, password } = getVaultCredentials();
  if (!repo || !password) {
    switchView("backup");
    showToast("Set your Vault repository and passphrase first to capture project images.");
    return;
  }
  showToast("Capturing complete project image (project + all plugins + samples + presets)...");
  try {
    const sum = await invoke("capture_project_now", {
      projectId,
      repo,
      password,
      dryRun: false,
    });
    showToast(
      `Captured ${sum.project_name} (${sum.revision_tag}): ${sum.plugins_containerized} plugins, ${sum.external_samples_captured} external samples.`
    );
    await refreshManagedProjects();
  } catch (err) {
    setGlobalError(`Project capture failed: ${err}`);
  }
}

async function openProjectRevisions(projectId) {
  if (!invoke) return;
  const { repo, password } = getVaultCredentials();
  if (!repo || !password) {
    switchView("backup");
    showToast("Set your Vault repository and passphrase to view project revisions.");
    return;
  }
  const dialog = document.getElementById("dialog-revisions");
  const listEl = document.getElementById("revisions-list");
  listEl.className = "list-container empty-state";
  listEl.textContent = "Loading project version history...";
  dialog.showModal();

  try {
    const revs = await invoke("fetch_project_revisions", { projectId, repo, password });
    if (!revs || revs.length === 0) {
      listEl.textContent = "No captured revisions yet for this project.";
      return;
    }
    listEl.className = "list-container";
    listEl.innerHTML = revs
      .map((r) => {
        const verTag = (r.tags || []).find((t) => t.startsWith("v")) || r.short_id;
        return `<div class="list-item" style="display:flex;align-items:center;justify-content:space-between;gap:8px;">
          <div><span class="badge badge-ok">${escapeHtml(verTag)}</span> <strong class="mono">${escapeHtml(
          r.short_id
        )}</strong> <span class="mono">${escapeHtml(r.time)}</span></div>
          <button type="button" class="btn btn-secondary rev-restore-btn" data-snap="${escapeHtml(
            r.short_id
          )}">Restore</button>
        </div>`;
      })
      .join("");
    listEl.querySelectorAll(".rev-restore-btn").forEach((b) => {
      b.addEventListener("click", () => {
        document.getElementById("input-snap-id").value = b.dataset.snap;
        dialog.close();
        switchView("backup");
        showToast(`Selected revision ${b.dataset.snap} for restore.`);
      });
    });
  } catch (err) {
    listEl.textContent = `Failed to load revisions: ${err}`;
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
      "No user .als projects discovered yet. Add a project folder above or drag projects into the Projects tab.";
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
      const helper =
        p.portability && p.portability.drm_helper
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

function setupProjectHubControls() {
  const newDialog = document.getElementById("dialog-new-project");
  const openNewBtn = document.getElementById("btn-new-project");
  const cancelNewBtn = document.getElementById("btn-cancel-new-proj");
  const newForm = document.getElementById("form-new-project");
  const newErr = document.getElementById("new-proj-error");

  openNewBtn.addEventListener("click", () => {
    newErr.classList.add("hidden");
    document.getElementById("input-new-proj-name").value = "";
    newDialog.showModal();
  });
  cancelNewBtn.addEventListener("click", () => newDialog.close());

  newForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!invoke) return;
    const projectName = document.getElementById("input-new-proj-name").value.trim();
    const parentDir = document.getElementById("input-new-proj-parent").value.trim();
    const launchNow = document.getElementById("chk-new-proj-launch").checked;
    try {
      const created = await invoke("create_project", { parentDir, projectName });
      newDialog.close();
      await refreshManagedProjects();
      showToast(`Created project ${created.name}`);
      if (launchNow) {
        await launchProject(created.id);
      }
    } catch (err) {
      newErr.textContent = `Create failed: ${err}`;
      newErr.classList.remove("hidden");
    }
  });

  document.getElementById("btn-import-path").addEventListener("click", async () => {
    if (!invoke) return;
    const path = document.getElementById("input-import-path").value.trim();
    if (!path) return;
    try {
      const imported = await invoke("import_project_path", { path });
      document.getElementById("input-import-path").value = "";
      await refreshManagedProjects();
      showToast(`Imported ${imported.name} into Audoka.`);
    } catch (err) {
      setGlobalError(`Import failed: ${err}`);
    }
  });

  const preflightDialog = document.getElementById("dialog-preflight");
  document.getElementById("btn-preflight-close").addEventListener("click", () => preflightDialog.close());
  document.getElementById("btn-preflight-recheck").addEventListener("click", () => {
    if (state.activePreflightProjectId) {
      openProjectWithPreflight(state.activePreflightProjectId);
    }
  });
  document.getElementById("btn-preflight-launch").addEventListener("click", async () => {
    const id = state.activePreflightProjectId;
    preflightDialog.close();
    if (id) await launchProject(id);
  });

  document.getElementById("btn-revisions-close").addEventListener("click", () => {
    document.getElementById("dialog-revisions").close();
  });

  if (listen) {
    listen("audoka-files-dropped", async (event) => {
      const paths = event.payload || [];
      let count = 0;
      for (const p of paths) {
        try {
          await invoke("import_project_path", { path: p });
          count += 1;
        } catch (err) {
          setGlobalError(`Drop import error for ${p}: ${err}`);
        }
      }
      if (count > 0) {
        await refreshManagedProjects();
        switchView("projects");
        showToast(`Imported ${count} project${count > 1 ? "s" : ""} via drag and drop.`);
      }
    });

    listen("audoka-session-ended", async (event) => {
      const payload = event.payload || {};
      setSessionBanner(null);
      showToast(payload.message || "Ableton session ended.");
      await refreshManagedProjects();
      await runAudit();
    });
  }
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
      updateVaultNote();
    });
  });

  document.getElementById("input-repo").addEventListener("input", updateVaultNote);
  document.getElementById("input-pass").addEventListener("input", updateVaultNote);

  async function runSnap(dryRun) {
    if (!invoke) return;
    const { repo, password } = getVaultCredentials();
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
    const { repo, password } = getVaultCredentials();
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
    const { repo, password } = getVaultCredentials();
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
  setupProjectHubControls();
  setupPluginControls();
  setupExportDialog();
  setupBackupControls();
  setupVerifyControls();

  if (invoke) {
    try {
      const defaults = await invoke("get_default_paths");
      document.getElementById("input-export-path").value = defaults.lock_default;
      document.getElementById("input-lock-path").value = defaults.lock_default;
      document.getElementById("input-restore-target").value = defaults.restore_default;
      document.getElementById("input-new-proj-parent").value = defaults.projects_parent_default;
      document.getElementById("input-repo").value = defaults.local_vault_default;
      document.getElementById("chip-local-vault").dataset.repoPreset = defaults.local_vault_default;
      updateVaultNote();
    } catch (_) {
      // Ignore if default path lookup fails
    }
    await refreshManagedProjects();
    runAudit();
  }
}

document.addEventListener("DOMContentLoaded", init);

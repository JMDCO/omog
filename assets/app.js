/* ==========================================================================
   Omog v2.0 · Live Web UI
   Wired to /v1/* daemon APIs + SSE /v1/events. Zero hardcoded sample data.
   ========================================================================== */
(function () {
  "use strict";

  const TABS = ["dashboard", "search", "traffic", "library", "news", "settings"];
  const REFRESH_LABELS = {
    dashboard: "Refresh Dashboard vitals & traffic (r · Shift+R all)",
    search: "Refresh Search catalog & Agent Queue (r · Shift+R all)",
    traffic: "Refresh Traffic, Quarantine & Give-Back (r · Shift+R all)",
    library: "Rescan Library archive & seeding state (r · Shift+R all)",
    news: "Refresh News feeds (r · Shift+R all)",
    settings: "Rescan Themes & Settings (r · Shift+R all)",
    onboarding: "Refresh Setup Wizard (r · Shift+R all)",
  };

  /* Single authoritative keybinds table rendered in the ? Keybinds modal */
  const KEYBINDS = [
    { keys: ["1", "2", "3", "4", "5"], action: "Switch main tabs (Dashboard, Search, Traffic, Library, News)" },
    { keys: ["6", "S"], action: "Open Settings" },
    { keys: ["r"], action: "Context-aware refresh for the active tab" },
    { keys: ["Shift+R"], action: "Global refresh across all tabs (honors cooldowns & single-flight locks)" },
    { keys: ["/"], action: "Focus search input on active tab (or jump to Search)" },
    { keys: ["↑", "↓"], action: "Move between spatial hierarchy levels and content navigation" },
    { keys: ["←", "→"], action: "Move across controls, tabs, or cards in the current strip" },
    { keys: ["Enter"], action: "Inspect focused item or open focused News article" },
    { keys: ["Esc"], action: "Close open modal, or clear/blur active search input" },
    { keys: ["?"], action: "Open or close this Keyboard Shortcuts modal" },
    { keys: ["l"], action: "Open or close the Legend modal" },
    { keys: ["Ctrl+S", "Cmd+S"], action: "Settings: jump focus to the active panel's Save to Apply button (then Enter saves)" },
    { keys: ["Alt+↑", "Alt+↓"], action: "Settings 01 theme list: skip 10 themes at a time" },
    { keys: ["←", "→", "h", "l"], action: "Settings 02 widget pools: move focus left/right; ↑↓ or k/j move between rows and pools" },
    { keys: ["Alt+↑", "Alt+↓"], action: "Settings 02 widget pools: move widget up to Active or down to Available" },
    { keys: ["Alt+←", "Alt+→", "Shift+←", "Shift+→"], action: "Settings 02 widget pools: reorder active widgets left/right" },
    { keys: ["→", "Tab"], action: "Settings 01 theme list: jump down to Built-in Fallbacks (Dark)" },
    { keys: ["Shift+Tab"], action: "Settings 01 theme list: jump back up to the theme type filter pills" },
    { keys: ["↑", "↓", "PgUp", "PgDn", "Home", "End"], action: "? Keybinds modal: scroll the shortcuts list" },
    { keys: ["←", "→"], action: "Settings 01 theme type filters (All / Dark / Light / HC): move across and apply" },
  ];

  const $ = (sel, root) => (root || document).querySelector(sel);
  const $$ = (sel, root) => Array.from((root || document).querySelectorAll(sel));

  const state = {
    tab: "dashboard",
    health: null,
    settings: null,
    themes: null,
    drops: [],
    queue: [],
    transfers: [],
    seedRules: [],
    library: [],
    libraryAll: [],
    news: [],
    tickerItems: [],
    feeds: [],
    avnv: { "dash-dl": "V", "dash-ul": "V", search: "V", traffic: "V", library: "A" },
    searchCat: "all",
    // Search results stay hidden (idle prompt) until the user searches or picks a filter/browse action.
    searchStarted: false,
    // Manual A/V/NV choice made while Search is on Tools (null = use the Tools default A).
    searchToolsVettingOverride: null,
    searchFits: false,
    searchEndangered: false,
    searchHub: "all",
    searchSort: "relevance",
    searchLimit: 100,
    trafficSub: "models",
    trafficStage: "all",
    libSub: "models",
    tickIdx: 0,
    tickTimer: null,
    tickPaused: false,
    sse: null,
    modalReturn: null,
    inspectData: null,
    selectedVariantId: null,
    wizardStep: 1,
    firstRunMode: false,
    firstRunSkipped: false,
    setupDetected: null,
    wizardReturnTab: "dashboard",
    wizardFocusTopic: "step1",
    refreshInFlight: false,
    trafficStatus: "all",
    trafficSource: "all",
    trafficSize: "all",
    trafficEndangered: false,
    trafficSort: "progress",
    libOrg: "all",
    libFormat: "all",
    libReady: "all",
    libCategory: "all",
    libSeedingOnly: false,
    libSort: "name",
    newsItem: null,
    newsReadFilter: "all",
    newsSource: "",
    feedsLoaded: false,
  };

  function esc(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function fmtBytes(b) {
    const n = Number(b || 0);
    if (n <= 0) return "0 B";
    const u = ["B", "KB", "MB", "GB", "TB"];
    let i = 0, v = n;
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    return (v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2)) + " " + u[i];
  }

  function fmtAge(ts) {
    if (!ts) return "";
    const d = new Date(ts);
    if (isNaN(d.getTime())) return ts;
    const sec = Math.max(0, Math.floor((Date.now() - d.getTime()) / 1000));
    if (sec < 60) return sec + "s ago";
    if (sec < 3600) return Math.floor(sec / 60) + "m ago";
    if (sec < 86400) return Math.floor(sec / 3600) + "h ago";
    return Math.floor(sec / 86400) + "d ago";
  }

  /* Caution badges (e.g. "⚠ New repo (<30d)", "⚠ Star spike") render as warn pills. */
  function isCautionBadge(b) { return String(b).trim().indexOf("⚠") === 0; }
  function badgePill(b, cls) {
    return isCautionBadge(b)
      ? '<span class="pill warn caution">' + esc(b) + "</span>"
      : '<span class="pill ' + cls + '">' + esc(b) + "</span>";
  }
  /* Search cards show up to 3 normal badges; caution badges are always shown. */
  function searchBadgePills(allBadges) {
    const badges = allBadges.filter((b) => !isHubBadge(b));
    const caution = badges.filter(isCautionBadge);
    const rest = badges.filter((b) => !isCautionBadge(b));
    return caution.map((b) => badgePill(b, "plain")).join("")
      + rest.slice(0, 3).map((b) => badgePill(b, "plain")).join("");
  }

  function parseJsonArr(raw) {
    if (Array.isArray(raw)) return raw;
    try { const v = JSON.parse(raw || "[]"); return Array.isArray(v) ? v : []; } catch (_) { return []; }
  }

  /* Search vetting defaults: Tools -> A (all discovered GitHub tools visible),
     All / Models / Datasets -> V. A manual A/V/NV pick inside Tools is kept
     until the user leaves Tools; leaving Tools restores V. */
  function applySearchVettingDefault() {
    state.avnv.search = state.searchCat === "tool" ? (state.searchToolsVettingOverride || "A") : "V";
    $$('.avnv[data-group="search"] button').forEach((x) => x.setAttribute("aria-pressed", String(x.dataset.mode === state.avnv.search)));
  }

  function avnvToQuery(mode) {
    if (mode === "A") return "all";
    if (mode === "NV") return "unvetted";
    return "vetted";
  }

  function vetBadge(status) {
    if (status === "quarantined") return '<span class="vet nv" data-tooltip="Q · Quarantined" data-tooltip-pos="top" data-tooltip-align="right">■ Q</span>';
    if (status === "unvetted") return '<span class="vet nv" data-tooltip="NV · Not vetted" data-tooltip-pos="top" data-tooltip-align="right">□ NV</span>';
    return '<span class="vet v" data-tooltip="V · Vetted" data-tooltip-pos="top" data-tooltip-align="right">■ V</span>';
  }

  function kindTag(kind) {
    const k = String(kind || "model").toLowerCase();
    if (k === "tool" || k === "tools") return '<span class="tag tool">Tool</span>';
    if (k === "dataset" || k === "datasets") return '<span class="tag dataset">Dataset</span>';
    if (k === "policy") return '<span class="tag policy">Policy</span>';
    return '<span class="tag model">Model</span>';
  }

  async function api(url, opts) {
    const res = await fetch(url, Object.assign({ headers: { "Content-Type": "application/json" } }, opts || {}));
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (_) { data = { raw: text }; }
    if (!res.ok) {
      const msg = (data && data.error) || text || ("HTTP " + res.status);
      throw new Error(msg);
    }
    return data;
  }

  let toastTimer = null;
  function toast(msg) {
    const el = $("#toast");
    if (!el) return;
    el.textContent = msg;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.hidden = true; }, 3200);
  }

  /* Footer STATUS no longer shows "last action" messages (they crowded HINTS);
     transient feedback stays on the toast system. Kept as a no-op for callers. */
  function setFootStatus(_msg) {}

  function fmtFreeCompact(bytes) {
    const n = Number(bytes);
    if (bytes === null || bytes === undefined || !Number.isFinite(n) || n < 0) return "–";
    const gb = n / (1024 * 1024 * 1024);
    if (gb >= 1024) return (gb / 1024).toFixed(1) + " TB";
    if (gb >= 100) return Math.round(gb) + " GB";
    if (gb >= 1) return gb.toFixed(1) + " GB";
    return Math.round(n / (1024 * 1024)) + " MB";
  }

  /* ---------- Shared 18-Widget Catalog (Dashboard Vitals & Footer Status Bar) ---------- */
  const WIDGET_CATALOG = [
    { id: "live_throughput",  label: "Live Throughput",  shortLabel: "Traffic",    category: "Speed",   tooltip: "Combined live download and upload bandwidth" },
    { id: "download_speed",   label: "Download Speed",   shortLabel: "DL",         category: "Speed",   tooltip: "Current aggregate download speed" },
    { id: "upload_speed",     label: "Upload Speed",     shortLabel: "UL",         category: "Speed",   tooltip: "Current aggregate upload speed" },
    { id: "active_swarms",    label: "Active Swarms",    shortLabel: "Swarms",     category: "Swarm",   tooltip: "Active downloading and seeding swarms" },
    { id: "session_totals",   label: "Session Totals",   shortLabel: "Session",    category: "Swarm",   tooltip: "Total bytes downloaded and uploaded in active transfers" },
    { id: "peers_dht",        label: "Peers / DHT",      shortLabel: "Peers",      category: "Swarm",   tooltip: "Connected swarm peers and DHT status" },
    { id: "give_back_ratio",  label: "Give-Back Ratio",  shortLabel: "Give-Back",  category: "Swarm",   tooltip: "Opt-in Give-Back seeding status and cap" },
    { id: "nvme_staging",     label: "Staging Space",    shortLabel: "Staging",    category: "Storage", tooltip: "Staging usage / quota and free disk space" },
    { id: "archive_space",    label: "Archive Space",    shortLabel: "Archive",    category: "Storage", tooltip: "Archive library size and free disk space" },
    { id: "gpu_vram",         label: "GPU / VRAM",       shortLabel: "VRAM",       category: "System",  tooltip: "Configured rig VRAM ceiling" },
    { id: "library_count",    label: "Total Library",    shortLabel: "Library",    category: "Library", tooltip: "Total vetted & unvetted items in your library" },
    { id: "models_count",     label: "Models Count",     shortLabel: "Models",     category: "Library", tooltip: "Models stored in your library" },
    { id: "datasets_count",   label: "Datasets Count",   shortLabel: "Datasets",   category: "Library", tooltip: "Datasets stored in your library" },
    { id: "tools_count",      label: "Tools Count",      shortLabel: "Tools",      category: "Library", tooltip: "AI tools stored in your library" },
    { id: "vetting_gate",     label: "Vetting Gate",     shortLabel: "Vetting",    category: "Safety",  tooltip: "Security vetting gate status" },
    { id: "agent_queue",      label: "Agent Queue",      shortLabel: "Queue",      category: "Safety",  tooltip: "Pending agent download requests and YOLO Mode state" },
    { id: "quarantine_count", label: "Quarantine",       shortLabel: "Quarantine", category: "Safety",  tooltip: "Items currently held in quarantine" },
    { id: "version_update",   label: "Version / Updates",shortLabel: "Version",    category: "System",  tooltip: "Running Omog version and update status" },
  ];
  const WIDGET_BY_ID = Object.fromEntries(WIDGET_CATALOG.map((w) => [w.id, w]));
  const DEFAULT_DASHBOARD_VITALS = ["live_throughput", "active_swarms", "nvme_staging", "archive_space", "vetting_gate"];
  const DEFAULT_FOOTER_WIDGETS = ["live_throughput", "nvme_staging", "archive_space", "vetting_gate"];

  function activeDashboardVitals() {
    if (state.settings && Array.isArray(state.settings.dashboard_vitals)) return state.settings.dashboard_vitals;
    return DEFAULT_DASHBOARD_VITALS;
  }

  function activeFooterWidgets() {
    if (state.settings && Array.isArray(state.settings.footer_widgets)) return state.settings.footer_widgets;
    return DEFAULT_FOOTER_WIDGETS;
  }

  function getWidgetTelemetry() {
    const h = state.health || {};
    const s = state.settings || {};
    const cfg = s.config || {};
    const transfers = state.transfers || [];
    const dlList = transfers.filter((t) => t.stage === "downloading" || t.stage === "vetting" || t.stage === "verifying" || t.stage === "metadata" || t.stage === "queued");
    const ulList = transfers.filter((t) => t.stage === "seeding");
    const dlBps = transfers.length
      ? transfers.reduce((a, t) => a + Number(t.download_speed_bps || 0), 0)
      : Number(h.download_speed_bps || 0);
    const ulBps = transfers.length
      ? transfers.reduce((a, t) => a + Number(t.upload_speed_bps || 0), 0)
      : Number(h.upload_speed_bps || 0);
    const dlMbps = dlBps / (1024 * 1024);
    const ulMbps = ulBps / (1024 * 1024);
    const activeDl = transfers.length ? dlList.length : Number(h.active_downloads || 0);
    const activeUl = transfers.length ? ulList.length : Number(h.active_seeding || 0);
    const activeSwarms = activeDl + activeUl;
    const stagingBytes = dlList.reduce((acc, t) => acc + Number(t.progress_bytes || 0), 0);
    const quotaGb = Number(cfg.nvme_seeding_quota_gb || 500);
    const stagingPct = quotaGb > 0 ? Math.min(100, (stagingBytes / (quotaGb * 1024 * 1024 * 1024)) * 100) : 0;
    const sessionDl = transfers.length
      ? transfers.reduce((acc, t) => acc + Number(t.progress_bytes || 0), 0)
      : Number(h.session_downloaded_bytes || 0);
    const sessionUl = transfers.length
      ? transfers.reduce((acc, t) => acc + Number(t.uploaded_bytes_total || 0), 0)
      : Number(h.session_uploaded_bytes || 0);
    const peers = transfers.length
      ? transfers.reduce((acc, t) => acc + Number(t.peers || 0), 0)
      : Number(h.peers_connected || 0);
    const dhtOn = h.dht_enabled !== false;

    const allLib = state.libraryAll || state.library || [];
    const haveLib = allLib.length > 0 || h.library_count === undefined;
    const libCount = haveLib ? allLib.length : Number(h.library_count || 0);
    const modelsCount = haveLib ? allLib.filter((e) => e.item_type === "model").length : Number(h.models_count || 0);
    const datasetsCount = haveLib ? allLib.filter((e) => e.item_type === "dataset").length : Number(h.datasets_count || 0);
    const toolsCount = haveLib ? allLib.filter((e) => e.item_type === "tool").length : Number(h.tools_count || 0);
    const vettedLib = haveLib ? allLib.filter((e) => e.vetting_status === "vetted").length : Number(h.vetted_count || 0);
    const unvettedLib = haveLib ? allLib.filter((e) => e.vetting_status !== "vetted").length : Number(h.unvetted_count || 0);
    const archiveBytes = haveLib
      ? allLib.reduce((acc, e) => acc + Number(e.size_bytes || 0), 0)
      : Number(h.library_total_bytes || 0);

    const vettingOn = s.vetting_enabled !== undefined ? !!s.vetting_enabled : (h.vetting_enabled !== false);
    const gbOn = s.give_back_enabled !== undefined ? !!s.give_back_enabled : !!h.give_back_enabled;
    const yoloOn = s.agent_queue_auto_approve !== undefined ? !!s.agent_queue_auto_approve : !!h.agent_queue_auto_approve;
    const pendingQueue = (state.queue && state.queue.length)
      ? state.queue.filter((q) => q.status === "pending").length
      : Number(h.agent_queue_pending || 0);
    const qTransfers = transfers.filter((t) => t.stage === "quarantined").length;
    const quarantineCount = Math.max(qTransfers, Number(h.quarantine_count || 0));
    const stagingOnly = h.archive_enabled === false || cfg.archive_enabled === false;
    const upd = (typeof updateUi !== "undefined" && updateUi.status) ? updateUi.status : null;
    const version = (upd && upd.current_version) || h.version || "0.1.4-beta";
    const updateAvail = (upd && upd.state === "available") || !!h.update_available;
    const latestVer = (upd && upd.available_version) || h.latest_version || "";

    return {
      h, cfg, dlMbps, ulMbps, activeDl, activeUl, activeSwarms, stagingBytes, quotaGb, stagingPct,
      sessionDl, sessionUl, peers, dhtOn, libCount, modelsCount, datasetsCount, toolsCount,
      vettedLib, unvettedLib, archiveBytes, vettingOn, gbOn, yoloOn, pendingQueue, quarantineCount,
      stagingOnly, version, updateAvail, latestVer,
    };
  }

  function buildWidgetView(id, t) {
    const meta = WIDGET_BY_ID[id] || { id, label: id, shortLabel: id, tooltip: id };
    const stFree = fmtFreeCompact(t.h.staging_free_bytes);
    const arFree = fmtFreeCompact(t.h.archive_free_bytes);
    switch (id) {
      case "live_throughput":
        return {
          label: "↑ ↓ Live Throughput",
          shortLabel: "Traffic",
          extraClass: "throughput",
          valHtml: '<span class="down">↓ ' + t.dlMbps.toFixed(1) + '</span> <span class="muted">/</span> <span class="up">↑ ' + t.ulMbps.toFixed(1) + '</span> <small>MB/s</small>',
          subText: t.activeSwarms > 0 ? (t.activeDl + " down · " + t.activeUl + " up") : "daemon idle",
          footerHtml: '↓ <b>' + t.dlMbps.toFixed(1) + '</b> ↑ <b>' + t.ulMbps.toFixed(1) + '</b> <span class="foot-unit">MB/s</span>',
          tooltip: meta.tooltip,
        };
      case "download_speed":
        return {
          label: "↓ Download Speed",
          shortLabel: "DL",
          valHtml: '<span class="down">↓ ' + t.dlMbps.toFixed(1) + '</span> <small>MB/s</small>',
          subText: t.activeDl + " downloading",
          footerHtml: '<span class="down">↓ <b>' + t.dlMbps.toFixed(1) + '</b></span> <span class="foot-unit">MB/s</span>',
          tooltip: meta.tooltip,
        };
      case "upload_speed":
        return {
          label: "↑ Upload Speed",
          shortLabel: "UL",
          valHtml: '<span class="up">↑ ' + t.ulMbps.toFixed(1) + '</span> <small>MB/s</small>',
          subText: t.activeUl + " seeding",
          footerHtml: '<span class="up">↑ <b>' + t.ulMbps.toFixed(1) + '</b></span> <span class="foot-unit">MB/s</span>',
          tooltip: meta.tooltip,
        };
      case "active_swarms":
        return {
          label: "Active Swarms",
          shortLabel: "Swarms",
          valHtml: t.activeSwarms + " <small>active</small>",
          subText: t.activeDl + " downloading · " + t.activeUl + " seeding",
          footerHtml: "<b>" + t.activeSwarms + '</b> <span class="foot-unit">(' + t.activeDl + "↓/" + t.activeUl + "↑)</span>",
          tooltip: meta.tooltip,
        };
      case "session_totals":
        return {
          label: "Session Totals",
          shortLabel: "Session",
          valHtml: '<span class="down">↓ ' + esc(fmtBytes(t.sessionDl)) + '</span> <span class="muted">/</span> <span class="up">↑ ' + esc(fmtBytes(t.sessionUl)) + "</span>",
          subText: "transferred across transfers",
          footerHtml: "↓ <b>" + esc(fmtBytes(t.sessionDl)) + "</b> ↑ <b>" + esc(fmtBytes(t.sessionUl)) + "</b>",
          tooltip: meta.tooltip,
        };
      case "peers_dht":
        return {
          label: "Peers / DHT",
          shortLabel: "Peers",
          valHtml: t.peers + " <small>peers</small>",
          subText: t.dhtOn ? "DHT active" : "DHT off",
          footerHtml: "<b>" + t.peers + '</b> <span class="foot-unit">· ' + (t.dhtOn ? "DHT ON" : "DHT OFF") + "</span>",
          tooltip: meta.tooltip,
        };
      case "give_back_ratio":
        return {
          label: "Give-Back Ratio",
          shortLabel: "Give-Back",
          valClass: t.gbOn ? "" : "off",
          valHtml: t.gbOn ? "ON" : "OFF",
          subText: t.gbOn
            ? "max ratio " + (t.cfg.give_back_max_ratio || t.h.give_back_max_ratio || 3.0) + " · cap " + (t.cfg.give_back_disk_cap_gb || t.h.give_back_disk_cap_gb || 500) + " GB"
            : "opt-in · not seeding back",
          footerHtml: '<b class="' + (t.gbOn ? "fw-ok" : "fw-muted") + '">' + (t.gbOn ? "ON" : "OFF") + "</b>",
          tooltip: meta.tooltip,
        };
      case "nvme_staging":
        return {
          label: t.stagingOnly ? "Disk Space" : "Staging Space",
          shortLabel: t.stagingOnly ? "Disk" : "Staging",
          valHtml: esc(fmtBytes(t.stagingBytes)) + " <small>/ " + t.quotaGb + " GB</small>",
          meterPct: t.stagingPct,
          subText: (t.cfg.staging_dir || "staging dir") + (stFree !== "–" ? " · " + stFree + " free" : ""),
          footerHtml: "<b>" + esc(stFree) + "</b> free",
          tooltip: meta.tooltip,
        };
      case "archive_space":
        return {
          label: "Archive Space",
          shortLabel: "Archive",
          valHtml: t.libCount + " <small>items" + (t.archiveBytes > 0 ? " · " + esc(fmtBytes(t.archiveBytes)) : "") + "</small>",
          subText: (t.cfg.weights_library_dir || "archive dir") + (arFree !== "–" ? " · " + arFree + " free" : ""),
          footerHtml: "<b>" + esc(arFree) + "</b> free",
          tooltip: meta.tooltip,
        };
      case "gpu_vram": {
        const vram = t.cfg.rig_vram_gb || t.h.rig_vram_gb || 16;
        return {
          label: "GPU / VRAM",
          shortLabel: "VRAM",
          valHtml: esc(vram) + " <small>GB rig</small>",
          subText: "configured rig ceiling",
          footerHtml: "<b>" + esc(vram) + '</b> <span class="foot-unit">GB</span>',
          tooltip: meta.tooltip,
        };
      }
      case "library_count":
        return {
          label: "Total Library",
          shortLabel: "Library",
          valHtml: t.libCount + " <small>items</small>",
          subText: t.modelsCount + " models · " + t.datasetsCount + " datasets · " + t.toolsCount + " tools",
          footerHtml: "<b>" + t.libCount + '</b> <span class="foot-unit">items</span>',
          tooltip: meta.tooltip,
        };
      case "models_count":
        return {
          label: "Models Count",
          shortLabel: "Models",
          valHtml: t.modelsCount + " <small>models</small>",
          subText: "in library archive",
          footerHtml: "<b>" + t.modelsCount + "</b>",
          tooltip: meta.tooltip,
        };
      case "datasets_count":
        return {
          label: "Datasets Count",
          shortLabel: "Datasets",
          valHtml: t.datasetsCount + " <small>datasets</small>",
          subText: "in library archive",
          footerHtml: "<b>" + t.datasetsCount + "</b>",
          tooltip: meta.tooltip,
        };
      case "tools_count":
        return {
          label: "Tools Count",
          shortLabel: "Tools",
          valHtml: t.toolsCount + " <small>tools</small>",
          subText: "in library archive",
          footerHtml: "<b>" + t.toolsCount + "</b>",
          tooltip: meta.tooltip,
        };
      case "vetting_gate":
        return {
          label: "Vetting Gate",
          shortLabel: "Vetting",
          valStyle: "color:" + (t.vettingOn ? "var(--omog-ok)" : "var(--omog-danger)"),
          valHtml: (t.vettingOn ? "ON" : "OFF") + " <small>· " + t.vettedLib + " vetted</small>",
          subText: (t.vettingOn ? "scan gate ON" : "UNVETTED MODE") + " · " + t.unvettedLib + " unvetted",
          footerHtml: '<b class="' + (t.vettingOn ? "fw-ok" : "fw-danger") + '">' + (t.vettingOn ? "ON" : "OFF") + "</b>",
          tooltip: meta.tooltip,
        };
      case "agent_queue":
        return {
          label: "Agent Queue",
          shortLabel: "Queue",
          valHtml: t.pendingQueue + " <small>pending</small>" + (t.yoloOn ? ' <span class="pill warn widget-yolo-pill">YOLO ON</span>' : ""),
          subText: t.yoloOn ? "YOLO auto-approve ON" : "manual approval required",
          footerHtml: "<b>" + t.pendingQueue + "</b>" + (t.yoloOn ? ' <span class="fw-yolo">YOLO ON</span>' : ' <span class="foot-unit">pending</span>'),
          tooltip: meta.tooltip,
        };
      case "quarantine_count":
        return {
          label: "Quarantine",
          shortLabel: "Quarantine",
          valStyle: "color:" + (t.quarantineCount > 0 ? "var(--omog-danger)" : "var(--omog-ok)"),
          valHtml: t.quarantineCount > 0 ? (t.quarantineCount + " <small>held</small>") : "0 <small>clean</small>",
          subText: t.quarantineCount > 0 ? "review in Quarantine" : "no quarantined items",
          footerHtml: '<b class="' + (t.quarantineCount > 0 ? "fw-danger" : "fw-ok") + '">' + (t.quarantineCount > 0 ? t.quarantineCount + " held" : "0 clean") + "</b>",
          tooltip: meta.tooltip,
        };
      case "version_update":
        return {
          label: "Version / Updates",
          shortLabel: "Version",
          valHtml: "v" + esc(t.version) + (t.updateAvail ? ' <span class="pill warn widget-yolo-pill">Update</span>' : ""),
          subText: t.updateAvail ? ("v" + t.latestVer + " available") : "up to date",
          footerHtml: "<b>v" + esc(t.version) + "</b>" + (t.updateAvail ? ' <span class="fw-warn">↑ ' + esc(t.latestVer) + "</span>" : ""),
          tooltip: meta.tooltip,
        };
      default:
        return {
          label: meta.label,
          shortLabel: meta.shortLabel,
          valHtml: "–",
          subText: "",
          footerHtml: "–",
          tooltip: meta.tooltip,
        };
    }
  }

  /* Footer STATUS: daemon state + customizable ordered footer_widgets. */
  function renderFooterTelemetry() {
    const slot = $("#footer-widgets");
    if (!slot) return;
    const t = getWidgetTelemetry();
    const list = activeFooterWidgets();
    slot.innerHTML = list.map((id) => {
      const v = buildWidgetView(id, t);
      return '<span class="foot-widget" data-foot-widget="' + esc(id) + '" data-tooltip="' + esc(v.tooltip) + '" data-tooltip-pos="top" data-tooltip-align="left">'
        + '<span class="fw-lbl">' + esc(v.shortLabel) + "</span>"
        + '<span class="fw-val">' + v.footerHtml + "</span>"
        + "</span>";
    }).join("");
    refreshWidgetPreviewValues(t);
  }

  /* ---------- Shared Keybinds Table ---------- */
  function renderKeybindsHtml() {
    const rows = KEYBINDS.map((kb) => {
      const ks = kb.keys.map((k) => "<kbd>" + esc(k) + "</kbd>").join(" ");
      return "<tr><td>" + ks + "</td><td>" + esc(kb.action) + "</td></tr>";
    }).join("");
    return '<table class="keybinds-table" aria-label="Keyboard shortcuts"><thead><tr><th>Key</th><th>Action</th></tr></thead><tbody>' + rows + "</tbody></table>";
  }

  function initKeybindsTables() {
    const html = renderKeybindsHtml();
    const mBody = $("#keybinds-modal-body");
    if (mBody) mBody.innerHTML = html;
  }

  /* ---------- Theme Hot-Swap ---------- */
  function hotSwapThemeCss(modeHint, idHint) {
    const link = $("#omog-theme-css");
    if (link) {
      link.href = "/v1/theme.css?t=" + Date.now();
    }
    const root = document.documentElement;
    if (idHint === "high-contrast" || modeHint === "high-contrast") {
      root.setAttribute("data-theme", "high-contrast");
      root.setAttribute("data-mode", "dark");
    } else {
      root.setAttribute("data-theme", "omarchy");
      root.setAttribute("data-mode", modeHint === "light" ? "light" : "dark");
    }
  }

  /* ---------- Hash & Tab Navigation ---------- */
  function parseHash() {
    const out = {};
    const h = (location.hash || "").replace(/^#/, "");
    h.split("&").forEach((part) => {
      const [k, v] = part.split("=");
      if (k) out[decodeURIComponent(k)] = decodeURIComponent(v || "");
    });
    return out;
  }

  function updateRefreshTooltip() {
    const btn = $("#btn-refresh");
    if (!btn) return;
    const lbl = REFRESH_LABELS[state.tab] || "Refresh (r · Shift+R all)";
    btn.removeAttribute("title");
    btn.setAttribute("data-tooltip", lbl);
    btn.setAttribute("aria-label", lbl);
  }

  function showTab(tabName) {
    const isOnboarding = tabName === "onboarding";
    const t = isOnboarding ? "onboarding" : (TABS.includes(tabName) ? tabName : "dashboard");
    state.tab = t;
    document.body.dataset.tab = t;
    $$(".screen").forEach((s) => {
      const on = s.id === "screen-" + t;
      s.hidden = !on;
      // CSS shows screens via .screen.active (display: grid); keep it in sync with [hidden].
      s.classList.toggle("active", on);
    });
    $$(".tabbar [data-go]").forEach((a) => {
      const active = a.dataset.go === t;
      a.classList.toggle("active", active);
      a.setAttribute("aria-current", active ? "page" : "false");
    });
    updateRefreshTooltip();
    setWizardChrome(t === "onboarding");
    if (t === "onboarding") {
      loadSetupWizard();
    }
    if (t === "news" && !state.feedsLoaded) {
      ensureNewsFeedsLoaded().then(() => loadNews()).catch(() => {});
    }
  }

  function go(tabName, extraHash) {
    if (state.tab === "settings" && tabName !== "settings") resetStagedTheme(true);
    if (tabName === "onboarding") {
      location.hash = "#view=onboarding";
    } else {
      location.hash = "#tab=" + tabName + (extraHash ? "&" + extraHash : "");
    }
    showTab(tabName);
  }

  /* ---------- Modals ---------- */
  function anyModalOpen() {
    return $$(".modal-backdrop").some((m) => !m.hidden);
  }

  function closeAnyModal() {
    let closed = false;
    $$(".modal-backdrop").forEach((m) => {
      if (!m.hidden) { m.hidden = true; closed = true; }
    });
    if (closed && state.modalReturn && document.contains(state.modalReturn)) {
      state.modalReturn.focus();
    }
    if (closed) {
      state.modalReturn = null;
      if (typeof updateFooterHints === "function") updateFooterHints();
    }
    return closed;
  }

  function openBackdrop(id, trigger, focusSel) {
    closeAnyModal();
    state.modalReturn = trigger || document.activeElement || null;
    const el = $("#" + id);
    if (!el) return;
    el.hidden = false;
    const f = $(focusSel || ".modal-x", el);
    if (f) f.focus();
  }

  function openAbout(trigger) {
    /* The About version line is fixed beta copy ("Omog v0.1.4-beta"); do not
       overwrite it with the daemon's crate version. */
    openBackdrop("about-backdrop", trigger, ".modal-x");
  }

  function toggleKeybindsModal(trigger) {
    const bd = $("#keybinds-backdrop");
    if (bd && !bd.hidden) {
      closeAnyModal();
      return;
    }
    openBackdrop("keybinds-backdrop", trigger, ".modal-x");
  }


  let restartPollTimer = null;

  function showSettingsRestartBanner(fieldsText) {
    const banner = $("#settings-restart-banner");
    const msgEl = $("#settings-restart-banner-msg");
    if (!banner) return;
    if (msgEl) {
      msgEl.textContent = fieldsText
        ? "Settings saved — restart the daemon to apply: " + fieldsText
        : "Saved settings require a daemon restart to apply.";
    }
    banner.hidden = false;
  }

  function hideSettingsRestartBanner() {
    const banner = $("#settings-restart-banner");
    if (banner) banner.hidden = true;
  }

  function countActiveTransfers() {
    return (state.transfers || []).filter((t) => {
      const st = String(t.stage || t.state || "").toLowerCase();
      return st === "queued" || st === "downloading" || st === "verifying" || st === "promoting" || st === "seeding" || st === "metadata";
    }).length;
  }

  function setDaemonRestartInline(text, kind) {
    const el = $("#daemon-restart-status");
    if (!el) return;
    el.textContent = text || "";
    el.className = "set-status" + (kind ? " " + kind : "");
  }

  function requestDaemonRestart(trigger) {
    const active = countActiveTransfers();
    const pill = $("#restart-modal-pill");
    const title = $("#restart-modal-title");
    const msg = $("#restart-modal-msg");
    const pollEl = $("#restart-modal-poll");
    const confirmBtn = $("#btn-restart-confirm");
    const retryBtn = $("#btn-restart-retry");
    const foot = $("#restart-modal-foot");
    if (active > 0) {
      if (pill) { pill.className = "pill warn"; pill.textContent = "▲ Active Transfers"; }
      if (title) title.textContent = "Restart Daemon With Active Transfers?";
      if (msg) {
        msg.textContent = active + " active transfer" + (active === 1 ? " is" : "s are")
          + " currently running. Restarting will pause/stop active transfers briefly while the daemon shuts down and restarts.";
      }
      if (pollEl) { pollEl.hidden = true; pollEl.textContent = ""; }
      if (confirmBtn) { confirmBtn.hidden = false; confirmBtn.disabled = false; }
      if (retryBtn) retryBtn.hidden = true;
      if (foot) foot.textContent = "Esc cancels";
      openBackdrop("restart-backdrop", trigger, "#btn-restart-confirm");
      return;
    }
    executeDaemonRestart(trigger);
  }

  async function executeDaemonRestart(trigger) {
    if (restartPollTimer) { clearTimeout(restartPollTimer); restartPollTimer = null; }
    const pill = $("#restart-modal-pill");
    const title = $("#restart-modal-title");
    const msg = $("#restart-modal-msg");
    const pollEl = $("#restart-modal-poll");
    const confirmBtn = $("#btn-restart-confirm");
    const retryBtn = $("#btn-restart-retry");
    const foot = $("#restart-modal-foot");
    if (pill) { pill.className = "pill warn"; pill.textContent = "◌ Reconnecting"; }
    if (title) title.textContent = "Reconnecting…";
    if (msg) msg.textContent = "Omog is restarting in the background. Waiting for it to come back online…";
    if (pollEl) { pollEl.hidden = false; pollEl.textContent = "Sending restart request…"; }
    if (confirmBtn) confirmBtn.hidden = true;
    if (retryBtn) retryBtn.hidden = true;
    if (foot) foot.textContent = "Checking automatically every second";
    setDaemonRestartInline("Reconnecting…", "warn");
    openBackdrop("restart-backdrop", trigger, ".modal-x");

    try {
      await fetch("/v1/daemon/restart", { method: "POST" });
    } catch (_) {
      // Expected if daemon closed socket immediately
    }

    pollDaemonHealthReconnect(Date.now(), false);
  }

  async function pollDaemonHealthReconnect(startedAt, sawDrop) {
    const elapsed = Date.now() - startedAt;
    const pollEl = $("#restart-modal-poll");
    if (elapsed > 20000) {
      const pill = $("#restart-modal-pill");
      const title = $("#restart-modal-title");
      const msg = $("#restart-modal-msg");
      const retryBtn = $("#btn-restart-retry");
      if (pill) { pill.className = "pill err"; pill.textContent = "■ Offline"; }
      if (title) title.textContent = "Daemon Did Not Come Back Automatically";
      if (msg) {
        msg.textContent = "The daemon stopped cleanly. If it is not managed by systemd --user (Restart=always), start it again with 'omog daemon' and click Retry Connection.";
      }
      if (pollEl) pollEl.textContent = "Timed out after 20s waiting for /v1/health";
      if (retryBtn) { retryBtn.hidden = false; retryBtn.focus(); }
      setDaemonRestartInline("Daemon stopped (manual restart needed)", "warn");
      return;
    }

    if (pollEl) {
      pollEl.textContent = "Reconnecting… polling /v1/health (" + Math.max(1, Math.round(elapsed / 1000)) + "s)";
    }

    // Wait briefly so the old process has time to exit before checking health
    if (elapsed < 700) {
      restartPollTimer = setTimeout(() => pollDaemonHealthReconnect(startedAt, sawDrop), 450);
      return;
    }

    try {
      const res = await fetch("/v1/health", { cache: "no-store" });
      if (res.ok && (sawDrop || elapsed >= 1400)) {
        hideSettingsRestartBanner();
        setDaemonRestartInline("✓ Daemon reconnected", "ok");
        closeAnyModal();
        await Promise.all([loadHealth(), loadSettings()]);
        fillSettingsForms(true);
        toast("Daemon restarted and reconnected");
        return;
      }
    } catch (_) {
      sawDrop = true;
    }
    restartPollTimer = setTimeout(() => pollDaemonHealthReconnect(startedAt, sawDrop), 500);
  }

  function toggleLegendModal(trigger) {
    const bd = $("#legend-backdrop");
    if (bd && !bd.hidden) {
      closeAnyModal();
      return;
    }
    openBackdrop("legend-backdrop", trigger, ".modal-x");
  }

  /* ---------- Data Loaders ---------- */
  async function loadHealth() {
    const h = await api("/v1/health");
    state.health = h;
    noteNewsRefreshSeq(h);
    $("#foot-daemon").textContent = h.ok ? "running" : "degraded";
    renderFooterTelemetry();
    return h;
  }

  async function loadSettings() {
    const s = await api("/v1/settings");
    state.settings = s;
    renderFooterTelemetry();
    renderSettingsState();
    applyVitalsConfig();
    return s;
  }

  async function loadThemes() {
    const th = await api("/v1/themes");
    state.themes = th;
    if (th && th.resolved) {
      hotSwapThemeCss(th.resolved.mode, th.resolved.id);
    }
    renderThemesSettings();
    return th;
  }

  async function loadSwarm() {
    const vDashDl = avnvToQuery(state.avnv["dash-dl"]);
    const vDashUl = avnvToQuery(state.avnv["dash-ul"]);
    const vTraffic = avnvToQuery(state.avnv.traffic);
    const [allData, dlData, ulData, trData] = await Promise.all([
      api("/v1/swarm?vetting=all"),
      vDashDl === "all" ? null : api("/v1/swarm?vetting=" + vDashDl),
      vDashUl === "all" ? null : api("/v1/swarm?vetting=" + vDashUl),
      vTraffic === "all" ? null : api("/v1/swarm?vetting=" + vTraffic),
    ]);
    state.transfers = allData.transfers || [];
    state.seedRules = allData.seed_rules || [];
    renderDashboardTransfers((dlData || allData).transfers || [], (ulData || allData).transfers || []);
    renderTraffic((trData || allData).transfers || [], allData.transfers || []);
    renderVitals();
    renderNeedAttn();
    renderFooterTelemetry();
    renderGiveBackState(allData.give_back_enabled);
    return allData;
  }

  async function loadQueue() {
    const q = await api("/v1/queue");
    state.queue = q.queue || [];
    renderQueue();
    renderNeedAttn();
    renderVitals();
    renderFooterTelemetry();
    return q;
  }

  let dropsAbort = null;
  let dropsSeq = 0;

  function setSearchLiveBusy(on) {
    const el = $("#search-live-status");
    if (el) el.hidden = !on;
    const res = $("#search-results");
    if (res) res.classList.toggle("search-results-loading", !!on);
  }

  async function loadDrops(opts) {
    const options = opts || {};
    const qVal = ($("#search-input") ? $("#search-input").value : "").trim();
    const wantLive = !!(qVal && options.live !== false);
    const params = new URLSearchParams();
    params.set("item_type", state.searchCat);
    params.set("vetting", avnvToQuery(state.avnv.search));
    if (qVal) params.set("q", qVal);
    if (wantLive) params.set("live", "1");

    if (dropsAbort) {
      try { dropsAbort.abort(); } catch (_) {}
      dropsAbort = null;
    }
    const ctrl = typeof AbortController === "function" ? new AbortController() : null;
    dropsAbort = ctrl;
    const seq = ++dropsSeq;

    if (wantLive) {
      setSearchLiveBusy(true);
      const wrap = $("#search-results");
      if (wrap && (!state.drops.length || $("#search-idle-prompt"))) {
        wrap.innerHTML = '<div class="empty-state search-busy-state"><span class="search-live-spin" aria-hidden="true"></span><span>Searching live hubs (OpenFace, Bit Face, NostrFace, Pirate Face, Swarm Finder, ModelScope)…</span></div>';
      }
    }

    try {
      const data = await api("/v1/drops?" + params.toString(), ctrl ? { signal: ctrl.signal } : undefined);
      if (seq !== dropsSeq) return data;
      state.drops = data.items || [];
      updateHubDropdown();
      renderSearchResults();
      return data;
    } catch (err) {
      if (err && err.name === "AbortError") return { items: state.drops, aborted: true };
      throw err;
    } finally {
      if (seq === dropsSeq) {
        dropsAbort = null;
        setSearchLiveBusy(false);
      }
    }
  }

  async function loadLibrary() {
    const vLib = avnvToQuery(state.avnv.library);
    const params = new URLSearchParams();
    params.set("vetting", vLib);
    const [data, allData] = await Promise.all([
      api("/v1/library?" + params.toString()),
      vLib === "all" ? null : api("/v1/library?vetting=all"),
    ]);
    state.library = data.library || [];
    state.libraryAll = allData ? (allData.library || []) : state.library;
    renderLibrary();
    renderVitals();
    renderFooterTelemetry();
    return data;
  }

  /* News: context-aware Sources dropdown. Lists only feeds whose category is
     currently checked (Policy feeds only when Policy is opted in AND checked),
     sorted alphabetically by display name. */
  function newsSourceOptions() {
    const checked = $$('#screen-news .check input[data-cat]:checked').map((i) => i.dataset.cat);
    const policyEnabled = !!(state.settings && state.settings.news_policy_enabled);
    const allowed = new Set(checked.filter((k) => k !== "policy" || policyEnabled));
    const names = [];
    (state.feeds || []).forEach((f) => {
      if (!f || f.active === false || f.enabled === false) return;
      const kind = String(f.kind || "");
      if (!allowed.has(kind)) return;
      if (kind === "policy" && !(policyEnabled && checked.includes("policy"))) return;
      const name = String(f.name || "").trim();
      if (name && !names.includes(name)) names.push(name);
    });
    names.sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" }) || a.localeCompare(b));
    return names;
  }

  /* Rebuild the dropdown; if the selected source is no longer available, reset to All sources. */
  function syncNewsSourceFilter() {
    const sel = $("#news-source-filter");
    if (!sel) return;
    const names = newsSourceOptions();
    const want = state.newsSource || "";
    sel.innerHTML = '<option value="">All Feeds</option>'
      + names.map((n) => '<option value="' + esc(n) + '">' + esc(n) + "</option>").join("");
    if (want && !names.includes(want)) state.newsSource = "";
    sel.value = state.newsSource || "";
    if (sel.selectedIndex < 0) { sel.selectedIndex = 0; state.newsSource = ""; }
  }

  async function ensureNewsFeedsLoaded() {
    if (state.feedsLoaded) return;
    try { await loadNewsFeeds(); } catch (_) { /* dropdown stays at All sources */ }
  }

  async function loadNews() {
    await ensureNewsFeedsLoaded();
    syncNewsSourceFilter();
    const qVal = ($("#news-search") ? $("#news-search").value : "").trim();
    const checked = $$('.check input[data-cat]:checked').map((i) => i.dataset.cat);
    const policyEnabled = !!(state.settings && state.settings.news_policy_enabled);
    const allowed = checked.filter((k) => k !== "policy" || policyEnabled);
    const hint = $("#news-policy-hint");
    if (hint) {
      hint.hidden = !(checked.includes("policy") && !policyEnabled);
    }
    if (!allowed.length) {
      state.news = [];
      renderNews();
      return { items: [] };
    }
    const params = new URLSearchParams();
    params.set("kinds", allowed.join(","));
    if (qVal) params.set("q", qVal);
    if (state.newsSource) params.set("source", state.newsSource);
    const data = await api("/v1/news?" + params.toString());
    state.news = data.items || [];
    renderNews();
    updateNewsMarkAllState();
    return data;
  }

  /* News: "Mark all read" is disabled when no unread story is currently listed. */
  function updateNewsMarkAllState() {
    const btn = $("#news-mark-all-btn");
    if (!btn) return;
    const unread = (state.news || []).some((n) => !n.read_at);
    btn.disabled = !unread;
    btn.setAttribute("aria-disabled", String(!unread));
    btn.title = unread ? "Mark every unread story as read" : "No unread stories";
  }

  async function markAllNewsRead() {
    const btn = $("#news-mark-all-btn");
    if (btn && btn.disabled) return;
    try {
      const res = await api("/v1/news/read-all", { method: "POST" });
      const stamp = (res && res.read_at) || new Date().toISOString();
      const policyEnabled = !!(state.settings && state.settings.news_policy_enabled);
      (state.news || []).forEach((n) => { if (!n.read_at && (policyEnabled || n.kind !== "policy")) n.read_at = stamp; });
      renderNews();
      updateNewsMarkAllState();
      const n = (res && res.marked) || 0;
      toast(n ? "Marked " + n + " " + (n === 1 ? "story" : "stories") + " as read" : "No unread stories");
      loadNewsTicker().catch(() => {});
    } catch (err) {
      toast("Could not mark all read: " + err.message);
    }
  }

  async function loadNewsTicker() {
    const data = await api("/v1/news/ticker");
    const items = (data && data.enabled && Array.isArray(data.items)) ? data.items : [];
    // Keep the headline the reader is on when it is still in the new list, so a
    // background refresh never yanks the ticker back to story 1 mid-rotation.
    const current = state.tickerItems[state.tickIdx];
    const keep = current ? items.findIndex((n) => n.id === current.id) : -1;
    state.tickerItems = items;
    const tk = $("#ticker");
    if (tk) {
      tk.hidden = !(data && data.enabled && items.length > 0);
    }
    state.tickIdx = keep >= 0 ? keep : 0;
    renderTicker();
    return data;
  }

  /* DBS-72: the daemon bumps news_refresh_seq after every completed news refresh
     (manual Refresh feeds, top-right Refresh, or the hourly background refresh).
     The 10s health poll compares it and reloads the Dashboard ticker, plus the
     News list when the News tab is open, without a page reload. Search text,
     category checks, the Sources choice and the All/Unread/Read filter are read
     live by loadNews, and an open article modal is left alone. */
  function noteNewsRefreshSeq(h) {
    if (!h || typeof h.news_refresh_seq !== "number") return;
    const prev = state.newsRefreshSeq;
    state.newsRefreshSeq = h.news_refresh_seq;
    if (typeof prev === "number" && h.news_refresh_seq !== prev) {
      reloadNewsViews().catch(() => {});
    }
  }

  function reloadNewsViews() {
    const jobs = [loadNewsTicker()];
    if (state.tab === "news") jobs.push(loadNews());
    return Promise.all(jobs);
  }

  /* Pull fresh stories from the feeds (soft-cooldown guarded server-side), then
     redraw the ticker and News list from the same live news_items table. */
  async function refreshNewsFeeds() {
    const res = await api("/v1/news/refresh", { method: "POST" });
    await Promise.all([loadNews(), loadNewsTicker()]);
    return res;
  }

  async function loadNewsFeeds() {
    const data = await api("/v1/news/feeds");
    state.feeds = data.feeds || [];
    state.feedsLoaded = true;
    renderNewsFeedsSettings(data);
    syncNewsSourceFilter();
    return data;
  }

  /* ---------- Renderers ---------- */
  function applyVitalsConfig() {
    renderVitals();
    renderFooterTelemetry();
  }

  function renderVitals() {
    const wrap = $("#vital-boxes");
    if (!wrap) return;
    const enabled = activeDashboardVitals();
    const t = getWidgetTelemetry();
    const updEl = $("#vitals-updated");
    if (updEl) {
      updEl.textContent = "live · updated " + new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
    }
    wrap.dataset.count = String(enabled.length);
    if (!enabled.length) {
      wrap.innerHTML = '<div class="vbox vbox-empty"><div class="lbl">Vitals</div><div class="sub">No Vitals widgets enabled — configure in Settings → 02 Vitals &amp; Footer.</div></div>';
      wrap.style.gridTemplateColumns = "1fr";
      refreshWidgetPreviewValues(t);
      return;
    }
    if (enabled.length <= 5) {
      wrap.style.gridTemplateColumns = "repeat(" + enabled.length + ", minmax(0, 1fr))";
    } else {
      wrap.style.gridTemplateColumns = "";
    }
    wrap.innerHTML = enabled.map((id) => {
      const v = buildWidgetView(id, t);
      const cls = "vbox" + (v.extraClass ? " " + v.extraClass : "");
      const valCls = "val" + (v.valClass ? " " + v.valClass : "");
      const valStyle = v.valStyle ? ' style="' + v.valStyle + '"' : "";
      const meterHtml = typeof v.meterPct === "number"
        ? '<div class="meter"><i style="width:' + v.meterPct.toFixed(1) + '%"></i></div>'
        : "";
      return '<div class="' + cls + '" data-vital="' + esc(id) + '">'
        + '<div class="lbl">' + esc(v.label) + "</div>"
        + '<div class="' + valCls + '"' + valStyle + ">" + v.valHtml + "</div>"
        + meterHtml
        + '<div class="sub">' + esc(v.subText) + "</div>"
        + "</div>";
    }).join("");
    refreshWidgetPreviewValues(t);
  }

  function renderNeedAttn() {
    const pendingQueue = state.queue.filter((q) => q.status === "pending").length;
    const quarantined = state.transfers.filter((t) => t.stage === "quarantined").length;
    const attn = $("#attn");
    const row = $("#vitals-row");
    const body = $("#attn-body");
    if (!attn || !row || !body) return;
    if (pendingQueue === 0 && quarantined === 0) {
      attn.hidden = true;
      row.classList.add("no-attn");
      body.innerHTML = "";
      return;
    }
    attn.hidden = false;
    row.classList.remove("no-attn");
    const lines = [];
    if (pendingQueue > 0) {
      lines.push('<div class="line"><a href="#tab=search" data-jump="search"><b>' + pendingQueue + "</b> Agent Queue</a><span>→</span></div>");
    }
    if (quarantined > 0) {
      lines.push('<div class="line"><a href="#tab=traffic&amp;sub=quarantine" data-jump="quarantine"><b>' + quarantined + "</b> Quarantined</a><span>→</span></div>");
    }
    body.innerHTML = lines.join("");
  }

  function transferPct(t) {
    if (!t.total_bytes || t.total_bytes <= 0) return t.stage === "seeding" ? 100 : 0;
    return Math.min(100, Math.round((Number(t.progress_bytes || 0) / Number(t.total_bytes)) * 100));
  }

  function renderDashboardTransfers(dlList, ulList) {
    const dls = dlList.filter((t) => t.stage !== "seeding" && t.stage !== "quarantined");
    const uls = ulList.filter((t) => t.stage === "seeding");
    $("#dash-dl-count").textContent = String(dls.length);
    $("#dash-ul-count").textContent = String(uls.length);

    $("#dash-dl-rows").innerHTML = dls.length
      ? dls.map((t) => {
          const pct = transferPct(t);
          return '<div class="trow" data-inspect-id="' + esc(t.variant_id) + '">'
            + '<div class="top"><span class="tag model">' + esc(t.stage) + '</span><span class="name">' + esc(t.variant_id) + "</span>" + vetBadge(t.vetting_status) + "</div>"
            + '<div class="barwrap"><div class="meter' + (t.vetting_status === "unvetted" ? " warn" : "") + '"><i style="width:' + pct + '%"></i></div><span class="pct">' + pct + "%</span></div>"
            + '<div class="meta"><span>' + esc(fmtBytes(t.progress_bytes)) + " / " + esc(fmtBytes(t.total_bytes)) + "</span><span>tier: " + esc(t.target_tier) + "</span><span>" + esc(fmtAge(t.updated_ts)) + "</span>"
            + '<button class="btn sm" type="button" data-inspect="' + esc(t.variant_id) + '">Inspect</button></div>'
            + "</div>";
        }).join("")
      : '<div class="empty-state">No active downloads for this filter.</div>';

    $("#dash-ul-rows").innerHTML = uls.length
      ? uls.map((t) => {
          return '<div class="trow" data-inspect-id="' + esc(t.variant_id) + '">'
            + '<div class="top"><span class="tag tool">seeding</span><span class="name">' + esc(t.variant_id) + "</span>" + vetBadge(t.vetting_status) + "</div>"
            + '<div class="meta"><span>↑ ' + esc(fmtBytes(t.uploaded_bytes_total)) + "</span><span>ratio " + Number(t.ratio || 0).toFixed(2) + "</span><span>" + esc(fmtAge(t.updated_ts)) + "</span>"
            + '<button class="btn sm" type="button" data-inspect="' + esc(t.variant_id) + '">Inspect</button></div>'
            + "</div>";
        }).join("")
      : '<div class="empty-state">No active uploads/seeding transfers for this filter.</div>';
  }

  /* Keep the Search Hub dropdown one constant width: size it to the longest hub
     label seen across every category, and never shrink it, so switching
     All / Models / Tools / Datasets never shifts the neighbouring Sort dropdown. */
  /* Measure the width a closed <select> needs to show its longest label without
     clipping. The labels are rendered in a hidden clone of the real <select>
     (width:auto), so the browser's own layout accounts for padding, borders,
     the chevron and font metrics on every platform. Extra buffer covers font
     metric differences (macOS vs Linux) and late-loading web fonts. */
  const SELECT_FIT_BUFFER_PX = 14;
  function measureSelectFitWidth(sel, labels) {
    const clone = sel.cloneNode(false);
    clone.removeAttribute("id");
    clone.removeAttribute("style");
    clone.setAttribute("aria-hidden", "true");
    clone.tabIndex = -1;
    clone.style.cssText = "position:absolute;visibility:hidden;left:-9999px;top:0;width:auto;min-width:0;max-width:none;pointer-events:none";
    Array.from(new Set(labels)).forEach((t) => { const o = document.createElement("option"); o.textContent = t; clone.appendChild(o); });
    (sel.parentNode || document.body).appendChild(clone);
    let w = 0;
    Array.from(clone.options).forEach((o, i) => { clone.selectedIndex = i; w = Math.max(w, clone.getBoundingClientRect().width); });
    clone.remove();
    return Math.ceil(w) + SELECT_FIT_BUFFER_PX;
  }
  function refitSelectWidthsOnFontsLoaded(fn) {
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(() => { try { fn(); } catch (_) {} }).catch(() => {});
    if (document.fonts && document.fonts.addEventListener) document.fonts.addEventListener("loadingdone", () => { try { fn(); } catch (_) {} });
  }

  const hubLabelsSeen = new Set(["Hub: All"]);
  let hubWidthPx = 0;
  function stabilizeHubWidth(sel) {
    const want = measureSelectFitWidth(sel, Array.from(hubLabelsSeen));
    if (want > hubWidthPx) hubWidthPx = want;
    sel.style.width = hubWidthPx + "px";
    sel.style.maxWidth = "100%";
  }

  const HUB_LABELS = {
    openface: "OpenFace",
    bitface: "Bit Face",
    nostrface: "NostrFace",
    pirateface: "Pirate Face",
    swarmfinder: "Swarm Finder",
    huggingface: "Hugging Face",
    modelscope: "ModelScope",
    github: "GitHub",
    github_tools: "GitHub",
    github_releases: "GitHub Releases"
  };

  function hubLabel(h) {
    return Object.prototype.hasOwnProperty.call(HUB_LABELS, h) ? HUB_LABELS[h] : String(h || "");
  }

  function itemHubs(it) {
    const out = [];
    if (it && it.source_adapter) out.push(it.source_adapter);
    parseJsonArr(it && it.badges_json).forEach((b) => {
      if (typeof b === "string" && b.startsWith("hub:")) {
        const h = b.slice(4);
        if (h && !out.includes(h)) out.push(h);
      }
    });
    return out;
  }

  function isHubBadge(b) {
    return typeof b === "string" && b.startsWith("hub:");
  }

  function sourceLinksHtml(it, variants) {
    const links = [];
    const seen = new Set();
    const add = (label, raw) => {
      let url;
      try { url = new URL(String(raw || "")); } catch (_) { return; }
      if (url.protocol !== "https:") return;
      if (!["pirateface.co", "api.pirateface.co", "modelscope.cn", "www.modelscope.cn"].includes(url.hostname)) return;
      if (seen.has(url.href)) return;
      seen.add(url.href);
      links.push('<a class="source-link" href="' + esc(url.href) + '" target="_blank" rel="noopener noreferrer">' + esc(label) + "</a>");
    };
    variants.forEach((v) => {
      let trust = {};
      try { trust = JSON.parse(v.trust_json || "{}") || {}; } catch (_) { trust = {}; }
      const pages = trust.source_pages || {};
      Object.keys(pages).forEach((h) => add("Open on " + hubLabel(h), pages[h]));
      if (trust.pirateface_torrent_url) add("Pirate Face .torrent", trust.pirateface_torrent_url);
    });
    return links.join(" ");
  }

  function updateHubDropdown() {
    const sel = $("#filter-hub");
    if (!sel) return;
    const prev = sel.value || "all";
    const hubs = Array.from(new Set(state.drops.flatMap((d) => itemHubs(d)))).sort();
    sel.innerHTML = '<option value="all">Hub: All</option>' + hubs.map((h) => '<option value="' + esc(h) + '">Hub: ' + esc(hubLabel(h)) + "</option>").join("");
    sel.value = hubs.includes(prev) ? prev : "all";
    Array.from(sel.options).forEach((o) => hubLabelsSeen.add(o.textContent));
    stabilizeHubWidth(sel);
  }

  function searchQueryValue() {
    const el = $("#search-input");
    return el ? el.value.trim() : "";
  }

  function searchIsIdle() {
    return !state.searchStarted && !searchQueryValue();
  }

  function startSearch() {
    state.searchStarted = true;
  }

  /* Debounce timer for the Search input (shared so clearing can cancel it). */
  let searchTimer = null;

  /* Clearing the Search bar returns the Search tab to its clean initial
     empty state: cancel the pending debounce, abort any in-flight search,
     bump the request sequence so a stale response can never repopulate
     results, drop the spinner, and show the idle prompt again. */
  function clearSearchToIdle() {
    clearTimeout(searchTimer);
    searchTimer = null;
    if (dropsAbort) {
      try { dropsAbort.abort(); } catch (_) {}
      dropsAbort = null;
    }
    dropsSeq += 1;
    state.searchStarted = false;
    state.drops = [];
    state.searchLimit = 100;
    setSearchLiveBusy(false);
    updateHubDropdown();
    renderSearchIdlePrompt();
  }

  function renderSearchIdlePrompt() {
    const wrap = $("#search-results");
    const count = $("#search-count");
    if (count) count.textContent = "\u2014";
    if (!wrap) return;
    wrap.innerHTML = '<div class="empty-state search-idle" id="search-idle-prompt">'
      + '<p class="search-idle-title">Start a search</p>'
      + '<p class="search-idle-hint">Type a model, tool, dataset, org, or infohash above, or pick a category, hub, sort, or filter to browse the catalog.</p>'
      + "</div>";
  }

  function renderSearchResults() {
    if (searchIsIdle()) {
      renderSearchIdlePrompt();
      return;
    }
    const rigVram = Number((state.settings && state.settings.config && state.settings.config.rig_vram_gb) || 16);
    let list = state.drops.slice();
    if (state.searchFits) {
      list = list.filter((it) => Number(it.min_vram_gb || 0) <= rigVram);
    }
    if (state.searchEndangered) {
      list = list.filter((it) => {
        const badges = parseJsonArr(it.badges_json);
        return badges.some((b) => String(b).toLowerCase().includes("endangered"));
      });
    }
    if (state.searchHub !== "all") {
      list = list.filter((it) => itemHubs(it).includes(state.searchHub));
    }
    if (state.searchSort === "trending") {
      list.sort((a, b) => (Number(b.trending_score || 0) - Number(a.trending_score || 0))
        || ((Number(b.hf_likes || 0) + Number(b.likes || 0)) - (Number(a.hf_likes || 0) + Number(a.likes || 0)))
        || (Number(b.seeders || 0) - Number(a.seeders || 0)));
    } else if (state.searchSort === "likes") {
      list.sort((a, b) => ((Number(b.hf_likes || 0) + Number(b.likes || 0)) - (Number(a.hf_likes || 0) + Number(a.likes || 0)))
        || (Number(b.trending_score || 0) - Number(a.trending_score || 0)));
    } else if (state.searchSort === "seeders") {
      list.sort((a, b) => (Number(b.seeders || 0) - Number(a.seeders || 0))
        || (Number(b.trending_score || 0) - Number(a.trending_score || 0)));
    } else if (state.searchSort === "recent") {
      list.sort((a, b) => String(b.release_ts || "").localeCompare(String(a.release_ts || "")));
    } else if (state.searchSort === "vram") {
      list.sort((a, b) => Number(a.min_vram_gb || 0) - Number(b.min_vram_gb || 0));
    } else if (state.searchSort === "name") {
      list.sort((a, b) => String(a.name || "").localeCompare(String(b.name || "")));
    }

    const total = list.length;
    const limit = Math.max(100, Number(state.searchLimit || 100));
    const shown = list.slice(0, limit);
    $("#search-count").textContent = total > shown.length
      ? total.toLocaleString() + " items · showing " + shown.length.toLocaleString()
      : total.toLocaleString() + " items";
    const wrap = $("#search-results");
    if (!total) {
      wrap.innerHTML = '<div class="empty-state">No catalog matches for current search and vetting filter.</div>';
      return;
    }

    const rowsHtml = shown.map((it) => {
      const badges = parseJsonArr(it.badges_json);
      const fits = Number(it.min_vram_gb || 0) <= rigVram;
      const termsGated = badges.some((b) => String(b).toLowerCase().includes("terms"));
      const totalLikes = Number(it.hf_likes || 0) + Number(it.likes || 0);
      const trendScore = Math.round(Number(it.trending_score || 0));
      const seeders = Number(it.seeders || 0);
      const matchHint = it.match_reason
        ? '<div class="match-hint">◆ ' + esc(it.match_reason) + "</div>"
        : "";
      return '<article class="rrow" data-item-id="' + esc(it.id) + '">'
        + "<div>"
        + '<div class="title">' + kindTag(it.item_type)
        + '<span class="name">' + esc(it.repo_id || (it.org + "/" + it.name)) + "</span>"
        + '<span class="mono muted" style="font-size:var(--omog-fs-xs)">' + ((it.family || it.category) && !itemHubs(it).includes(it.family || it.category) ? esc(it.family || it.category) + " · " : "") + '<span class="source-badges">' + itemHubs(it).map((h) => '<span class="source-badge" data-source="' + esc(h) + '">' + esc(hubLabel(h)) + "</span>").join("") + "</span>" + " · " + esc(fmtAge(it.release_ts)) + "</span>"
        + vetBadge(it.vetting_status)
        + "</div>"
        + (it.summary ? '<div class="mono muted" style="font-size:var(--omog-fs-xs);margin-top:3px">' + esc(it.summary.slice(0, 160)) + "</div>" : "")
        + matchHint
        + '<div class="badges">'
        + (it.min_vram_gb > 0 ? '<span class="pill ' + (fits ? "ok" : "warn") + '">' + (fits ? "■ fits " + rigVram + " GB" : "□ needs " + it.min_vram_gb + " GB") + "</span>" : "")
        + (trendScore > 0 ? '<span class="pill ok">▲ trend ' + trendScore.toLocaleString() + "</span>" : "")
        + (totalLikes > 0 ? '<span class="pill plain">♥ ' + totalLikes.toLocaleString() + "</span>" : "")
        + (seeders > 0 ? '<span class="pill plain">↑ ' + seeders.toLocaleString() + " seeds</span>" : "")
        + '<span class="pill indexer">□ ' + esc(it.trust_source || "unverified") + "</span>"
        + (termsGated ? '<span class="pill warn">□ terms gated</span>' : "")
        + searchBadgePills(badges)
        + "</div>"
        + "</div>"
        + '<div class="acts">'
        + '<button class="btn sm" type="button" data-inspect="' + esc(it.id) + '">Inspect</button>'
        + '<button class="btn sm primary" type="button" data-pull-item="' + esc(it.id) + '"' + (termsGated ? ' disabled title="Terms-gated: inspect and accept terms first"' : "") + ">Pull</button>"
        + "</div>"
        + "</article>";
    }).join("");

    const remaining = total - shown.length;
    const moreHtml = remaining > 0
      ? '<div style="padding:12px 16px;display:flex;justify-content:center"><button class="btn sm" type="button" data-search-more="1">Show more (' + remaining.toLocaleString() + ' remaining)</button></div>'
      : "";
    wrap.innerHTML = rowsHtml + moreHtml;
  }

  function yoloModeOn() {
    if (!state.settings) return false;
    if (typeof state.settings.agent_queue_auto_approve === "boolean") return state.settings.agent_queue_auto_approve;
    return !!(state.settings.config && state.settings.config.agent_queue_auto_approve);
  }

  function renderYoloMode() {
    const on = yoloModeOn();
    ["#queue-yolo-toggle", "#settings-yolo-toggle"].forEach((sel) => {
      const el = $(sel);
      if (el && el.checked !== on) el.checked = on;
    });
    const pill = $("#queue-yolo-pill");
    if (pill) pill.hidden = !on;
    const sp = $("#settings-yolo-pill");
    if (sp) {
      sp.className = "pill " + (on ? "warn" : "plain");
      sp.textContent = on ? "■ YOLO ON" : "□ OFF";
    }
  }

  async function setYoloMode(on) {
    try {
      const res = await api("/v1/agent-queue/auto-approve", { method: "POST", body: JSON.stringify({ enabled: !!on }) });
      if (!state.settings) state.settings = {};
      state.settings.agent_queue_auto_approve = !!(res && res.agent_queue_auto_approve);
      if (state.settings.config) state.settings.config.agent_queue_auto_approve = state.settings.agent_queue_auto_approve;
      renderYoloMode();
      toast(state.settings.agent_queue_auto_approve
        ? "YOLO Mode ON: new agent downloads auto-approve (Vetting Gate still runs)"
        : "YOLO Mode OFF: agent downloads wait for manual approval");
      await loadQueue();
    } catch (err) {
      renderYoloMode();
      toast("Could not change YOLO Mode: " + err.message);
    }
  }

  function renderQueue() {
    renderYoloMode();
    const pending = state.queue.filter((q) => q.status === "pending");
    $("#queue-badge").textContent = String(pending.length);
    const wrap = $("#queue-list");
    if (!state.queue.length) {
      wrap.innerHTML = '<div class="empty-state">No agent pull requests.</div>';
      return;
    }
    wrap.innerHTML = state.queue.map((q) => {
      const isPending = q.status === "pending";
      const approveDisabled = !isPending || !!q.terms_gated;
      return '<div class="qcard' + (isPending ? "" : " done") + '" data-req-id="' + esc(q.req_id) + '">'
        + '<div class="qhead"><span class="mono" style="font-weight:600">' + esc(q.agent_id) + '</span><span class="mono muted">' + esc(fmtAge(q.created_ts)) + "</span></div>"
        + '<div class="name">' + esc(q.variant_id) + "</div>"
        + (q.reason ? '<div class="reason">' + esc(q.reason) + "</div>" : "")
        + '<div class="badges">'
        + '<span class="pill ' + (q.fits_rig ? "ok" : "warn") + '">' + (q.fits_rig ? "■ fits rig" : "□ exceeds VRAM") + "</span>"
        + '<span class="pill plain">' + esc(q.peer_health) + "</span>"
        + (q.terms_gated ? '<span class="pill warn">□ terms gated</span>' : "")
        + (q.has_pickle ? '<span class="pill danger">■ pickle</span>' : "")
        + (q.auto_approved ? '<span class="pill warn" title="' + esc(q.decision_note || "Auto-approved by YOLO Mode") + '">■ YOLO auto-approved</span>' : "")
        + "</div>"
        + (q.status === "pending" && q.decision_note ? '<div class="reason muted">' + esc(q.decision_note) + "</div>" : "")
        + (q.terms_gated ? '<div class="terms-note">▣ Approve locked until terms are accepted on the source site. <button class="btn sm" type="button" data-terms-inspect="' + esc(q.variant_id) + '">Open source page to accept terms</button></div>' : "")
        + '<div class="acts">'
        + (isPending
          ? '<button class="btn sm primary" type="button" data-queue-act="approve" data-req="' + esc(q.req_id) + '"' + (approveDisabled ? ' disabled title="Terms-gated items cannot be approved directly"' : "") + '>Approve</button>'
            + '<button class="btn sm danger" type="button" data-queue-act="reject" data-req="' + esc(q.req_id) + '">Reject</button>'
          : '<span class="pill ' + (q.status === "rejected" ? "danger" : "ok") + '">■ ' + esc(q.status) + "</span>")
        + "</div>"
        + "</div>";
    }).join("");
  }


  function transferEndangered(t) {
    const vid = String(t.variant_id || "").toLowerCase();
    return state.drops.some((d) => {
      const badges = parseJsonArr(d.badges_json);
      if (!badges.some((b) => String(b).toLowerCase().includes("endangered"))) return false;
      const keys = [d.id, d.repo_id, d.slug, d.name].map((k) => String(k || "").toLowerCase()).filter((k) => k.length >= 3);
      return keys.some((k) => vid.includes(k) || vid.includes(k.replace(/^(model|tool|dataset):/, "")));
    });
  }

  const libSelectWidths = {};
  function stabilizeLibrarySelectWidths() {
    const rows = state.library || [];
    const specs = [
      ["#library-filter-org", "Org", rows.map(libOrg)],
      ["#library-filter-format", "Format", rows.map(libFormat)],
      ["#library-filter-ready", "Ready for", rows.flatMap((e) => parseJsonArr(e.ready_for_json).map(String))],
      ["#library-filter-category", "Category", rows.map((e) => String(e.category || ""))],
    ];
    for (const [q, label, values] of specs) {
      const sel = $(q);
      if (!sel) continue;
      const labels = [label + ": All"].concat(Array.from(new Set(values.filter(Boolean))).map((v) => label + ": " + v));
      const want = measureSelectFitWidth(sel, labels);
      if (want > (libSelectWidths[q] || 0)) libSelectWidths[q] = want;
      sel.style.width = libSelectWidths[q] + "px";
      sel.style.maxWidth = "100%";
    }
  }

  /* Static filter dropdowns (Search sort, Traffic filters/sort, Library sort) use
     native sizing, which leaves only ~0-1px spare beside the longest label, so
     platform font differences (macOS vs Linux) can clip it. Size each to the
     browser-measured width of its longest option plus the same buffer, never
     below its native width, and never above 100% of its container. */
  const STATIC_FIT_SELECTS = ["#filter-sort", "#traffic-filter-status", "#traffic-filter-source", "#traffic-filter-size", "#traffic-filter-stage", "#traffic-sort", "#library-sort"];
  function fitStaticFilterSelects() {
    STATIC_FIT_SELECTS.forEach((q) => {
      const sel = $(q);
      if (!sel || !sel.options.length || !sel.getClientRects().length) return;
      const labels = Array.from(sel.options).map((o) => o.textContent);
      sel.style.width = "";
      const native = Math.ceil(sel.getBoundingClientRect().width);
      const want = Math.max(native, measureSelectFitWidth(sel, labels));
      sel.style.width = want + "px";
      sel.style.maxWidth = "100%";
    });
  }

  /* Re-fit the stabilized dropdowns once web fonts finish loading. */
  refitSelectWidthsOnFontsLoaded(() => {
    const hub = $("#filter-hub");
    if (hub && hubWidthPx) { hubWidthPx = 0; stabilizeHubWidth(hub); }
    if (Object.keys(libSelectWidths).length) {
      Object.keys(libSelectWidths).forEach((k) => { libSelectWidths[k] = 0; });
      stabilizeLibrarySelectWidths();
    }
    fitStaticFilterSelects();
  });
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", () => fitStaticFilterSelects());
  else fitStaticFilterSelects();
  window.addEventListener("load", () => fitStaticFilterSelects());
  /* Selects on hidden tabs/sections can't be measured, and theme swaps (e.g.
     High-Contrast larger type) change font metrics: re-fit whenever either changes. */
  const refitAllSelectWidths = () => {
    fitStaticFilterSelects();
    const hub = $("#filter-hub");
    if (hub && hubWidthPx && hub.getClientRects().length) { hubWidthPx = 0; stabilizeHubWidth(hub); }
    if (Object.keys(libSelectWidths).length) {
      const lib = $("#library-filter-org");
      if (lib && lib.getClientRects().length) {
        Object.keys(libSelectWidths).forEach((k) => { libSelectWidths[k] = 0; });
        stabilizeLibrarySelectWidths();
      }
    }
  };
  let refitQueued = false;
  const queueSelectRefit = () => {
    if (refitQueued) return;
    refitQueued = true;
    requestAnimationFrame(() => { refitQueued = false; try { refitAllSelectWidths(); } catch (_) {} });
  };
  new MutationObserver(queueSelectRefit).observe(document.body, { attributes: true, subtree: true, attributeFilter: ["hidden", "data-tab", "class"] });
  new MutationObserver(queueSelectRefit).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-mode", "style"] });
  const themeLink = $("#omog-theme-css");
  if (themeLink) themeLink.addEventListener("load", queueSelectRefit);
  window.addEventListener("resize", queueSelectRefit);

  function fillSelect(sel, label, values, current) {
    if (!sel) return;
    const uniq = Array.from(new Set(values.filter(Boolean))).sort();
    sel.innerHTML = '<option value="all">' + label + ': All</option>' + uniq.map((v) => '<option value="' + esc(v) + '">' + esc(label) + ': ' + esc(v) + "</option>").join("");
    sel.value = uniq.includes(current) ? current : "all";
  }

  function updateTrafficSourceOptions(transfers) {
    const sel = $("#traffic-filter-source");
    if (!sel) return;
    fillSelect(sel, "Source", transfers.map((t) => String(t.target_tier || "")), state.trafficSource);
    state.trafficSource = sel.value;
  }

  function libOrg(e) {
    const parts = String(e.dest_path || "").split("/").filter(Boolean);
    if (parts.length >= 2) return parts[parts.length - 2];
    const id = String(e.id || "");
    const m = id.replace(/^(model|tool|dataset):/, "");
    return m.includes("/") ? m.split("/")[0] : "";
  }

  function libFormat(e) {
    const path = String(e.dest_path || "").toLowerCase();
    const m = path.match(/\.([a-z0-9]+)$/);
    if (m) return m[1];
    const h = String(e.header_check || "").toLowerCase();
    if (h.includes("gguf")) return "gguf";
    if (h.includes("safetensors")) return "safetensors";
    return String(e.category || "");
  }

  /* Derive a clean, human-readable display title from raw folder/file slugs while
     preserving version numbers, parameter counts (e.g. 74B-A9B), quant tags, and shards. */
  function humanizeLibraryEntry(e) {
    const rawPath = String((e && e.dest_path) || "");
    const rawId = String((e && e.id) || "");
    const norm = rawPath.replace(/\\/g, "/");
    let rel = norm
      .replace(/^\/mnt\/[^/]+\/(?:Models|Datasets|Tools|Weights)\//i, "")
      .replace(/^.*\/(?:Models|Datasets|Tools|Weights)\//i, "");
    if (!rel || rel === norm) {
      rel = rawId.replace(/^local:(?:model|tool|dataset):/i, "");
    }
    const parts = rel.split("/").filter(Boolean);
    const rawName = parts.length ? parts[parts.length - 1] : (rawId || "Untitled");

    let format = "";
    const extMatch = rawName.match(/\.(gguf|safetensors|pth|pt|bin|onnx|ckpt|tar\.gz|zip)$/i);
    if (extMatch) format = extMatch[1].toUpperCase();

    let org = "";
    let repoSlug = "";
    let repoIdx = -1;
    for (let i = 0; i < parts.length; i++) {
      const seg = parts[i];
      if (/^(?:models|datasets)--.+--.+$/i.test(seg)) {
        const m = seg.match(/^(?:models|datasets)--([^/]+?)--(.+)$/i);
        if (m) { org = m[1]; repoSlug = m[2]; repoIdx = i; }
      } else if (seg.includes("__")) {
        const idx = seg.indexOf("__");
        org = seg.slice(0, idx);
        repoSlug = seg.slice(idx + 2);
        repoIdx = i;
      }
    }
    if (!org && parts.length >= 3) {
      org = parts[parts.length - 2];
    }

    const QUANT_ONLY_RE = /^((?:IQ|Q)[0-9](?:_[A-Z0-9]+)*|(?:BF|FP|F)(?:16|32|8)(?:_E\d+M\d+)?|INT[48]|MXFP4|NVFP4|AWQ|GPTQ|EXL2)$/i;
    const ACRONYM_MAP = {
      ltx: "LTX", vae: "VAE", tts: "TTS", asr: "ASR", ocr: "OCR", vl: "VL",
      lora: "LoRA", clip: "CLIP", xl: "XL", xxl: "XXL", sdxl: "SDXL", flux: "FLUX",
      glm: "GLM", llm: "LLM", ai: "AI", t5: "T5", umt5: "UMT5", xlm: "XLM",
      vit: "ViT", gpt: "GPT", gguf: "GGUF", qat: "QAT", swe: "SWE", enc: "Encoder",
    };

    function smartCaseIfLower(text) {
      if (!text || text !== text.toLowerCase()) return text;
      return text.split(" ").map((w) => {
        const low = w.toLowerCase();
        if (ACRONYM_MAP[low]) return ACRONYM_MAP[low];
        if (/^(?:v\d|r\d|\d)/.test(w)) return w;
        return w.charAt(0).toUpperCase() + w.slice(1);
      }).join(" ");
    }

    function cleanSlug(s) {
      let t = String(s || "").trim();
      t = t.replace(/\.(gguf|safetensors|pth|pt|bin|onnx|ckpt|tar\.gz|zip)$/i, "");
      let shard = "";
      t = t.replace(/[-_.]?0*(\d+)-of-0*(\d+)$/i, (_, a, b) => {
        shard = Number(a) + "/" + Number(b);
        return "";
      });
      let isMmproj = false;
      if (/^mmproj[-_]/i.test(t)) {
        isMmproj = true;
        t = t.replace(/^mmproj[-_]/i, "");
      }
      if (QUANT_ONLY_RE.test(t)) {
        return { text: "", quant: t.toUpperCase(), shard, isMmproj };
      }
      let quant = "";
      const qMatch = t.match(/[-_.]((?:IQ|Q)[0-9](?:_[A-Z0-9]+)*|(?:BF|FP|F)(?:16|32|8)(?:_E\d+M\d+)?|INT[48]|MXFP4|NVFP4|AWQ|GPTQ|EXL2)$/i);
      if (qMatch) {
        quant = qMatch[1].toUpperCase();
        t = t.slice(0, t.length - qMatch[0].length);
      }
      t = t.replace(/[-_ ]gguf$/i, "");
      const tokens = [];
      const protect = (re, fn) => {
        t = t.replace(re, (m) => {
          const val = fn ? fn(m) : m;
          const key = "\uE000" + tokens.length + "\uE001";
          tokens.push(val);
          return key;
        });
      };
      protect(/\b\d+(?:\.\d+)?[BM]-A\d+(?:\.\d+)?[BM]\b/gi, (m) => m.toUpperCase());
      t = t.replace(/[_-]+/g, " ").replace(/\s+/g, " ").trim();
      t = t.replace(/\uE000(\d+)\uE001/g, (_, idx) => tokens[Number(idx)]);
      t = t.replace(/\b(\d+(?:\.\d+)?)([bm])\b/g, (_, n, u) => n + u.toUpperCase());
      t = smartCaseIfLower(t);
      t = t.replace(/\bic lora\b/gi, "IC-LoRA").replace(/\blora\b/gi, "LoRA");
      return { text: t, quant, shard, isMmproj };
    }

    let title = "";
    let quant = "";
    let shard = "";

    if (repoIdx >= 0 && repoIdx === parts.length - 1) {
      const c = cleanSlug(repoSlug);
      title = c.text;
      quant = c.quant;
      shard = c.shard;
    } else if (repoIdx >= 0 && repoIdx < parts.length - 1) {
      const subParts = parts.slice(repoIdx + 1);
      const leaf = subParts[subParts.length - 1];
      const repoClean = cleanSlug(repoSlug);
      const leafClean = cleanSlug(leaf);
      quant = leafClean.quant || repoClean.quant;
      shard = leafClean.shard;

      const isGenericLeaf = !leafClean.text
        || /^(?:diffusion models|vae|clip vision|text encoders|loras|checkpoints|background removal|codec|feat\d+|model|weights|config|tokenizer|split files|unet|controlnet|upscale models|encoder|decoder)$/i.test(leafClean.text)
        || leafClean.text.length < 10;

      if (leafClean.isMmproj) {
        title = (repoClean.text || leafClean.text) + " — mmproj";
      } else if (!leafClean.text && quant) {
        title = repoClean.text || rawName;
      } else if (isGenericLeaf) {
        const repoEnd = repoClean.text.toLowerCase();
        const leafLow = leafClean.text.toLowerCase();
        title = (leafLow && repoEnd.endsWith(leafLow)) ? repoClean.text : (repoClean.text + " — " + leafClean.text);
      } else {
        const repoLow = repoClean.text.toLowerCase();
        const leafLow = leafClean.text.toLowerCase();
        if (leafLow === repoLow) {
          title = repoClean.text;
        } else if (leafLow.startsWith(repoLow + " ")) {
          title = repoClean.text + leafClean.text.slice(repoClean.text.length);
        } else if (repoClean.text && !leafLow.includes(repoLow.split(" ")[0])) {
          title = repoClean.text + " — " + leafClean.text;
        } else {
          title = leafClean.text;
        }
      }
    } else {
      const c = cleanSlug(rawName);
      title = c.text;
      quant = c.quant;
      shard = c.shard;
      if (c.isMmproj) title += " — mmproj";
    }

    const suffixParts = [];
    if (quant) suffixParts.push(quant);
    if (shard) suffixParts.push("part " + shard);
    const fullTitle = suffixParts.length ? (title || rawName) + " (" + suffixParts.join(" · ") + ")" : (title || rawName);

    return { title: fullTitle, org, quant, shard, format, rawName, relPath: rel };
  }

  function copyText(text, label) {
    const done = () => { toast("Copied " + label + ": " + text); setFootStatus("Copied " + label); };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(done).catch(() => fallbackCopy(text, done));
    } else {
      fallbackCopy(text, done);
    }
  }

  function fallbackCopy(text, done) {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand("copy"); done(); } catch (_) { toast("Copy failed · path: " + text); }
    document.body.removeChild(ta);
  }

  function inferTransferKind(t) {
    const id = String(t.variant_id || "").toLowerCase();
    if (id.startsWith("tool:")) return "tools";
    if (id.startsWith("dataset:")) return "datasets";
    return "models";
  }

  function renderTraffic(filteredTransfers, allTransfers) {
    const quarantined = allTransfers.filter((t) => t.stage === "quarantined");
    $("#traffic-quarantine-badge").textContent = String(quarantined.length);
    $("#quarantine-panel-badge").textContent = String(quarantined.length);

    const sub = state.trafficSub;
    $$("#traffic-subtabs .subtab").forEach((b) => {
      b.setAttribute("aria-selected", String(b.dataset.sub === sub));
    });
    const isAlt = sub === "quarantine" || sub === "giveback";
    $("#traffic-filters").hidden = isAlt;
    $("#traffic-grid").hidden = isAlt;
    $("#traffic-quarantine").hidden = sub !== "quarantine";
    $("#traffic-giveback").hidden = sub !== "giveback";

    updateTrafficSourceOptions(allTransfers);

    if (sub === "quarantine") {
      const qWrap = $("#quarantine-list");
      qWrap.innerHTML = quarantined.length
        ? quarantined.map((t) => {
            const rep = t.quarantine_report || {};
            const reasons = Array.isArray(rep.reasons) ? rep.reasons.join("; ") : (rep.summary || "Failed integrity/safety gate");
            return '<div class="xrow">'
              + '<div class="top"><span class="tag" style="color:var(--omog-danger)">Quarantined</span><span class="name">' + esc(t.variant_id) + '</span></div>'
              + '<div class="meta"><span>' + esc(reasons) + '</span><span class="acts"><button class="btn sm" type="button" data-review-quarantine="' + esc(t.id) + '" data-variant="' + esc(t.variant_id) + '">Review</button> <button class="btn sm danger" type="button" data-del-quarantine="' + esc(t.id) + '">Delete</button></span></div>'
              + "</div>";
          }).join("")
        : '<div class="empty-state">No quarantined transfers. All verified items passed the vetting gate.</div>';
      return;
    }

    if (sub === "giveback") {
      const gbOn = state.settings ? !!state.settings.give_back_enabled : false;
      const cfg = (state.settings && state.settings.config) || {};
      $("#giveback-panel-body").innerHTML = '<p style="margin-top:0">Give-Back Seeding is currently <strong>' + (gbOn ? "ON" : "OFF (opt-in)") + "</strong>. "
        + "When enabled, Omog helps seed endangered vetted swarms (&lt; " + (cfg.give_back_rare_threshold || 5) + " seeds) up to ratio " + (cfg.give_back_max_ratio || 3.0) + " and " + (cfg.give_back_disk_cap_gb || 500) + " GB disk cap.</p>"
        + '<div style="display:flex;gap:8px;flex-wrap:wrap">'
        + '<button class="btn primary" type="button" id="btn-gb-toggle-traffic">' + (gbOn ? "Disable Give-Back" : "Enable Give-Back") + "</button>"
        + '<button class="btn" type="button" id="btn-gb-open-settings">Configure Caps in Settings</button>'
        + "</div>";
      return;
    }

    const byKind = filteredTransfers.filter((t) => t.stage !== "quarantined" && inferTransferKind(t) === sub);
    let byStage = state.trafficStage === "all" ? byKind : byKind.filter((t) => t.stage === state.trafficStage);
    byStage = byStage.filter((t) => {
      if (state.trafficStatus === "active" && !(Number(t.progress_bytes || 0) < Number(t.total_bytes || 0) || t.stage === "seeding")) return false;
      if (state.trafficStatus === "complete" && !(t.stage !== "seeding" && t.total_bytes > 0 && t.progress_bytes >= t.total_bytes)) return false;
      if (state.trafficStatus === "vetting" && t.stage !== "vetting") return false;
      if (state.trafficSource !== "all" && String(t.target_tier || "") !== state.trafficSource) return false;
      const gb = Number(t.total_bytes || 0) / (1024 * 1024 * 1024);
      if (state.trafficSize === "small" && !(gb < 5)) return false;
      if (state.trafficSize === "medium" && !(gb >= 5 && gb <= 20)) return false;
      if (state.trafficSize === "large" && !(gb > 20)) return false;
      if (state.trafficEndangered && !transferEndangered(t)) return false;
      return true;
    });
    const sorter = (a, b) => {
      if (state.trafficSort === "size") return Number(b.total_bytes || 0) - Number(a.total_bytes || 0);
      if (state.trafficSort === "recent") return String(b.updated_ts || "").localeCompare(String(a.updated_ts || ""));
      if (state.trafficSort === "name") return String(a.variant_id || "").localeCompare(String(b.variant_id || ""));
      return transferPct(b) - transferPct(a);
    };
    byStage = byStage.slice().sort(sorter);
    const dls = byStage.filter((t) => t.stage !== "seeding");
    const uls = byStage.filter((t) => t.stage === "seeding");

    $("#traffic-dl-count").textContent = String(dls.length);
    $("#traffic-ul-count").textContent = String(uls.length);

    $("#traffic-dl-rows").innerHTML = dls.length
      ? dls.map((t) => {
          const pct = transferPct(t);
          const dlBps = Number(t.download_speed_bps || 0);
          const peers = Number(t.peers || 0);
          const speedText = dlBps > 0 ? "↓ " + fmtBytes(dlBps) + "/s" : "";
          const peerText = peers > 0 ? peers + " peer" + (peers === 1 ? "" : "s") : "";
          const isPaused = t.stage === "paused";
          const canPause = t.stage === "downloading" || t.stage === "verifying";
          const canCancel = t.stage === "downloading" || t.stage === "paused" || t.stage === "verifying" || t.stage === "error";
          return '<div class="xrow" data-transfer-id="' + esc(t.id) + '">'
            + '<div class="top">' + kindTag(sub) + '<span class="name">' + esc(t.variant_id) + '</span>' + vetBadge(t.vetting_status) + "</div>"
            + '<div class="bar"><div class="meter"><i style="width:' + pct + '%"></i></div><span class="pct">' + pct + "%</span></div>"
            + '<div class="meta"><span class="stage-pill">' + esc(t.stage) + "</span><span>" + esc(fmtBytes(t.progress_bytes)) + " / " + esc(fmtBytes(t.total_bytes)) + "</span>"
            + (speedText ? '<span class="mono">' + esc(speedText) + "</span>" : "")
            + (peerText ? '<span class="mono muted">' + esc(peerText) + "</span>" : "")
            + "<span>" + esc(fmtAge(t.updated_ts)) + "</span>"
            + '<span class="acts">'
            + (canPause ? '<button class="btn sm" type="button" data-tx-pause="' + esc(t.id) + '">Pause</button> ' : "")
            + (isPaused ? '<button class="btn sm" type="button" data-tx-resume="' + esc(t.id) + '">Resume</button> ' : "")
            + (canCancel ? '<button class="btn sm danger" type="button" data-tx-cancel="' + esc(t.id) + '">Cancel</button> ' : "")
            + '<button class="btn sm" type="button" data-inspect="' + esc(t.variant_id) + '">Inspect</button></span></div>'
            + (t.error_msg ? '<div class="mono" style="color:var(--omog-danger);font-size:var(--omog-fs-xs);margin-top:4px">' + esc(t.error_msg) + "</div>" : "")
            + "</div>";
        }).join("")
      : '<div class="empty-state">No ' + esc(sub) + " downloads for this filter.</div>";

    $("#traffic-ul-rows").innerHTML = uls.length
      ? uls.map((t) => {
          return '<div class="xrow">'
            + '<div class="top">' + kindTag(sub) + '<span class="name">' + esc(t.variant_id) + '</span>' + vetBadge(t.vetting_status) + "</div>"
            + '<div class="meta"><span class="stage-pill">seeding</span><span>↑ ' + esc(fmtBytes(t.uploaded_bytes_total)) + "</span><span>ratio " + Number(t.ratio || 0).toFixed(2) + "</span><span>" + esc(fmtAge(t.updated_ts)) + "</span>"
            + '<button class="btn sm" type="button" data-inspect="' + esc(t.variant_id) + '">Inspect</button></div>'
            + "</div>";
        }).join("")
      : '<div class="empty-state">No ' + esc(sub) + " uploads for this filter.</div>";
  }

  function renderGiveBackState(on) {
    $$(".gb-state").forEach((el) => {
      el.textContent = on ? "ON" : "OFF";
      el.classList.toggle("ok", !!on);
      el.classList.toggle("off", !on);
    });
    const sw = $("#sw-giveback");
    if (sw) {
      sw.setAttribute("aria-checked", String(!!on));
      $(".st", sw).textContent = on ? "ON" : "OFF";
    }
  }

  function renderLibrary() {
    const q = ($("#library-search") ? $("#library-search").value : "").trim().toLowerCase();
    const wantType = state.libSub === "tools" ? "tool" : (state.libSub === "datasets" ? "dataset" : "model");
    const cfg = (state.settings && state.settings.config) || {};
    $("#library-root").textContent = wantType === "tool"
      ? (cfg.tools_library_dir || "")
      : (wantType === "dataset" && cfg.separate_datasets_dir && cfg.datasets_library_dir)
        ? cfg.datasets_library_dir
        : (cfg.weights_library_dir || "");

    $$("#library-subtabs .subtab").forEach((b) => {
      b.setAttribute("aria-selected", String(b.dataset.sub === state.libSub));
    });

    const sectionRows = state.library.filter((e) => String(e.item_type || "model").toLowerCase() === wantType);
    // Size the Library dropdowns to the longest label across ALL sections so switching
    // Models / Tools / Datasets never changes their width or shifts neighbours.
    stabilizeLibrarySelectWidths();
    fillSelect($("#library-filter-org"), "Org", sectionRows.map(libOrg), state.libOrg);
    fillSelect($("#library-filter-format"), "Format", sectionRows.map(libFormat), state.libFormat);
    fillSelect($("#library-filter-ready"), "Ready for", sectionRows.flatMap((e) => parseJsonArr(e.ready_for_json).map(String)), state.libReady);
    fillSelect($("#library-filter-category"), "Category", sectionRows.map((e) => String(e.category || "")), state.libCategory);
    state.libOrg = $("#library-filter-org") ? $("#library-filter-org").value : "all";
    state.libFormat = $("#library-filter-format") ? $("#library-filter-format").value : "all";
    state.libReady = $("#library-filter-ready") ? $("#library-filter-ready").value : "all";
    state.libCategory = $("#library-filter-category") ? $("#library-filter-category").value : "all";

    let rows = sectionRows.filter((e) => {
      if (state.libOrg !== "all" && libOrg(e) !== state.libOrg) return false;
      if (state.libFormat !== "all" && libFormat(e) !== state.libFormat) return false;
      if (state.libReady !== "all" && !parseJsonArr(e.ready_for_json).map(String).includes(state.libReady)) return false;
      if (state.libCategory !== "all" && String(e.category || "") !== state.libCategory) return false;
      if (state.libSeedingOnly && !e.seeding_active) return false;
      return true;
    });
    const enriched = rows.map((e) => ({ e, h: humanizeLibraryEntry(e) }));
    enriched.sort((a, b) => {
      if (state.libSort === "recent") return String(b.e.added_ts || "").localeCompare(String(a.e.added_ts || ""));
      if (state.libSort === "org") return (a.h.org || libOrg(a.e)).localeCompare(b.h.org || libOrg(b.e)) || a.h.title.localeCompare(b.h.title);
      if (state.libSort === "category") return String(a.e.category || "").localeCompare(String(b.e.category || "")) || a.h.title.localeCompare(b.h.title);
      return a.h.title.localeCompare(b.h.title, undefined, { sensitivity: "base" });
    });
    const filtered = q
      ? enriched.filter(({ e, h }) => {
          const hay = [h.title, h.org, h.quant, h.format, h.rawName, h.relPath, e.id, e.category, e.dest_path, e.header_check, e.ready_for_json].join(" ").toLowerCase();
          return hay.includes(q);
        })
      : enriched;

    $("#library-count").textContent = filtered.length + " items";
    const listEl = $("#library-list");
    if (!listEl) return;
    if (!filtered.length) {
      listEl.innerHTML = '<div class="empty-state">No local ' + esc(state.libSub) + " items matching this filter.</div>";
      return;
    }

    listEl.innerHTML = filtered.map(({ e, h }) => {
      const ready = parseJsonArr(e.ready_for_json);
      const seeding = !!e.seeding_active;
      const quarantined = e.vetting_status === "quarantined" || e.vetting_status === "held";
      const sizeText = Number(e.size_bytes || 0) > 0 ? fmtBytes(e.size_bytes) : "";
      const fmtLabel = h.format || (libFormat(e) && libFormat(e) !== String(e.category || "").toLowerCase() ? libFormat(e).toUpperCase() : "");
      return '<article class="lib-card" role="listitem" data-lib-id="' + esc(e.id) + '">'
        + '<div class="lib-card-head">'
        + '<div class="lib-card-title-wrap">'
        + '<h3 class="lib-card-title">' + esc(h.title) + "</h3>"
        + (h.org ? '<span class="lib-card-org mono muted">' + esc(h.org) + "</span>" : "")
        + "</div>"
        + '<div class="lib-card-status">'
        + (seeding ? '<span class="pill ok">■ Seeding</span>' : "")
        + vetBadge(e.vetting_status)
        + "</div>"
        + "</div>"
        + '<div class="lib-card-meta">'
        + '<span class="pill plain">' + esc(e.category || e.item_type) + "</span>"
        + (sizeText ? '<span class="mono muted lib-card-size">' + esc(sizeText) + "</span>" : "")
        + (fmtLabel ? '<span class="pill plain">' + esc(fmtLabel) + "</span>" : "")
        + (h.quant ? '<span class="pill plain">' + esc(h.quant) + "</span>" : "")
        + (ready.length ? ready.map((r) => '<span class="pill plain">' + esc(r) + "</span>").join("") : "")
        + "</div>"
        + '<div class="lib-card-foot">'
        + '<div class="lib-card-path mono muted">' + esc(h.relPath || e.dest_path) + "</div>"
        + '<div class="lib-card-acts">'
        + '<button class="btn sm" type="button" data-copy-path="' + esc(e.dest_path) + '">Copy path</button>'
        + (e.magnet_uri ? '<button class="btn sm" type="button" data-copy-magnet="' + esc(e.magnet_uri) + '">Copy magnet</button>' : "")
        + '<button class="btn sm" type="button" data-lib-inspect="' + esc(e.id) + '">Inspect</button>'
        + '<button class="btn sm seedbtn' + (seeding ? " on" : "") + '" type="button" data-seed-id="' + esc(e.id) + '" data-seeding="' + (seeding ? "1" : "0") + '"' + (quarantined ? ' disabled data-tooltip="Quarantined items cannot be seeded" data-tooltip-pos="top" data-tooltip-align="right"' : "") + ">" + (seeding ? "Stop seeding" : "Seed") + "</button>"
        + "</div>"
        + "</div>"
        + "</article>";
    }).join("");
  }

  function renderNews() {
    const grid = $("#news-grid");
    if (!grid) return;
    updateNewsMarkAllState();
    if (!state.news.length) {
      grid.innerHTML = '<div class="empty-state" style="grid-column:1/-1">No news articles yet. Press <strong>Refresh feeds</strong> or <kbd>r</kbd> to poll configured RSS/Atom feeds.</div>';
      return;
    }
    // Re-rendering replaces the cards; keep the News modal's Esc return target pointing at the live card.
    const ret = state.modalReturn;
    const retNewsId = ret && ret.classList && ret.classList.contains("ncard") ? ret.dataset.newsId : null;
    const rf = state.newsReadFilter || "all";
    const shown = state.news.filter((item) => rf === "all" || (rf === "read" ? !!item.read_at : !item.read_at));
    if (!shown.length) {
      grid.innerHTML = '<div class="empty-state" style="grid-column:1/-1">' + (rf === "unread"
        ? "No unread stories match the current filters."
        : "No read stories match the current filters.") + "</div>";
      if (retNewsId && !document.contains(ret)) state.modalReturn = $('#news-read-filter .news-read-pill[aria-checked="true"]');
      return;
    }
    grid.innerHTML = shown.map((item) => {
      return '<article class="ncard' + (item.read_at ? " read" : "") + '" tabindex="0" role="button" data-news-id="' + esc(item.id) + '">'
        + '<div class="ntop">' + kindTag(item.kind) + '<span class="mono muted nsrc">' + esc(item.source) + '</span><span class="mono muted nage">' + esc(fmtAge(item.published_ts)) + "</span></div>"
        + "<h3>" + esc(item.title) + "</h3>"
        + "<p>" + esc((item.summary || "").slice(0, 180)) + "</p>"
        + '<div class="nfoot"><span class="nfoot-meta">' + (item.is_breaking ? '<span class="mono muted">■ breaking</span>' : "")
        + (item.read_at ? '<span class="news-read-tag">READ</span>' : "") + '</span><span class="act">Read →</span></div>'
        + "</article>";
    }).join("");
    if (retNewsId && !document.contains(ret)) {
      const fresh = grid.querySelector('.ncard[data-news-id="' + CSS.escape(retNewsId) + '"]');
      if (fresh) state.modalReturn = fresh;
    }
  }

  function renderTicker() {
    const items = state.tickerItems;
    const tk = $("#ticker");
    if (!tk || !items.length) return;
    const idx = ((state.tickIdx % items.length) + items.length) % items.length;
    state.tickIdx = idx;
    const it = items[idx];
    $("#tick-idx").textContent = "[" + (idx + 1) + "/" + items.length + "]";
    const cat = $("#tick-cat");
    cat.className = "tag " + (it.kind === "tools" ? "tool" : it.kind === "datasets" ? "dataset" : it.kind === "policy" ? "policy" : "model");
    cat.textContent = "[" + String(it.kind || "model").toUpperCase() + "]";
    $("#tick-text").textContent = it.title + (it.source ? " — " + it.source : "");
  }

  function startTicker() {
    clearInterval(state.tickTimer);
    state.tickTimer = setInterval(() => {
      if (!state.tickPaused && state.tickerItems.length > 1) {
        state.tickIdx = (state.tickIdx + 1) % state.tickerItems.length;
        renderTicker();
      }
    }, 6500);
  }

  let savedThemePick = "auto";
  let stagedThemePick = "auto";
  let savedTuiFollow = true;
  let stagedTuiFollow = true;

  function prettySlug(slug) {
    return String(slug || "").split(/[-_\s]+/).filter(Boolean).map((w) => w.charAt(0).toUpperCase() + w.slice(1)).join(" ");
  }

  function themeSwatches5(t) {
    const p = t && t.palette;
    if (p && p.background) {
      return [p.background, p.muted || p.dark_foreground || p.foreground, p.accent, p.green, p.yellow];
    }
    const sw = (t && t.swatch) || [];
    if (sw.length >= 5) return sw.slice(0, 5);
    if (sw.length === 4) return [sw[0], sw[1], sw[1], sw[2], sw[3]];
    return ["#1a1b26", "#414868", "#7aa2f7", "#9ece6a", "#e0af68"];
  }

  function themeSourceLabel(source) {
    if (source === "omarchy_builtin" || source === "omarchy_user" || source === "active_omarchy") return "Omarchy";
    if (source === "omog_user") return "User";
    return "built-in";
  }

  function modeTitle(mode) {
    if (mode === "light") return "Light";
    if (mode === "high-contrast") return "High-Contrast";
    return "Dark";
  }

  function fallbackDesc(id) {
    if (id === "dark") return "neutral dark";
    if (id === "light") return "warm paper";
    if (id === "high-contrast") return "WCAG AAA · larger type";
    return "built-in";
  }

  function isThemeDirty() {
    return stagedThemePick !== savedThemePick || stagedTuiFollow !== savedTuiFollow;
  }

  function setThemeStatus(text, kind) {
    const el = $("#status-theme");
    if (!el) return;
    el.textContent = text || "";
    el.className = "set-status" + (kind ? " " + kind : "");
  }

  function updateThemeDirtyUi() {
    const dirty = isThemeDirty();
    const resetBtn = $("#btn-reset-theme");
    if (resetBtn) resetBtn.hidden = !dirty;
    if (dirty) {
      setThemeStatus("Unsaved changes · Save to Apply", "warn");
    }
  }

  function applyPreviewPalette(pv, t) {
    if (!pv || !t) return;
    const mode = (t.mode || "dark").toLowerCase();
    const attr = mode === "high-contrast"
      ? "high-contrast"
      : (t.id === "light" || t.id === "dark" ? t.id : (t.id === "auto" ? "omarchy-tokyo-night" : t.id));
    pv.setAttribute("data-theme", attr);
    const p = t.palette;
    const vars = [
      ["--omarchy-background", p && p.background],
      ["--omarchy-dark-background", p && p.dark_background],
      ["--omarchy-darker-background", p && p.darker_background],
      ["--omarchy-lighter-background", p && p.lighter_background],
      ["--omarchy-foreground", p && p.foreground],
      ["--omarchy-dark-foreground", p && p.dark_foreground],
      ["--omarchy-light-foreground", p && p.light_foreground],
      ["--omarchy-bright-foreground", p && p.bright_foreground],
      ["--omarchy-accent", p && p.accent],
      ["--omarchy-selection", p && p.selection],
      ["--omarchy-muted", p && p.muted],
      ["--omarchy-red", p && p.red],
      ["--omarchy-yellow", p && p.yellow],
      ["--omarchy-orange", p && p.orange],
      ["--omarchy-green", p && p.green],
      ["--omarchy-cyan", p && p.cyan],
      ["--omarchy-blue", p && p.blue],
      ["--omarchy-magenta", p && p.magenta],
      ["--omarchy-brown", p && p.brown],
    ];
    vars.forEach(([k, v]) => {
      if (v) pv.style.setProperty(k, v);
      else pv.style.removeProperty(k);
    });
    pv.style.colorScheme = mode === "light" ? "light" : "dark";
  }

  function previewTheme(id) {
    const pv = $("#theme-preview");
    if (!pv || !state.themes) return;
    const all = state.themes.themes || [];
    const targetId = id || stagedThemePick || savedThemePick || "auto";
    const t = all.find((x) => x.id === targetId) || all.find((x) => x.id === stagedThemePick) || all[0];
    if (!t) return;
    applyPreviewPalette(pv, t);
    const nameEl = $("#tp-name");
    const modeEl = $("#tp-mode");
    if (nameEl) {
      if (t.id === "auto") {
        nameEl.textContent = t.follows
          ? prettySlug(t.follows) + " · following Omarchy"
          : "Dark · fallback (no Omarchy)";
      } else {
        nameEl.textContent = t.name;
      }
    }
    if (modeEl) {
      const m = modeTitle(t.mode);
      modeEl.textContent = t.source === "builtin" ? (m + " · built-in") : m;
    }
    $$('#settings-themes-body .theme-opt[data-theme-pick]').forEach((b) => {
      b.classList.toggle("is-previewing", b.dataset.themePick === t.id && t.id !== stagedThemePick);
    });
  }

  function syncThemeSelectionRadios() {
    $$('#settings-themes-body .theme-opt[data-theme-pick]').forEach((b) => {
      b.setAttribute("aria-checked", String(b.dataset.themePick === stagedThemePick));
    });
    $$('#settings-themes-body .tui-opt[data-tui-pick]').forEach((b) => {
      const on = (b.dataset.tuiPick === "omarchy") === stagedTuiFollow;
      b.setAttribute("aria-checked", String(on));
    });
  }

  function syncTuiThemeRadios() {
    const followOmarchy = !(state.settings && state.settings.config && state.settings.config.theme_follow_omarchy === false);
    const wasDirty = isThemeDirty();
    savedTuiFollow = followOmarchy;
    if (!wasDirty) stagedTuiFollow = followOmarchy;
    syncThemeSelectionRadios();
  }

  function resetStagedTheme(clearMsg) {
    stagedThemePick = savedThemePick;
    stagedTuiFollow = savedTuiFollow;
    syncThemeSelectionRadios();
    previewTheme(savedThemePick);
    const resetBtn = $("#btn-reset-theme");
    if (resetBtn) resetBtn.hidden = true;
    if (clearMsg) setThemeStatus("", "");
  }

  /* Theme type filter for Settings 01 (All / Dark / Light / HC). Uses the daemon's
     classification (GET /v1/themes "mode": dark | light | high-contrast, which already
     marks *-high-contrast Omarchy themes), falling back to the theme name. */
  let themeTypeFilter = "all";

  function themeTypeOf(t) {
    const mode = String((t && t.mode) || "").toLowerCase();
    const name = String((t && (t.id || t.name)) || "").toLowerCase();
    if (mode === "high-contrast" || mode === "hc" || /high[-_ ]?contrast/.test(name)) return "hc";
    if (mode === "light") return "light";
    return "dark";
  }

  function themeListItems() {
    return $$("#theme-scroll .titem").filter((el) => !el.hidden);
  }

  function setThemeRovingTabindex(active) {
    const items = themeListItems();
    if (!items.length) return;
    let target = active && items.includes(active) ? active : items.find((el) => el.getAttribute("aria-checked") === "true");
    if (!target) target = items[0];
    $$("#theme-scroll .titem").forEach((el) => el.setAttribute("tabindex", el === target ? "0" : "-1"));
  }

  function applyThemeTypeFilter(focusAfter) {
    const scroll = $("#theme-scroll");
    if (!scroll) return;
    const all = $$(".titem", scroll);
    let shown = 0;
    all.forEach((el) => {
      const match = themeTypeFilter === "all" || el.dataset.themeMode === themeTypeFilter;
      el.hidden = !match;
      if (match) shown++;
    });
    let empty = $("#theme-filter-empty", scroll);
    if (!shown && all.length) {
      if (!empty) {
        empty = document.createElement("div");
        empty.id = "theme-filter-empty";
        empty.className = "empty-state theme-filter-empty";
        scroll.appendChild(empty);
      }
      const label = { dark: "Dark", light: "Light", hc: "High-Contrast" }[themeTypeFilter] || "";
      empty.textContent = "No " + label + " Omarchy themes found. Choose All to see every theme.";
      empty.hidden = false;
    } else if (empty) {
      empty.hidden = true;
    }
    const pill = $("#theme-found-pill");
    if (pill) pill.textContent = shown + " found";
    $$("#theme-filter-row .theme-filter-pill").forEach((b) => {
      const on = b.dataset.themeFilter === themeTypeFilter;
      b.setAttribute("aria-checked", String(on));
      b.setAttribute("tabindex", on ? "0" : "-1");
    });
    setThemeRovingTabindex(null);
    if (focusAfter) {
      const b = $('#theme-filter-row .theme-filter-pill[data-theme-filter="' + themeTypeFilter + '"]');
      if (b) b.focus({ preventScroll: true });
    }
  }

  function focusFirstFallback() {
    const fb = $(".fallbacks .theme-opt");
    if (!fb) return false;
    fb.focus({ preventScroll: true });
    fb.scrollIntoView({ block: "nearest" });
    if (fb.dataset.themePick) previewTheme(fb.dataset.themePick);
    updateFooterHints();
    return true;
  }

  function focusThemeFilterPills() {
    const b = $('#theme-filter-row .theme-filter-pill[data-theme-filter="' + themeTypeFilter + '"]') || $("#theme-filter-row .theme-filter-pill");
    if (!b) return false;
    b.focus({ preventScroll: true });
    updateFooterHints();
    return true;
  }

  function bindThemeFilterPills() {
    const body = $("#settings-themes-body");
    if (!body) return;
    body.addEventListener("click", (e) => {
      const b = e.target.closest("[data-theme-filter]");
      if (!b) return;
      themeTypeFilter = b.dataset.themeFilter;
      applyThemeTypeFilter(true);
    });
    body.addEventListener("focusin", (e) => {
      const it = e.target.closest("#theme-scroll .titem");
      if (it) setThemeRovingTabindex(it);
    });
  }

  /* Theme list keyboard shortcuts: Alt+Up/Down ±10, Right/Tab -> fallbacks, Shift+Tab -> filter pills. */
  function themeListKey(e) {
    const active = document.activeElement;
    if (!active || anyModalOpen()) return false;
    const inList = !!(active.classList && active.classList.contains("titem") && active.closest("#theme-scroll"));
    const inPills = !!(active.classList && active.classList.contains("theme-filter-pill"));
    if (inPills) {
      const pills = $$("#theme-filter-row .theme-filter-pill");
      const i = pills.indexOf(active);
      if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && !e.altKey && !e.ctrlKey && !e.metaKey) {
        e.preventDefault();
        const n = Math.max(0, Math.min(pills.length - 1, i + (e.key === "ArrowRight" ? 1 : -1)));
        themeTypeFilter = pills[n].dataset.themeFilter;
        applyThemeTypeFilter(true);
        return true;
      }
      if (e.key === "ArrowDown" && !e.altKey) {
        const items = themeListItems();
        if (items.length) {
          e.preventDefault();
          const target = items.find((el) => el.getAttribute("tabindex") === "0") || items[0];
          target.focus({ preventScroll: true });
          target.scrollIntoView({ block: "nearest" });
          previewTheme(target.dataset.themePick);
          updateFooterHints();
          return true;
        }
      }
      if (e.key === "Tab" && !e.shiftKey) {
        const items = themeListItems();
        if (items.length) {
          e.preventDefault();
          const target = items.find((el) => el.getAttribute("tabindex") === "0") || items[0];
          target.focus({ preventScroll: true });
          target.scrollIntoView({ block: "nearest" });
          return true;
        }
      }
      return false;
    }
    if (!inList) return false;
    if (e.altKey && !e.ctrlKey && !e.metaKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      e.preventDefault();
      const items = themeListItems();
      const i = items.indexOf(active);
      const n = Math.max(0, Math.min(items.length - 1, i + (e.key === "ArrowDown" ? 10 : -10)));
      const next = items[n];
      if (next) {
        setThemeRovingTabindex(next);
        next.focus({ preventScroll: true });
        next.scrollIntoView({ block: "nearest" });
        previewTheme(next.dataset.themePick);
        updateFooterHints();
      }
      return true;
    }
    if (e.key === "ArrowRight" && !e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
      e.preventDefault();
      focusFirstFallback();
      return true;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      if (e.shiftKey) {
        if (!focusThemeFilterPills()) return true;
      } else {
        focusFirstFallback();
      }
      return true;
    }
    return false;
  }

  /* Ctrl/Cmd+S in Settings jumps focus to the active panel's Save to Apply button. */
  function settingsSaveShortcut(e) {
    if (!(e.ctrlKey || e.metaKey) || e.altKey || String(e.key || "").toLowerCase() !== "s") return false;
    if (state.tab !== "settings" || anyModalOpen()) return false;
    const sec = $('.set-section:not([hidden])');
    if (!sec) return false;
    e.preventDefault();
    const btn = $(".appearance-head-actions .btn.primary", sec) || $$("button", sec).find((b) => /save to apply/i.test(b.textContent));
    if (btn && !btn.disabled) {
      btn.focus({ preventScroll: true });
      btn.scrollIntoView({ block: "nearest" });
      updateFooterHints();
    }
    return true;
  }

  function renderThemesSettings() {
    const wrap = $("#settings-themes-body");
    if (!wrap || !state.themes) return;
    const current = state.themes.web_theme || "auto";
    const wasDirty = isThemeDirty();
    savedThemePick = current;
    if (!wasDirty) stagedThemePick = current;
    const followOmarchy = !(state.settings && state.settings.config && state.settings.config.theme_follow_omarchy === false);
    savedTuiFollow = followOmarchy;
    if (!wasDirty) stagedTuiFollow = followOmarchy;

    const all = state.themes.themes || [];
    const pinned = all.find((t) => t.id === "auto") || all[0];
    const omarchy = all.filter((t) => t.id !== "auto" && t.source !== "builtin");
    const builtins = all.filter((t) => t.source === "builtin" && t.id !== "auto");

    function dotsHtml(t) {
      return themeSwatches5(t).map((c) => '<i style="background:' + esc(c) + '"></i>').join("");
    }

    const pinnedDesc = pinned && pinned.follows
      ? prettySlug(pinned.follows) + " · read live from ~/.local/state/omarchy/current/theme/colors.toml · hot-swaps on theme-set"
      : "Omarchy not detected · falls back to Dark preset";

    const pinnedHtml = pinned
      ? '<button class="theme-opt pinned follow" type="button" role="radio" data-theme-pick="' + esc(pinned.id) + '" aria-checked="' + String(stagedThemePick === pinned.id) + '">'
        + '<span class="radio"></span>'
        + '<span class="tmeta"><span class="tname">Follow Active Omarchy Theme</span><span class="tdesc">' + esc(pinnedDesc) + '</span></span>'
        + '<span class="swatches" aria-hidden="true">' + dotsHtml(pinned) + '</span>'
        + '</button>'
      : "";

    const omarchyHtml = omarchy.length
      ? omarchy.map((t) => {
          const checked = stagedThemePick === t.id;
          const desc = modeTitle(t.mode) + " · " + themeSourceLabel(t.source);
          return '<button class="theme-opt titem" type="button" role="radio" tabindex="-1" data-theme-mode="' + esc(themeTypeOf(t)) + '" data-theme-pick="' + esc(t.id) + '" aria-checked="' + String(checked) + '">'
            + '<span class="radio"></span>'
            + '<span class="tmeta"><span class="tname">' + esc(t.name) + '</span><span class="tdesc">' + esc(desc) + '</span></span>'
            + '<span class="swatches" aria-hidden="true">' + dotsHtml(t) + '</span>'
            + '</button>';
        }).join("")
      : '<div class="empty-state">No Omarchy themes discovered on this host. Built-in fallbacks below are always available.</div>';

    const fallbacksHtml = builtins.map((t) => {
      const checked = stagedThemePick === t.id;
      return '<button class="theme-opt" type="button" role="radio" data-theme-pick="' + esc(t.id) + '" aria-checked="' + String(checked) + '">'
        + '<span class="radio"></span>'
        + '<span class="tmeta"><span class="tname">' + esc(t.name) + '</span><span class="tdesc">' + esc(fallbackDesc(t.id)) + '</span></span>'
        + '<span class="swatches" aria-hidden="true">' + dotsHtml(t) + '</span>'
        + '</button>';
    }).join("");

    wrap.innerHTML = ''
      + '<div class="top-split">'
        + '<div class="set-group">'
          + '<h3 id="lbl-default-theme">Default</h3>'
          + '<div class="theme-list" role="radiogroup" aria-labelledby="lbl-default-theme">' + pinnedHtml + '</div>'
        + '</div>'
        + '<div class="set-group">'
          + '<h3 id="lbl-tui">TUI theme</h3>'
          + '<div class="tui-card" role="radiogroup" aria-labelledby="lbl-tui">'
            + '<button class="theme-opt tui-opt" type="button" role="radio" data-tui-pick="omarchy" aria-checked="' + String(stagedTuiFollow) + '">'
              + '<span class="radio"></span>'
              + '<span class="tmeta"><span class="tname">Follow Omarchy Theme</span><span class="tdesc">Inherits live Omarchy / terminal ANSI palette</span></span>'
            + '</button>'
            + '<button class="theme-opt tui-opt" type="button" role="radio" data-tui-pick="omog" aria-checked="' + String(!stagedTuiFollow) + '">'
              + '<span class="radio"></span>'
              + '<span class="tmeta"><span class="tname">Follow Selected Omog Theme</span><span class="tdesc">Mirrors whichever theme is selected below</span></span>'
            + '</button>'
          + '</div>'
        + '</div>'
      + '</div>'
      + '<div class="set-group">'
        + '<div class="theme-split">'
          + '<div class="split-col">'
            + '<h3 class="theme-list-head"><span class="theme-list-title">Choose Other Omarchy Theme</span><span class="count-pill" id="theme-found-pill">' + omarchy.length + ' found</span></h3>'
            + '<div class="theme-filter-row" id="theme-filter-row" role="radiogroup" aria-label="Filter Omarchy themes by type">'
              + [["all", "All", "All themes"], ["dark", "Dark", "Dark themes"], ["light", "Light", "Light themes"], ["hc", "HC", "High-Contrast themes"]].map((f) =>
                  '<button class="theme-filter-pill" type="button" role="radio" data-theme-filter="' + f[0] + '" aria-checked="' + String(themeTypeFilter === f[0]) + '" title="' + f[2] + '" tabindex="' + (themeTypeFilter === f[0] ? "0" : "-1") + '">' + f[1] + '</button>').join("")
            + '</div>'
            + '<div class="theme-scroll" id="theme-scroll" role="radiogroup" aria-label="Choose other Omarchy theme">' + omarchyHtml + '</div>'
          + '</div>'
          + '<div class="split-col">'
            + '<h3 class="theme-preview-head">Live Preview</h3>'
            + '<div class="theme-preview" id="theme-preview" data-theme="omarchy-tokyo-night" aria-live="polite" aria-label="Theme preview">'
              + '<div class="tp-head"><span class="tp-name" id="tp-name">Theme</span><span class="tp-mode" id="tp-mode">Dark</span></div>'
              + '<div class="tp-topbar"><span class="tp-brand" aria-hidden="true"></span><span class="tp-tabs"><span class="tp-tab on">1 Dashboard</span><span class="tp-tab">2 Search</span></span></div>'
              + '<div class="tp-grid">'
                + '<div class="tp-tile"><span class="tp-lbl">Live throughput</span><span class="tp-val">↓ 84.2 / ↑ 22.4 <small>MB/s</small></span><span class="tp-spark" aria-hidden="true"><i style="height:40%"></i><i style="height:65%"></i><i style="height:50%"></i><i style="height:85%"></i><i style="height:60%"></i><i class="u" style="height:35%"></i><i class="u" style="height:55%"></i><i class="u" style="height:45%"></i></span></div>'
                + '<div class="tp-card"><div class="tp-row"><span class="tag model">Model</span><b>Qwen3-32B-GGUF</b><span class="tp-v">V</span></div><div class="tp-row"><span class="pill ok">Vetted</span><span class="pill endg">Endangered · 3 seeds</span></div><div class="tp-bar"><i style="width:62%"></i></div><div class="tp-row tp-meta"><span>62% · ↓ 6.8 MB/s</span><span>ETA 5 min</span></div></div>'
              + '</div>'
              + '<div class="tp-actions"><button class="btn primary" type="button" tabindex="-1">Pull</button><button class="btn" type="button" tabindex="-1">Inspect</button><span class="tp-strong">Strong text</span><span class="tp-muted">Muted text</span></div>'
              + '<div class="tp-palette" aria-hidden="true"><span><i class="s-bg"></i>bg</span><span><i class="s-surface"></i>surface</span><span><i class="s-text"></i>text</span><span><i class="s-accent"></i>accent</span><span><i class="s-ok"></i>ok</span><span><i class="s-warn"></i>warn</span></div>'
            + '</div>'
          + '</div>'
        + '</div>'
      + '</div>'
      + '<div class="set-group">'
        + '<h3>Built-in fallbacks · work without Omarchy</h3>'
        + '<div class="theme-grid fallbacks" role="radiogroup" aria-label="Built-in themes">' + fallbacksHtml + '</div>'
      + '</div>'
;

    const tpBrand = $(".tp-brand", wrap);
    const brandSvg = $("#brand-about svg");
    if (tpBrand && brandSvg) {
      tpBrand.appendChild(brandSvg.cloneNode(true));
    } else if (tpBrand) {
      tpBrand.textContent = "omog";
    }

    const snapPreview = () => {
      const ae = document.activeElement;
      if (ae && wrap.contains(ae) && ae.matches && ae.matches('.theme-opt[data-theme-pick]')) {
        previewTheme(ae.dataset.themePick);
      } else {
        previewTheme(stagedThemePick);
      }
    };
    ["#theme-scroll", ".theme-list", ".fallbacks"].forEach((sel) => {
      const el = $(sel, wrap);
      if (el) el.addEventListener("mouseleave", snapPreview);
    });

    applyThemeTypeFilter(false);
    previewTheme(stagedThemePick);
    const resetBtnAfterRender = $("#btn-reset-theme");
    if (resetBtnAfterRender) resetBtnAfterRender.hidden = !isThemeDirty();
    if (isThemeDirty()) updateThemeDirtyUi();
  }

  function renderSettingsState() {
    if (!state.settings) return;
    const s = state.settings;
    const cfg = s.config || {};

    const swTick = $("#sw-show-ticker");
    if (swTick) {
      swTick.setAttribute("aria-checked", String(!!s.show_news_ticker));
      $(".st", swTick).textContent = s.show_news_ticker ? "ON" : "OFF";
    }
    const swPol = $("#sw-news-policy");
    if (swPol) {
      swPol.setAttribute("aria-checked", String(!!s.news_policy_enabled));
      $(".st", swPol).textContent = s.news_policy_enabled ? "ON" : "OFF";
    }

    const vetPill = $("#vetting-status-pill");
    if (vetPill) {
      vetPill.className = "pill " + (s.vetting_enabled ? "ok" : "danger");
      vetPill.textContent = s.vetting_enabled ? "■ ON" : "■ OFF (unvetted)";
    }
    $("#btn-vetting-enable").hidden = !!s.vetting_enabled;
    $("#btn-vetting-disable-start").hidden = !s.vetting_enabled;
    if (s.vetting_enabled) $("#vetting-confirm-box").hidden = true;

    renderGiveBackState(!!s.give_back_enabled);
    renderYoloMode();
    syncTuiThemeRadios();
    fillSettingsForms(false);
    if ($("#gb-max-ratio")) $("#gb-max-ratio").value = cfg.give_back_max_ratio || 3.0;
    if ($("#gb-disk-cap")) $("#gb-disk-cap").value = cfg.give_back_disk_cap_gb || 500;
    if ($("#gb-rare-thresh")) $("#gb-rare-thresh").value = cfg.give_back_rare_threshold || 5;
    syncStagedWidgetsFromSettings(false);

    const skv = $("#settings-storage-kv");
    if (skv) {
      skv.innerHTML = ""
        + "<div>Layout</div><div>" + esc(cfg.storage_layout || "two_tier") + "</div>"
        + "<div>Staging Dir</div><div class=\"mono\">" + esc(cfg.staging_dir || "") + "</div>"
        + "<div>Models Archive</div><div class=\"mono\">" + esc(cfg.weights_library_dir || "") + "</div>"
        + "<div>Tools Archive</div><div class=\"mono\">" + esc(cfg.tools_library_dir || "") + "</div>"
        + "<div>Quarantine Dir</div><div class=\"mono\">" + esc(cfg.quarantine_dir || "") + "</div>";
    }
    const dkv = $("#settings-daemon-kv");
    if (dkv) {
      const trackers = cfg.default_trackers || [];
      dkv.innerHTML = ""
        + "<div>Bind Addresses</div><div class=\"mono\">" + esc((cfg.bind_addrs || []).join(", ")) + "</div>"
        + "<div>BitTorrent Port</div><div class=\"mono\">" + esc(cfg.bt_listen_port || 6881) + " · UPnP " + (cfg.bt_upnp_enabled !== false ? "ON" : "OFF") + "</div>"
        + "<div>Default Trackers</div><div class=\"mono\">" + trackers.length + " configured</div>"
        + "<div>Rig VRAM</div><div class=\"mono\">" + esc(cfg.rig_vram_gb || 16) + " GB</div>"
        + "<div>Setup Completed</div><div>" + (cfg.setup_completed ? "Yes" : "Not yet") + "</div>";
    }
  }

  let newsFeedsServer = null;
  let newsFeedsDraft = null;

  function fmtFeedUpdated(iso) {
    if (!iso) return { text: "Never", title: "Not fetched yet" };
    const d = new Date(iso);
    if (isNaN(d.getTime())) return { text: "Never", title: String(iso) };
    const diffSec = Math.max(0, Math.floor((Date.now() - d.getTime()) / 1000));
    let rel;
    if (diffSec < 60) rel = "just now";
    else if (diffSec < 3600) rel = Math.floor(diffSec / 60) + "m ago";
    else if (diffSec < 86400) rel = Math.floor(diffSec / 3600) + "h ago";
    else rel = Math.floor(diffSec / 86400) + "d ago";
    const clock = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
    return { text: rel + " · " + clock, title: d.toLocaleString() };
  }

  function cloneNewsFeedsDraft(data) {
    const feeds = (data && data.feeds ? data.feeds : []).map((f) => Object.assign({}, f));
    return {
      policy_enabled: !!(data && data.policy_enabled),
      feeds,
    };
  }

  function updateNewsDirtyUi() {
    const reset = $("#btn-reset-news");
    if (reset) reset.hidden = !settingsDirty.news;
  }

  function setNewsStatus(text, kind) {
    const el = $("#status-news");
    if (!el) return;
    el.textContent = text || "";
    el.className = "set-status" + (kind ? " " + kind : "");
  }

  function renderNewsFeedsDraft() {
    const listEl = $("#settings-feeds-list");
    const sumEl = $("#settings-feeds-summary");
    if (!listEl || !newsFeedsDraft) return;
    const policyOn = !!(state.settings ? state.settings.news_policy_enabled : newsFeedsDraft.policy_enabled);
    const feeds = newsFeedsDraft.feeds || [];
    let activeCount = 0;
    const html = feeds.map((f, idx) => {
      const active = !!f.enabled && (f.kind !== "policy" || policyOn);
      if (active) activeCount++;
      let statusCode = f.status || "pending";
      if (!active) statusCode = "disabled";
      else if (statusCode === "disabled") statusCode = f.last_updated_ts ? (f.last_error ? "error" : "ok") : "pending";
      let pillClass = "off";
      let pillText = "○ Pending";
      if (statusCode === "ok") { pillClass = "ok"; pillText = "■ OK"; }
      else if (statusCode === "error") { pillClass = "danger"; pillText = "✕ Error"; }
      else if (statusCode === "disabled") { pillClass = "off"; pillText = "□ Disabled"; }
      else { pillClass = "warn"; pillText = "○ Pending"; }
      const upd = fmtFeedUpdated(f.last_updated_ts);
      const statusTitle = statusCode === "error" && f.last_error
        ? "Error: " + f.last_error + " · Last check: " + upd.title
        : (f.kind === "policy" && !policyOn ? "Policy opt-in is OFF above · " : "") + "Last updated: " + upd.title;
      const fmtLabel = (f.format || "auto").toUpperCase();
      return '<div class="feed-row' + (active ? "" : " is-off") + '" data-feed-idx="' + idx + '">'
        + '<label class="check row-check" title="Enable or disable this feed"><input type="checkbox" data-feed-toggle="' + esc(f.id) + '"' + (f.enabled ? " checked" : "") + ' aria-label="Enable ' + esc(f.name) + '"><span class="box"></span></label>'
        + '<div class="feed-main">'
          + '<div class="feed-title-line">'
            + kindTag(f.kind)
            + '<span class="feed-fmt">' + esc(fmtLabel) + "</span>"
            + '<span class="fname">' + esc(f.name) + "</span>"
            + (f.builtin ? "" : '<span class="feed-fmt">CUSTOM</span>')
          + "</div>"
          + '<div class="furl">' + esc(f.url) + "</div>"
        + "</div>"
        + '<div class="feed-meta-right">'
          + '<div class="feed-status-col" title="' + esc(statusTitle) + '">'
            + '<span class="pill ' + pillClass + '">' + pillText + "</span>"
            + '<span class="feed-updated">' + esc(upd.text) + "</span>"
          + "</div>"
          + (f.builtin ? "" : '<button class="btn danger row-remove-btn" type="button" data-feed-remove="' + esc(f.id) + '" aria-label="Remove ' + esc(f.name) + '">Remove</button>')
        + "</div>"
        + "</div>";
    }).join("");
    if (sumEl) sumEl.textContent = activeCount + " active / " + feeds.length + " total";
    listEl.innerHTML = html || '<div class="empty-state">No news feeds configured.</div>';
  }

  function renderNewsFeedsSettings(data) {
    newsFeedsServer = data;
    if (!settingsDirty.news || !newsFeedsDraft) {
      newsFeedsDraft = cloneNewsFeedsDraft(data);
      settingsDirty.news = false;
      updateNewsDirtyUi();
    } else {
      newsFeedsDraft.policy_enabled = !!(data && data.policy_enabled);
    }
    renderNewsFeedsDraft();
  }

  function buildNewsFeedsPayload() {
    const overrides = {};
    const custom = [];
    if (!newsFeedsDraft) return { news_feed_overrides: overrides, custom_news_feeds: custom };
    (newsFeedsDraft.feeds || []).forEach((f) => {
      if (f.builtin) {
        overrides[f.id] = !!f.enabled;
      } else {
        custom.push({
          id: f.id || "",
          name: f.name,
          url: f.url,
          kind: f.kind,
          format: f.format || "auto",
          enabled: !!f.enabled,
          poll_interval_minutes: Number(f.poll_interval_minutes || 60),
        });
      }
    });
    return { news_feed_overrides: overrides, custom_news_feeds: custom };
  }

  async function saveNewsFeedsSettings() {
    setNewsStatus("Saving…", "");
    try {
      await api("/v1/settings", { method: "POST", body: JSON.stringify(buildNewsFeedsPayload()) });
      settingsDirty.news = false;
      updateNewsDirtyUi();
      await Promise.all([loadSettings(), loadNewsFeeds(), loadNews()]);
      setNewsStatus("✓ Saved to config.toml", "ok");
      toast("News & Policy feeds saved to config.toml");
    } catch (err) {
      setNewsStatus("✕ Not saved: " + err.message, "err");
      toast("Feeds not saved: " + err.message);
    }
  }

  /* ---------- Inspect & News Modals ---------- */
  async function openInspect(itemId, trigger) {
    try {
      const view = await api("/v1/inspect/" + itemId);
      state.inspectData = view;
      state.libraryDetailPath = null;
      const it = view.item || {};
      const variants = view.variants || [];
      state.selectedVariantId = variants.length ? variants[0].id : null;

      const cat = $("#insp-cat");
      cat.className = "tag " + (it.item_type === "tool" ? "tool" : it.item_type === "dataset" ? "dataset" : "model");
      cat.textContent = it.item_type || "model";
      const vet = $("#insp-vet");
      vet.className = "vetpill " + (it.vetting_status === "vetted" ? "v" : "nv");
      vet.removeAttribute("title");
      vet.setAttribute("data-tooltip", it.vetting_status === "vetted" ? "V · Vetted" : "NV · Not vetted");
      vet.textContent = it.vetting_status === "vetted" ? "■ V · Vetted" : "□ NV · " + (it.vetting_status || "Unvetted");
      $("#insp-meta").textContent = (it.license || "") + (it.release_ts ? " · " + fmtAge(it.release_ts) : "");
      $("#insp-title").textContent = it.repo_id || it.name || itemId;
      $("#insp-sub").textContent = it.summary || "";

      const badges = parseJsonArr(it.badges_json);
      $("#insp-trust").innerHTML = '<span class="pill indexer">□ ' + esc(it.trust_source || "unverified") + "</span>"
        + itemHubs(it).map((h) => '<span class="pill plain source-badge" data-source="' + esc(h) + '">adapter: ' + esc(hubLabel(h)) + "</span>").join("")
        + badges.filter((b) => !isHubBadge(b)).map((b) => isCautionBadge(b) ? badgePill(b, "ok") : '<span class="pill ok">■ ' + esc(b) + "</span>").join("");

      $("#insp-files-count").textContent = variants.length + " variant(s)";
      const tbl = $("#insp-files");
      tbl.innerHTML = variants.length
        ? "<thead><tr><th></th><th>Quant / Variant</th><th>Size</th><th>VRAM</th><th>Seeds</th><th>Flags</th></tr></thead><tbody>"
          + variants.map((v, i) => {
              return '<tr><td><input type="radio" name="insp-var" value="' + esc(v.id) + '"' + (i === 0 ? " checked" : "") + "></td>"
                + '<td class="mono">' + esc(v.quant_label || v.id) + "</td>"
                + '<td class="mono">' + esc(fmtBytes(v.size_bytes)) + "</td>"
                + '<td class="mono">' + Number(v.est_vram_gb || 0).toFixed(1) + " GB</td>"
                + '<td class="mono">' + Number(v.seeds || 0) + "</td>"
                + "<td>" + (v.terms_gated ? '<span class="pill warn">□ terms</span> ' : "") + (v.has_pickle ? '<span class="pill danger">■ pickle</span>' : '<span class="pill ok">■ clean</span>') + "</td></tr>";
            }).join("")
          + "</tbody>"
        : '<tbody><tr><td colspan="6" class="mono muted">No variants indexed yet.</td></tr></tbody>';

      const first = variants[0];
      $("#insp-ledger").innerHTML = ""
        + "<dt>Item ID</dt><dd class=\"mono\">" + esc(it.id || itemId) + "</dd>"
        + "<dt>Infohash v1</dt><dd class=\"mono\">" + esc((first && first.infohash_v1) || "—") + "</dd>"
        + "<dt>Infohash v2</dt><dd class=\"mono\">" + esc((first && first.infohash_v2) || "—") + "</dd>"
        + "<dt>Upstream</dt><dd>" + esc(it.upstream_status || "active") + "</dd>"
        + (sourceLinksHtml(it, variants) ? '<dt>Sources</dt><dd class="source-links">' + sourceLinksHtml(it, variants) + "</dd>" : "");

      const pullBtn = $("#insp-pull");
      pullBtn.disabled = !variants.length || !!(first && first.terms_gated);
      openBackdrop("inspect-backdrop", trigger, ".modal-x");
    } catch (err) {
      toast("Inspect failed: " + err.message);
    }
  }


  /* Library entry not in the catalog (local import): show its details in the Inspect modal. */
  function showLibraryDetails(e, trigger) {
    state.inspectData = { item: { id: e.id, item_type: e.item_type, name: e.id, vetting_status: e.vetting_status }, variants: [] };
    state.selectedVariantId = null;
    const cat = $("#insp-cat");
    if (cat) {
      cat.className = "tag " + (e.item_type === "tool" ? "tool" : e.item_type === "dataset" ? "dataset" : "model");
      cat.textContent = e.item_type || "model";
    }
    const vet = $("#insp-vet");
    vet.className = "vetpill " + (e.vetting_status === "vetted" ? "v" : "nv");
    vet.removeAttribute("title");
    vet.setAttribute("data-tooltip", e.vetting_status === "vetted" ? "V · Vetted" : "NV · Not vetted");
    vet.textContent = e.vetting_status === "vetted" ? "■ V · Vetted" : "□ NV · " + (e.vetting_status || "Unvetted");
    const hLib = humanizeLibraryEntry(e);
    $("#insp-meta").textContent = (e.category || "") + (hLib.org ? " · " + hLib.org : "") + (e.added_ts ? " · added " + fmtAge(e.added_ts) : "");
    $("#insp-title").textContent = hLib.title;
    $("#insp-sub").textContent = e.dest_path || e.id;
    $("#insp-trust").innerHTML = '<span class="pill plain">SHA256: ' + esc((e.verified_sha256 || "—").slice(0, 16)) + '</span><span class="pill plain">header: ' + esc(e.header_check || "—") + "</span>";
    const ready = parseJsonArr(e.ready_for_json);
    $("#insp-files-count").textContent = "1 local item";
    $("#insp-files").innerHTML = "<thead><tr><th>Path</th><th>Ready for</th><th>Seeding</th></tr></thead><tbody><tr>"
      + '<td class="mono">' + esc(e.dest_path) + "</td><td>" + esc(ready.join(", ") || "—") + "</td><td>" + (e.seeding_active ? "■ seeding" : "□ not seeding") + "</td></tr></tbody>";
    $("#insp-ledger").innerHTML = '<dt>Item ID</dt><dd class="mono">' + esc(e.id)
      + '</dd><dt>Path</dt><dd class="mono">' + esc(e.dest_path)
      + (e.size_bytes ? '</dd><dt>Size</dt><dd class="mono">' + esc(fmtBytes(e.size_bytes)) : "")
      + '</dd><dt>SHA256</dt><dd class="mono">' + esc(e.verified_sha256 || "—")
      + (e.torrent_path ? '</dd><dt>.torrent</dt><dd class="mono">' + esc(e.torrent_path) : "")
      + (e.magnet_uri ? '</dd><dt>Magnet URI</dt><dd class="mono" style="word-break:break-all">' + esc(e.magnet_uri) + ' <button class="btn sm" type="button" data-copy-magnet="' + esc(e.magnet_uri) + '">Copy magnet</button>' : "")
      + "</dd>";
    $("#insp-pull").disabled = true;
    state.libraryDetailPath = e.dest_path;
    openBackdrop("inspect-backdrop", trigger, ".modal-x");
  }

  async function openNewsModal(item, trigger) {
    if (!item) return;
    state.newsItem = item;
    const cat = $("#news-cat");
    cat.className = "tag " + (item.kind === "tools" ? "tool" : item.kind === "datasets" ? "dataset" : item.kind === "policy" ? "policy" : "model");
    cat.textContent = item.kind || "models";
    $("#news-src").textContent = item.source || "";
    $("#news-age").textContent = item.published_ts ? "· " + fmtAge(item.published_ts) : "";
    $("#news-title").textContent = item.title || "Article";
    $("#news-article").innerHTML = "<p>" + esc(item.summary || "No summary provided by upstream feed.") + "</p>";
    setNewsReadMore(item.url);
    const note = $("#news-read-note");
    if (note) note.hidden = !item.read_at;
    syncNewsMarkUnread(item);
    openBackdrop("news-backdrop", trigger, ".modal-x");
    updateFooterHints();
    await markNewsRead(item);
  }

  /* Read More: a real link to the source article (new tab). Without a valid http(s)
     URL it stays visible but inert (aria-disabled), never a dead "#" link. */
  function safeArticleUrl(url) {
    const u = String(url || "").trim();
    if (!/^https?:\/\//i.test(u)) return null;
    try { const parsed = new URL(u); return /^https?:$/.test(parsed.protocol) ? parsed.href : null; } catch (_) { return null; }
  }

  function setNewsReadMore(url) {
    const a = $("#news-read-more");
    if (!a) return;
    const safe = safeArticleUrl(url);
    if (safe) {
      a.href = safe;
      a.setAttribute("target", "_blank");
      a.setAttribute("rel", "noopener noreferrer");
      a.removeAttribute("aria-disabled");
      a.removeAttribute("tabindex");
      a.title = "Open the full source article in a new tab";
      a.removeAttribute("data-tip");
    } else {
      a.removeAttribute("href");
      a.removeAttribute("target");
      a.setAttribute("aria-disabled", "true");
      a.setAttribute("tabindex", "0");
      a.title = "This article has no source link";
      a.setAttribute("data-tip", "This article has no source link");
    }
  }

  async function markNewsRead(item) {
    if (!item) return;
    try {
      await api("/v1/news/" + encodeURIComponent(item.id) + "/read", { method: "POST" });
      item.read_at = item.read_at || new Date().toISOString();
      const note = $("#news-read-note");
      if (note && state.newsItem === item && !$("#news-backdrop").hidden) { note.hidden = false; note.textContent = "✓ marked read"; }
      syncNewsMarkUnread(item);
      renderNews();
    } catch (_) { /* ignore read mark errors */ }
  }

  function syncNewsMarkUnread(item) {
    const btn = $("#news-mark-unread");
    if (!btn) return;
    const unread = !(item && item.read_at);
    btn.disabled = unread;
    btn.textContent = unread ? "Marked unread" : "Mark unread";
    btn.title = unread ? "This story is unread" : "Mark this story unread again";
  }

  /* News Article modal: Mark unread (POST /v1/news/{id}/read {"read": false}, persisted in SQLite). */
  async function markNewsUnread(item) {
    if (!item || !item.read_at) return;
    try {
      const res = await api("/v1/news/" + encodeURIComponent(item.id) + "/read", { method: "POST", body: JSON.stringify({ read: false }) });
      item.read_at = (res && res.item && res.item.read_at) || null;
      const stored = state.news.find((n) => n.id === item.id);
      if (stored && stored !== item) stored.read_at = item.read_at;
      const note = $("#news-read-note");
      if (note && state.newsItem === item && !$("#news-backdrop").hidden) { note.hidden = false; note.textContent = "○ marked unread"; }
      syncNewsMarkUnread(item);
      renderNews();
      setFootStatus("Marked unread · " + (item.title || "article"));
      const btn = $("#news-mark-unread");
      // Button is now disabled; keep keyboard focus inside the modal ring.
      if (btn && document.activeElement === btn) $("#news-read-more").focus({ preventScroll: true });
      updateFooterHints();
    } catch (err) {
      toast("Could not mark unread: " + err.message);
    }
  }

  /* News tab: All / Unread / Read filter pills (client-side over the loaded stories). */
  function setNewsReadFilter(value, focus) {
    state.newsReadFilter = value;
    $$("#news-read-filter .news-read-pill").forEach((b) => {
      const on = b.dataset.readFilter === value;
      b.setAttribute("aria-checked", String(on));
      b.tabIndex = on ? 0 : -1;
      if (on && focus) b.focus({ preventScroll: true });
    });
    renderNews();
    updateFooterHints();
  }

  /* ---------- Setup Wizard (#view=onboarding) ---------- */
  /* While the Setup Wizard is open (first run OR re-run from Settings), the top bar keeps
     only the Omog wordmark; nav tabs, header buttons and the footer stay hidden until
     Finish (save) or a confirmed Skip. */
  function setWizardChrome(on) {
    state.wizardActive = !!on;
    document.body.classList.toggle("wizard-active", state.wizardActive);
    const brand = $("#brand-about");
    if (brand) {
      if (state.wizardActive) {
        brand.setAttribute("aria-disabled", "true");
        brand.setAttribute("tabindex", "-1");
        brand.removeAttribute("data-tooltip");
        brand.setAttribute("aria-label", "Omog");
      } else {
        brand.removeAttribute("aria-disabled");
        brand.removeAttribute("tabindex");
        brand.setAttribute("data-tooltip", "About Omog");
        brand.setAttribute("aria-label", "About Omog");
      }
    }
  }

  function wizardIsOpen() {
    return state.tab === "onboarding" || document.body.classList.contains("wizard-active");
  }

  function setFirstRunMode(on) {
    state.firstRunMode = !!on;
    document.body.classList.toggle("first-run-wizard", state.firstRunMode);
    const exitBtn = $("#wiz-exit");
    if (exitBtn) exitBtn.textContent = "Skip Setup";
  }

  function openWizSkipModal(trigger) {
    openBackdrop("wiz-skip-backdrop", trigger, "#btn-wiz-skip-continue");
  }

  function fmtDriveGb(gb) {
    const n = Number(gb || 0);
    if (n >= 1024) return (n / 1024).toFixed(1) + " TB";
    return Math.round(n) + " GB";
  }

  function syncWizardLayoutVisibility() {
    const layout = ($("#wiz-layout") && $("#wiz-layout").value) || "two_tier";
    const isSingle = layout === "single_drive";
    const archWrap = $("#wiz-archive-fields");
    if (archWrap) archWrap.hidden = isSingle;
    const floorWrap = $("#wiz-free-floor-wrap");
    if (floorWrap) floorWrap.hidden = isSingle;
  }

  const WIZ_SCAN_TIMEOUT_MS = 10000;
  let wizScanSeq = 0;

  function setWizardScanBadge(kind, text) {
    const badge = $("#wiz-det-badge");
    if (!badge) return;
    badge.className = "pill" + (kind ? " " + kind : "");
    badge.textContent = "";
    if (kind === "scanning") {
      const spin = document.createElement("span");
      spin.className = "wiz-scan-spinner";
      spin.setAttribute("aria-hidden", "true");
      badge.appendChild(spin);
    }
    const label = document.createElement("span");
    label.className = "wiz-scan-label";
    label.textContent = text;
    badge.appendChild(label);
  }

  function setWizardScanning() {
    setWizardScanBadge("scanning", "Scanning…");
    const errBox = $("#wiz-scan-error");
    if (errBox) errBox.hidden = true;
    const grid = $("#wiz-det-grid");
    if (grid && !grid.children.length) {
      grid.innerHTML = '<div class="wiz-det-item wiz-det-pending" style="grid-column:1 / -1"><span class="val muted">Gathering CPU, RAM, GPU, OS, and drive info…</span></div>';
    }
  }

  function setWizardScanError(message) {
    setWizardScanBadge("warn", "Scan failed");
    const grid = $("#wiz-det-grid");
    if (grid) grid.innerHTML = "";
    const errBox = $("#wiz-scan-error");
    const errText = $("#wiz-scan-error-text");
    if (errText) errText.textContent = "Could not read this machine's hardware and drives: " + message + ". You can still fill in the fields below by hand, or retry the scan.";
    if (errBox) errBox.hidden = false;
    const strip = $("#wiz-drives-strip");
    if (strip) {
      strip.hidden = false;
      strip.innerHTML = '<span class="wiz-drive-chip wiz-drive-chip-error">Drive scan unavailable · <button class="btn sm" type="button" data-wiz-scan-retry>Retry Scan</button></span>';
    }
  }

  async function fetchSetupWithTimeout() {
    const ctrl = typeof AbortController === "function" ? new AbortController() : null;
    let timer = null;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => {
        if (ctrl) ctrl.abort();
        reject(new Error("the scan timed out after " + Math.round(WIZ_SCAN_TIMEOUT_MS / 1000) + "s"));
      }, WIZ_SCAN_TIMEOUT_MS);
    });
    try {
      return await Promise.race([api("/v1/setup", ctrl ? { signal: ctrl.signal } : undefined), timeout]);
    } catch (err) {
      if (err && err.name === "AbortError") throw new Error("the scan timed out");
      throw err;
    } finally {
      clearTimeout(timer);
    }
  }

  function renderWizardDetectedCard(det) {
    const badge = $("#wiz-det-badge");
    const grid = $("#wiz-det-grid");
    const strip = $("#wiz-drives-strip");
    if (!det) return;
    const errBox = $("#wiz-scan-error");
    if (errBox) errBox.hidden = true;

    const vendorLabels = { amd: "AMD", nvidia: "NVIDIA", intel: "Intel", cpu: "CPU-Only" };
    const vLabel = vendorLabels[det.gpu_vendor] || "Generic";
    const memType = det.unified_memory ? "Unified Memory" : "Dedicated VRAM";
    if (badge) {
      setWizardScanBadge(det.gpu_vendor === "cpu" ? "warn" : "ok", vLabel + " · " + (det.gpu_vendor === "cpu" ? "System RAM" : memType));
    }

    let gpuDesc = det.gpu_name || "Unknown GPU";
    if (det.gpu_vendor === "amd" && det.unified_memory) {
      gpuDesc += " (" + Math.round(det.gpu_vram_gb || 0) + " GB VRAM + " + Math.round(det.gpu_gtt_gb || 0) + " GB GTT)";
    } else if (det.gpu_vram_gb > 0) {
      gpuDesc += " (" + Math.round(det.gpu_vram_gb) + " GB VRAM)";
    }

    const drives = Array.isArray(det.drives) ? det.drives : [];
    const drivesSummary = drives.length
      ? drives.map((d) => d.path + " (" + fmtDriveGb(d.free_gb) + " free)").join(" · ")
      : "No extra mounts detected";

    if (grid) {
      grid.innerHTML = ""
        + "<div class=\"wiz-det-item\"><span class=\"lbl\">CPU</span><span class=\"val mono\">" + esc((det.cpu_cores || 1) + " cores · " + (det.cpu_arch || "unknown")) + "</span></div>"
        + "<div class=\"wiz-det-item\"><span class=\"lbl\">System RAM</span><span class=\"val mono\">" + esc(det.ram_gb ? det.ram_gb.toFixed(1) + " GB" : "Unknown") + "</span></div>"
        + "<div class=\"wiz-det-item\"><span class=\"lbl\">GPU / Accelerator</span><span class=\"val\">" + esc(gpuDesc) + "</span></div>"
        + "<div class=\"wiz-det-item\"><span class=\"lbl\">Operating System</span><span class=\"val\">" + esc(det.os_name || "Unknown") + "</span></div>"
        + "<div class=\"wiz-det-item\"><span class=\"lbl\">Suggested Model Budget</span><span class=\"val mono\">" + esc(Math.round(det.recommended_vram_gb || 16) + " GB") + "</span></div>"
        + "<div class=\"wiz-det-item\" style=\"grid-column:1 / -1\"><span class=\"lbl\">Detected Drives</span><span class=\"val mono\">" + esc(drivesSummary) + "</span></div>";
    }

    if (strip) {
      if (drives.length) {
        strip.hidden = false;
        strip.innerHTML = drives.map((d) =>
          "<span class=\"wiz-drive-chip\"><b>" + esc(d.path) + "</b> " + esc(fmtDriveGb(d.free_gb)) + " free / " + esc(fmtDriveGb(d.total_gb)) + "</span>"
        ).join("");
      } else {
        strip.hidden = true;
        strip.innerHTML = "";
      }
    }
  }

  function recommendedQuotasFromDetected(det) {
    const drives = (det && Array.isArray(det.drives)) ? det.drives : [];
    const stagingDrive = drives.find((d) => d.role_hint === "staging") || drives[0];
    const archiveDrive = drives.find((d) => d.role_hint === "archive") || drives[drives.length - 1];
    let stagingQuota = 500;
    if (stagingDrive && stagingDrive.free_gb > 0) {
      stagingQuota = Math.max(20, Math.min(500, Math.floor((stagingDrive.free_gb * 0.4) / 10) * 10));
    }
    let freeFloor = 200;
    if (archiveDrive && archiveDrive.free_gb > 0) {
      freeFloor = Math.max(20, Math.min(200, Math.floor((archiveDrive.free_gb * 0.1) / 10) * 10));
    }
    return { stagingQuota, freeFloor };
  }

  function applyDetectedDefaultsToWizard() {
    const det = state.setupDetected;
    if (!det) return;
    if (det.recommended_vram_gb > 0) {
      $("#wiz-vram").value = Math.round(det.recommended_vram_gb);
    }
    const q = recommendedQuotasFromDetected(det);
    $("#wiz-nvme-quota").value = q.stagingQuota;
    $("#wiz-free-floor").value = q.freeFloor;
    updateWizardInfo("vram");
    toast("Applied detected hardware defaults");
  }

  function updateWizardInfo(topic) {
    const det = state.setupDetected || {};
    const step = state.wizardStep || 1;
    const t = topic || ("step" + step);
    state.wizardFocusTopic = t;

    const kicker = $("#wiz-info-kicker");
    const title = $("#wiz-info-title");
    const body = $("#wiz-info-body");
    const defBox = $("#wiz-info-default");
    const warnBox = $("#wiz-info-warn");
    if (!kicker || !title || !body || !defBox || !warnBox) return;

    let k = "Step " + step + " Guide";
    let h = "Setup Guidance";
    let b = "Configure Omog for your machine. You can always change any of these later in Settings.";
    let d = "";
    let w = "";

    const layout = ($("#wiz-layout") && $("#wiz-layout").value) || "two_tier";
    const vramVal = Number(($("#wiz-vram") && $("#wiz-vram").value) || 0);
    const vetOn = $("#wiz-vetting") ? $("#wiz-vetting").checked : true;
    const gbOn = $("#wiz-giveback") ? $("#wiz-giveback").checked : false;

    if (t === "step1" || t === "layout") {
      k = "Step 1 · Storage Layout";
      h = "Two-Tier vs. Single Drive";
      b = "An ideal two-drive setup uses a faster drive for Staging (active downloads and safety scans) and a larger drive for your permanent Archive / Library — but Omog adapts cleanly to any drive combo you have, including a single drive.";
      if (det.layout_rationale) d = "Why this default: " + det.layout_rationale;
      if (layout === "single_drive") {
        w = "Single Drive hides separate Archive folders and keeps Staging and your Library on one volume. Make sure that drive has plenty of free space for large AI models.";
      }
    } else if (t === "staging") {
      k = "Step 1 · Staging Folder";
      h = "Active Downloads & Safety Scans";
      b = "In-progress downloads, safety scans, and active seeding files live here. If you have a faster drive, it is the ideal home for Staging; otherwise any folder with free space works fine.";
      if (det.drives && det.drives.length) {
        const stg = det.drives.find((x) => x.role_hint === "staging") || det.drives[0];
        if (stg) d = "Detected Staging candidate: " + stg.path + " (" + fmtDriveGb(stg.free_gb) + " free).";
      }
    } else if (t === "weights") {
      k = "Step 1 · Models Archive";
      h = "Long-Term AI Models Library";
      b = "After a model passes safety vetting, Omog moves it here for permanent storage so your Staging folder stays free. If you have a larger secondary drive, it is a great fit for your Archive / Library.";
      if (det.drives && det.drives.length) {
        const arch = det.drives.find((x) => x.role_hint === "archive");
        if (arch) d = "Largest detected volume: " + arch.path + " (" + fmtDriveGb(arch.free_gb) + " free).";
      }
    } else if (t === "tools") {
      k = "Step 1 · AI Tools Archive";
      h = "Separate Folder for AI Tools";
      b = "Keeps downloaded AI utilities, runners, and scripts neatly separated from multi-gigabyte model weight files.";
    } else if (t === "datasets") {
      k = "Step 1 · Datasets Archive";
      h = "Separate Folder for Datasets";
      b = "Stores Parquet, Arrow, JSONL, and CSV training datasets in their own Archive / Library folder so they do not clutter your models list.";
    } else if (t === "drives") {
      k = "Step 1 · Detected Drives";
      h = "Drives Found on This Machine";
      b = "These are the mounted drives Omog found, with free and total space. Use them to decide where Staging and your Archive / Library folders should live.";
    } else if (t === "detected") {
      k = "Step 2 · Detected Hardware";
      h = "What Omog Found on This Machine";
      b = "Omog checks your CPU, system RAM, GPU / accelerator, and drives, then suggests sensible defaults. Use Detected Defaults fills in the memory budget and quotas below from this scan.";
      if (det.vram_rationale) d = "Why this default: " + det.vram_rationale;
    } else if (t === "step2" || t === "vram") {
      k = "Step 2 · Hardware Budget";
      h = "Rig VRAM / Unified Memory Budget";
      b = "Omog uses this number for the \"Fits my rig\" filter and hardware badges so you can see at a glance which models will run smoothly on your machine.";
      if (det.vram_rationale) d = "Why this default: " + det.vram_rationale;
      const ceiling = det.unified_memory ? (det.ram_gb || 0) : (det.gpu_vram_gb || 0);
      if (ceiling > 0 && vramVal > ceiling) {
        w = "Warning: " + vramVal + " GB is above your detected " + Math.round(ceiling) + " GB hardware memory. Models marked \"Fits my rig\" may run out of memory or spill to disk.";
      }
    } else if (t === "nvme_quota") {
      k = "Step 2 · Staging Quota";
      h = "Staging Seeding Space Limit";
      b = "Caps how much disk space active seeding can use in your Staging folder before Omog trims older cached files.";
      d = "Keeping a modest quota prevents downloads from ever filling up your Staging drive.";
    } else if (t === "free_floor") {
      k = "Step 2 · Free-Space Floor";
      h = "Archive / Library Safety Buffer";
      b = "Omog will warn and pause promotions if your Archive / Library drive drops below this amount of free space, protecting your drive from hitting 100% full.";
    } else if (t === "step3" || t === "vetting") {
      k = "Step 3 · Safety Vetting";
      h = "Malicious-Code Vetting Gate";
      b = "Before any file enters your library, Omog scans GGUF headers, chat templates, archives, scripts, and datasets offline with zero cloud uploads. Keep this ON unless you know exactly what you are doing.";
      if (!vetOn) {
        w = "HIGH RISK: Turning off Vetting lets unverified pickle payloads, zip-slip archives, and poisoned chat templates straight into your library. All items saved while OFF are tagged unvetted.";
      }
    } else if (t === "giveback") {
      k = "Step 3 · Community Give-Back";
      h = "Opt-in Give-Back Seeding";
      b = "When enabled, Omog helps keep rare open-source AI swarms alive by seeding files with very few peers—always capped by your disk quota and share ratio. It is strictly OFF by default.";
      if (gbOn) {
        w = "Heads up: Give-Back uses upstream internet bandwidth and up to your configured disk cap to seed open-source swarms. You can turn it off anytime in Settings.";
      }
    } else if (t === "step4") {
      k = "Step 4 · Review & Save";
      h = "Ready to Save Your Setup";
      b = "Double-check your folders, memory budget, and safety switches on the left. Saving writes your config.toml and marks setup complete.";
      if (!vetOn) {
        w = "Reminder: Vetting is OFF. Make sure you typed DISABLE VETTING on Step 3 if you truly intend to run unvetted.";
      } else if (det.recommended_vram_gb) {
        d = "Hardware profile will be saved as " + Math.round(vramVal || det.recommended_vram_gb) + " GB so \"Fits my rig\" works immediately.";
      }
    }

    kicker.textContent = k;
    title.textContent = h;
    body.textContent = b;
    defBox.hidden = !d;
    defBox.textContent = d;
    warnBox.hidden = !w;
    warnBox.textContent = w;
  }

  async function loadSetupWizard() {
    const seq = ++wizScanSeq;
    setWizardScanning();
    let data;
    try {
      data = await fetchSetupWithTimeout();
    } catch (err) {
      if (seq !== wizScanSeq) return;
      setWizardScanError((err && err.message) || "unknown error");
      toast("Failed to load setup: " + ((err && err.message) || "unknown error"));
      return;
    }
    if (seq !== wizScanSeq) return;
    try {
      const cfg = (data && data.config) || {};
      const det = (data && data.detected) || null;
      if (!det || typeof det !== "object") throw new Error("the daemon returned no hardware info");
      state.setupDetected = det;
      // Render the hardware/drive scan first so a problem filling any form field
      // can never leave the detected card stuck on "Scanning…".
      try {
        renderWizardDetectedCard(det);
      } catch (renderErr) {
        setWizardScanError("could not display the scan result (" + renderErr.message + ")");
      }
      const isFirstRun = cfg.setup_completed === false;

      if (isFirstRun && !state.firstRunSkipped) {
        setFirstRunMode(true);
      } else {
        setFirstRunMode(false);
      }

      const defaultLayout = isFirstRun ? (det.detected_layout || cfg.storage_layout || "single_drive") : (cfg.storage_layout || "two_tier");
      $("#wiz-layout").value = defaultLayout;
      $("#wiz-staging").value = cfg.staging_dir || "";
      $("#wiz-weights").value = cfg.weights_library_dir || "";
      $("#wiz-tools").value = cfg.tools_library_dir || "";
      if ($("#wiz-datasets")) $("#wiz-datasets").value = cfg.datasets_library_dir || "";

      if (isFirstRun) {
        const q = recommendedQuotasFromDetected(det);
        $("#wiz-vram").value = Math.round(det.recommended_vram_gb || cfg.rig_vram_gb || 16);
        $("#wiz-nvme-quota").value = q.stagingQuota;
        $("#wiz-free-floor").value = q.freeFloor;
      } else {
        $("#wiz-vram").value = cfg.rig_vram_gb || Math.round(det.recommended_vram_gb || 16);
        $("#wiz-nvme-quota").value = cfg.nvme_seeding_quota_gb || 500;
        $("#wiz-free-floor").value = cfg.archive_free_floor_gb || 200;
      }

      $("#wiz-vetting").checked = cfg.vetting_enabled !== false;
      $("#wiz-giveback").checked = !!cfg.give_back_enabled;
      $("#wiz-vetting-phrase-wrap").hidden = $("#wiz-vetting").checked;
      if ($("#wiz-vetting-warn")) $("#wiz-vetting-warn").hidden = $("#wiz-vetting").checked;
      if ($("#wiz-restart-banner")) $("#wiz-restart-banner").hidden = true;

      syncWizardLayoutVisibility();
      setWizardStep(1);
    } catch (err) {
      if (!state.setupDetected) setWizardScanError((err && err.message) || "unknown error");
      toast("Failed to load setup: " + err.message);
    }
  }

  function setWizardStep(n) {
    state.wizardStep = Math.max(1, Math.min(4, n));
    $("#wiz-step-label").textContent = "Step " + state.wizardStep + " of 4";
    $$("[data-wiz-ind]").forEach((el) => el.classList.toggle("active", Number(el.dataset.wizInd) === state.wizardStep));
    $$("[data-wiz-step]").forEach((el) => { el.hidden = Number(el.dataset.wizStep) !== state.wizardStep; });
    $("#wiz-prev").disabled = state.wizardStep === 1;
    $("#wiz-next").hidden = state.wizardStep === 4;
    $("#wiz-save").hidden = state.wizardStep !== 4;
    if (state.wizardStep === 4) {
      const layout = $("#wiz-layout").value;
      const isSingle = layout === "single_drive";
      const det = state.setupDetected || {};
      const hwNote = det.gpu_name ? " (" + det.gpu_name + ")" : "";
      let rows = ""
        + "<div>Storage Layout</div><div>" + esc(layout) + "</div>"
        + "<div>Staging Directory</div><div class=\"mono\">" + esc($("#wiz-staging").value) + "</div>";
      if (isSingle) {
        rows += "<div>Archive / Library Mode</div><div>Single Drive (same volume as Staging)</div>";
      } else {
        rows += ""
          + "<div>Models Archive</div><div class=\"mono\">" + esc($("#wiz-weights").value) + "</div>"
          + "<div>Tools Archive</div><div class=\"mono\">" + esc($("#wiz-tools").value) + "</div>"
          + "<div>Datasets Archive</div><div class=\"mono\">" + esc($("#wiz-datasets") ? $("#wiz-datasets").value : "") + "</div>";
      }
      rows += ""
        + "<div>Rig Memory / VRAM</div><div class=\"mono\">" + esc($("#wiz-vram").value) + " GB" + esc(hwNote) + "</div>"
        + "<div>Staging Seeding Quota</div><div class=\"mono\">" + esc($("#wiz-nvme-quota").value) + " GB</div>";
      if (!isSingle) {
        rows += "<div>Archive Free Floor</div><div class=\"mono\">" + esc($("#wiz-free-floor").value) + " GB</div>";
      }
      rows += ""
        + "<div>Malicious-Code Vetting</div><div>" + ($("#wiz-vetting").checked ? "ON (Recommended)" : "OFF (Unvetted Mode)") + "</div>"
        + "<div>Give-Back Seeding</div><div>" + ($("#wiz-giveback").checked ? "ON (Opt-in)" : "OFF") + "</div>";
      $("#wiz-review-kv").innerHTML = rows;
    }
    updateWizardInfo("step" + state.wizardStep);
  }

  /* ---------- Context-Aware & Global Refresh ---------- */
  function setRefreshSpinning(on) {
    state.refreshInFlight = on;
    const btn = $("#btn-refresh");
    if (btn) btn.classList.toggle("spinning", on);
  }

  /* Centered REFRESHING FEEDS… popover over the News grid (non-blocking, aria-live status). */
  function setNewsRefreshing(on) {
    const pop = $("#news-refresh-pop");
    if (pop) pop.hidden = !on;
  }

  async function refreshActiveTab() {
    if (state.refreshInFlight) return;
    setRefreshSpinning(true);
    const newsPop = state.tab === "news";
    if (newsPop) setNewsRefreshing(true);
    try {
      const t = state.tab;
      if (t === "dashboard") {
        ensureSse();
        // Also poll the news feeds so the Dashboard ticker shows the latest stories.
        await api("/v1/news/refresh", { method: "POST" }).catch(() => null);
        await Promise.all([loadHealth(), loadSettings(), loadSwarm(), loadQueue(), loadLibrary(), loadNewsTicker(), loadNews()]);
        setFootStatus("Dashboard synced");
        toast("Dashboard refreshed");
      } else if (t === "search") {
        // Programmatic GitHub AI tools discovery (cooldown-guarded server-side; falls back to cached/starter tools).
        const toolsRes = await api("/v1/tools/refresh", { method: "POST" }).catch(() => null);
        await Promise.all([loadDrops({ live: !!searchQueryValue() }), loadQueue()]);
        const tmsg = "Search synced · " + state.drops.length + " items" + (toolsRes && toolsRes.message ? " · " + toolsRes.message : "");
        setFootStatus(tmsg);
        toast(tmsg);
      } else if (t === "traffic") {
        ensureSse();
        await Promise.all([loadSwarm(), loadSettings()]);
        setFootStatus("Traffic synced · " + state.transfers.length + " transfers");
        toast("Traffic refreshed");
      } else if (t === "library") {
        const res = await api("/v1/library/scan", { method: "POST" });
        await loadLibrary();
        const msg = res.deduped
          ? "Library scan already in flight"
          : "Library scan complete · " + (res.discovered || 0) + " discovered · " + (res.existing || 0) + " existing · " + (res.total || 0) + " total";
        setFootStatus(msg);
        toast(msg);
      } else if (t === "news") {
        const res = await refreshNewsFeeds();
        const msg = res.cached
          ? "News up to date (cached · " + (res.cooldown_remaining_secs || 0) + "s cooldown)"
          : "News refreshed · " + (res.items_added || 0) + " new";
        setFootStatus(msg);
        toast(msg);
      } else if (t === "settings") {
        const [th] = await Promise.all([loadThemes(), loadSettings(), loadNewsFeeds()]);
        const count = (th && th.themes) ? th.themes.length : 0;
        const msg = "Themes rescanned · " + count + " found";
        setFootStatus(msg);
        toast(msg);
      } else {
        await loadSetupWizard();
        setFootStatus("Setup refreshed");
      }
    } catch (err) {
      setFootStatus("Refresh error");
      toast("Refresh failed: " + err.message);
    } finally {
      setRefreshSpinning(false);
      if (newsPop) setNewsRefreshing(false);
    }
  }

  async function refreshGlobal() {
    if (state.refreshInFlight) return;
    setRefreshSpinning(true);
    const newsPop = state.tab === "news";
    if (newsPop) setNewsRefreshing(true);
    try {
      ensureSse();
      const [libRes, newsRes, toolsRes] = await Promise.all([
        api("/v1/library/rescan", { method: "POST" }).catch(() => ({ deduped: false, scanned: 0 })),
        api("/v1/news/refresh", { method: "POST" }).catch(() => ({ cached: true })),
        api("/v1/tools/refresh", { method: "POST" }).catch(() => null),
      ]);
      await Promise.all([
        loadHealth(),
        loadSettings(),
        loadThemes(),
        loadSwarm(),
        loadQueue(),
        loadDrops({ live: false }),
        loadLibrary(),
        loadNews(),
        loadNewsTicker(),
        loadNewsFeeds(),
      ]);
      const parts = ["Global refresh complete"];
      if (newsRes && newsRes.cached) parts.push("news cached");
      if (libRes && libRes.deduped) parts.push("library deduped");
      if (toolsRes && toolsRes.cooldown) parts.push("tools cached");
      else if (toolsRes && typeof toolsRes.tools_in_catalog === "number") parts.push(toolsRes.tools_in_catalog + " tools");
      const msg = parts.join(" · ");
      setFootStatus(msg);
      toast(msg);
    } catch (err) {
      setFootStatus("Global refresh error");
      toast("Global refresh failed: " + err.message);
    } finally {
      setRefreshSpinning(false);
      if (newsPop) setNewsRefreshing(false);
    }
  }

  /* ---------- SSE Live Events ---------- */
  function ensureSse() {
    if (state.sse && state.sse.readyState !== EventSource.CLOSED) return;
    try {
      const es = new EventSource("/v1/events");
      state.sse = es;
      es.onmessage = (ev) => {
        const raw = ev.data || "";
        if (raw.includes("theme.changed") || raw === "theme:changed") {
          loadThemes().catch(() => {});
          return;
        }
        if (raw.includes("settings.changed") || raw.startsWith("vetting:") || raw === "seed_rules:updated") {
          loadSettings().then(() => { loadNewsTicker().catch(() => {}); loadNews().catch(() => {}); loadNewsFeeds().catch(() => {}); }).catch(() => {});
          return;
        }
        if (raw.startsWith("queue:")) { loadQueue().catch(() => {}); return; }
        if (raw.startsWith("library:")) { loadLibrary().catch(() => {}); return; }
        if (raw.startsWith("quarantine:")) { loadSwarm().catch(() => {}); return; }
        if (raw === "news:refreshed") { loadNews().catch(() => {}); loadNewsTicker().catch(() => {}); return; }
        if (raw === "catalog:synced") { loadDrops({ live: false }).catch(() => {}); return; }
      };
    } catch (_) { /* EventSource unsupported */ }
  }

  // Keep the footer STATUS telemetry (daemon, bandwidth, free disk) fresh on every tab.
  setInterval(() => {
    if (document.hidden) return;
    loadHealth().catch(() => {
      const fd = $("#foot-daemon");
      if (fd) fd.textContent = "offline";
    });
    loadSwarm().catch(() => {});
  }, 10000);

  /* ---------- Spatial Arrow-Key Navigation (universal, geometry-aware) ---------- */
  const NAV_SEL = [
    "a[href]",
    "button:not([disabled])",
    "select:not([disabled])",
    'input:not([disabled]):not([type="hidden"])',
    "textarea:not([disabled])",
    '[role="switch"]:not([disabled])',
    '[role="tab"]:not([disabled])',
    '[tabindex]:not([tabindex="-1"])',
  ].join(", ");
  /* Logical list rows: vertical arrows step row-to-row, horizontal arrows step between the row's controls. */
  const LIST_ROW_SEL = ".trow, .xrow, .rrow, .qcard, .lib-card, .attn .line";
  let selectMenuOpen = false;

  function visible(el) {
    if (!el || el.disabled || el.hidden) return false;
    if (el.closest("[hidden]")) return false;
    if (el.getAttribute("aria-hidden") === "true") return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    return cs.visibility !== "hidden" && cs.display !== "none";
  }

  /* Visually-hidden checkboxes (1px) use their <label class="check"> box for geometry. */
  function navRect(el) {
    if (el.matches('input[type="checkbox"], input[type="radio"]')) {
      const lab = el.closest("label");
      if (lab) {
        const lr = lab.getBoundingClientRect();
        if (lr.width > 0 && lr.height > 0) return lr;
      }
    }
    return el.getBoundingClientRect();
  }

  function navItems() {
    const roots = [$(".tabbar"), $(".screen.active")].filter(Boolean);
    const found = [];
    roots.forEach((root) => {
      if (root.matches(NAV_SEL)) found.push(root);
      $$(NAV_SEL, root).forEach((el) => found.push(el));
    });
    const items = [];
    found.forEach((el) => {
      if (items.includes(el)) return;
      if (el.closest(".modal-backdrop")) return;
      if (el.closest('[aria-hidden="true"]')) return;
      if (el.matches(":disabled")) return;
      if (!visible(el)) return;
      if (el.matches(LIST_ROW_SEL)) {
        const inner = $$(NAV_SEL, el).some((c) => c !== el && !c.matches(":disabled") && visible(c));
        if (inner) return; /* focus the row's own controls instead of the row wrapper */
        el.setAttribute("tabindex", "0");
        el.setAttribute("data-nav-card", "");
      } else if (el.matches(".ltable tbody tr")) {
        return; /* empty-state rows */
      }
      items.push(el);
    });
    return items;
  }

  function listRowOf(el) {
    return el && el.closest ? el.closest(LIST_ROW_SEL) : null;
  }

  function controlsInRow(row, items) {
    return items.filter((c) => row.contains(c)).sort((a, b) => navRect(a).left - navRect(b).left);
  }

  function rowsInPane(row) {
    const parent = row.parentElement;
    if (!parent) return [row];
    return Array.from(parent.children).filter((ch) => ch.matches(LIST_ROW_SEL) && visible(ch));
  }

  function focusNav(el) {
    if (!el) return;
    el.focus({ preventScroll: false });
    if (typeof el.scrollIntoView === "function") el.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  /* Land on el; top tabs / subtabs / settings sections activate as focus moves onto them. */
  function landNav(el) {
    if (!el) return;
    if (el.classList.contains("ftab") && el.dataset.go) {
      if (state.tab !== el.dataset.go) go(el.dataset.go);
      const again = navItems().find((x) => x.classList.contains("ftab") && x.dataset.go === el.dataset.go);
      focusNav(again || el);
      return;
    }
    if ((el.classList.contains("subtab") || el.classList.contains("set-tab")) && el.getAttribute("aria-selected") !== "true") {
      el.click();
      const back = document.contains(el) ? el : null;
      focusNav(back);
      return;
    }
    focusNav(el);
  }

  /* ArrowUp that leaves a tab's content for the top bar always lands on the active tab
     (1 Dashboard … 5 News, or the Settings cog), never the geometrically nearest neighbour. */
  function landUp(el) {
    if (el && el.closest(".tabbar")) {
      const tab = document.querySelector('.tabbar [data-tab="' + state.tab + '"]');
      if (tab && visible(tab)) { focusNav(tab); return; }
    }
    landNav(el);
  }

  function sameBand(a, b) {
    const ra = navRect(a), rb = navRect(b);
    const overlap = Math.min(ra.bottom, rb.bottom) - Math.max(ra.top, rb.top);
    return overlap > Math.min(ra.height, rb.height) * 0.35;
  }

  function nearestSide(cur, dir, pool) {
    const rc = navRect(cur);
    const cx = rc.left + rc.width / 2;
    let best = null, bd = Infinity;
    pool.forEach((el) => {
      if (el === cur || !sameBand(cur, el)) return;
      const r = navRect(el);
      const x = r.left + r.width / 2;
      const d = dir > 0 ? x - cx : cx - x;
      if (d > 2 && d < bd) { bd = d; best = el; }
    });
    return best;
  }

  function nearestVertical(cur, dir, pool, xWeight) {
    const xw = xWeight === undefined ? 1.5 : xWeight;
    const rc = navRect(cur);
    const cx = rc.left + rc.width / 2;
    let best = null, score = Infinity;
    pool.forEach((el) => {
      if (el === cur) return;
      const r = navRect(el);
      const dy = dir > 0 ? r.top - rc.bottom : rc.top - r.bottom;
      const cy = r.top + r.height / 2 - (rc.top + rc.height / 2);
      if ((dir > 0 ? cy : -cy) < 4) return;
      const gap = Math.max(0, dy);
      const overlap = Math.min(rc.right, r.right) - Math.max(rc.left, r.left);
      const dx = overlap > 0 ? 0 : Math.min(Math.abs(r.left - cx), Math.abs(r.right - cx), Math.abs(r.left + r.width / 2 - cx));
      const s = gap * 2 + dx * xw + Math.abs(cy) * 0.25;
      if (s < score) { score = s; best = el; }
    });
    return best;
  }

  /* Enter a list row: first control when coming from above, column-aligned otherwise. */
  function enterRow(row, items, col) {
    const ctrls = controlsInRow(row, items);
    if (!ctrls.length) return false;
    focusNav(ctrls[Math.min(Math.max(col, 0), ctrls.length - 1)]);
    return true;
  }

  function newsGridNav(e, card, items) {
    const cards = items.filter((el) => el.classList.contains("ncard"));
    const idx = cards.indexOf(card);
    if (idx < 0 || !cards.length) return false;
    const key = e.key;
    const top0 = cards[0].getBoundingClientRect().top;
    let cols = 0;
    for (const c of cards) {
      if (Math.abs(c.getBoundingClientRect().top - top0) < 4) cols++;
      else break;
    }
    cols = Math.max(1, cols);
    const last = cards.length - 1;
    if (key === "ArrowRight") { focusNav(cards[Math.min(idx + 1, last)]); return true; }
    if (key === "ArrowLeft") { focusNav(cards[Math.max(idx - 1, 0)]); return true; }
    if (key === "ArrowDown") {
      const t = idx + cols;
      if (t <= last) focusNav(cards[t]);
      else if (Math.floor(idx / cols) < Math.floor(last / cols)) focusNav(cards[last]);
      return true;
    }
    if (key === "ArrowUp") {
      if (idx >= cols) { focusNav(cards[idx - cols]); return true; }
      /* first grid row: fall through to move up to the News controls above */
    }
    return false;
  }

  function moveHorizontal(cur, dir, items) {
    /* Settings left stack: Right enters the active pane, Left stays (no trap). */
    if (cur.classList.contains("set-tab")) {
      if (dir > 0) {
        const pane = $(".set-section:not([hidden])");
        const targets = pane ? items.filter((el) => pane.contains(el)) : [];
        if (targets.length) {
          targets.sort((a, b) => {
            const ra = navRect(a), rb = navRect(b);
            return Math.abs(ra.top - rb.top) > 6 ? ra.top - rb.top : ra.left - rb.left;
          });
          focusNav(targets[0]);
        }
      }
      return;
    }
    const row = listRowOf(cur);
    if (row) {
      const ctrls = controlsInRow(row, items);
      const i = ctrls.indexOf(cur);
      const n = i + dir;
      if (n >= 0 && n < ctrls.length) { focusNav(ctrls[n]); return; }
      /* row edge: hop sideways to a neighbouring pane's row on the same band, if any */
      const side = nearestSide(cur, dir, items.filter((el) => listRowOf(el) && listRowOf(el) !== row));
      if (side) focusNav(side);
      return;
    }
    /* Settings pane: Left from the leftmost control of its band returns to the active section tab. */
    const pane = cur.closest(".set-section");
    if (pane && dir < 0) {
      const left = nearestSide(cur, -1, items.filter((el) => pane.contains(el)));
      if (!left) {
        const tab = $('.set-tab[aria-selected="true"]');
        if (tab) focusNav(tab);
        return;
      }
    }
    const inTop = !!cur.closest(".tabbar");
    const pool = items.filter((el) => !!el.closest(".tabbar") === inTop && !el.classList.contains("ncard"));
    const next = nearestSide(cur, dir, pool);
    if (next) landNav(next);
  }

  function moveVertical(cur, dir, items) {
    /* Settings 01 scrollable Omarchy themes list: step item-by-item, escaping cleanly at edges. */
    if (cur.classList.contains("titem") && cur.closest("#theme-scroll")) {
      const titems = themeListItems();
      const ti = titems.indexOf(cur);
      if (ti >= 0) {
        const nextIdx = ti + dir;
        if (nextIdx >= 0 && nextIdx < titems.length) {
          const next = titems[nextIdx];
          next.focus({ preventScroll: true });
          next.scrollIntoView({ block: "nearest" });
          previewTheme(next.dataset.themePick);
          updateFooterHints();
          return;
        }
        const out = dir > 0
          ? $(".fallbacks .theme-opt")
          : ($('#theme-filter-row .theme-filter-pill[data-theme-filter="' + themeTypeFilter + '"]') || $(".theme-opt.follow"));
        if (out) {
          out.focus({ preventScroll: true });
          out.scrollIntoView({ block: "nearest" });
          previewTheme(out.dataset.themePick);
          updateFooterHints();
          return;
        }
      }
    }

    /* Settings left stack: Up/Down walks 01 → 07 and activates each section. */
    if (cur.classList.contains("set-tab")) {
      const tabs = items.filter((el) => el.classList.contains("set-tab"));
      const i = tabs.indexOf(cur);
      const n = i + dir;
      if (n >= 0 && n < tabs.length) { landNav(tabs[n]); return; }
      if (dir < 0) {
        const top = nearestVertical(cur, -1, items.filter((el) => el.closest(".tabbar")));
        if (top) landUp(top);
      }
      return;
    }

    const row = listRowOf(cur);
    if (row) {
      const rows = rowsInPane(row);
      const ri = rows.indexOf(row);
      const col = Math.max(0, controlsInRow(row, items).indexOf(cur));
      const ni = ri + dir;
      if (ri >= 0 && ni >= 0 && ni < rows.length) {
        if (enterRow(rows[ni], items, col)) return;
      }
      if (dir < 0) {
        const above = nearestVertical(cur, -1, items.filter((el) => !listRowOf(el)));
        if (above) landUp(above);
        return;
      }
      const pane = row.parentElement;
      const pr = pane ? pane.getBoundingClientRect() : navRect(row);
      const below = nearestVertical(cur, 1, items.filter((el) => {
        if (listRowOf(el) === row || row.contains(el)) return false;
        const op = listRowOf(el) ? listRowOf(el).parentElement : null;
        if (op && pane && op !== pane) {
          const or = op.getBoundingClientRect();
          /* skip a side-by-side pane (e.g. Uploads next to Downloads) */
          if (Math.min(pr.bottom, or.bottom) - Math.max(pr.top, or.top) > 8 && (or.left >= pr.right - 2 || or.right <= pr.left + 2)) return false;
        }
        return navRect(el).top >= pr.bottom - 2 || !op;
      }));
      if (below) {
        const brow = listRowOf(below);
        if (brow) enterRow(brow, items, col);
        else landNav(below);
      }
      return;
    }

    let pool = items.filter((el) => el !== cur);
    let target = null;
    if (cur.closest(".set-section")) {
      /* inside a settings pane, vertical moves stay in the pane (Left returns to the stack);
         only leave upward to the top bar when nothing in the pane is above. */
      const pane = cur.closest(".set-section");
      target = nearestVertical(cur, dir, pool.filter((el) => pane.contains(el)), 0.3);
      if (!target && dir < 0) target = nearestVertical(cur, dir, pool.filter((el) => el.closest(".tabbar")));
    } else {
      target = nearestVertical(cur, dir, pool);
    }
    if (!target) return;
    const trow = listRowOf(target);
    if (trow && dir > 0) {
      const rows = rowsInPane(trow);
      if (enterRow(rows[0] || trow, items, 0)) return;
    }
    if (target.classList.contains("ncard") && dir > 0) {
      const cards = items.filter((el) => el.classList.contains("ncard"));
      focusNav(cards[0] || target);
      return;
    }
    if (dir < 0 && !cur.closest(".tabbar")) { landUp(target); return; }
    landNav(target);
  }

  function focusThemeOption(el) {
    if (!el) return false;
    el.focus({ preventScroll: true });
    el.scrollIntoView({ block: "nearest" });
    if (el.dataset.themePick) previewTheme(el.dataset.themePick);
    updateFooterHints();
    return true;
  }

  /* Inside Built-in Fallbacks: →/↓ step to the next fallback, ← steps back; ← on the first
     fallback (Dark) exits to the 01 side tab; ↑ from any fallback returns to the roving
     discovered theme item. */
  function fallbackNav(key, cur) {
    const fbs = $$(".fallbacks .theme-opt");
    const i = fbs.indexOf(cur);
    if (i < 0) return false;
    if (key === "ArrowRight" || key === "ArrowDown") {
      if (i < fbs.length - 1) focusThemeOption(fbs[i + 1]);
      return true;
    }
    if (key === "ArrowLeft") {
      if (i > 0) { focusThemeOption(fbs[i - 1]); return true; }
      const tab = $('.set-tab[aria-selected="true"]');
      if (tab) focusNav(tab);
      return true;
    }
    if (key === "ArrowUp") {
      const list = themeListItems();
      const back = list.find((el) => el.getAttribute("tabindex") === "0") || list[list.length - 1] || $(".theme-opt.follow");
      if (back) focusThemeOption(back);
      return true;
    }
    return false;
  }

  function spatialNav(e) {
    const key = e.key;
    const items = navItems();
    if (!items.length) return;
    const active = document.activeElement;
    let cur = null;
    if (active && active !== document.body) {
      cur = items.find((el) => el === active) || null;
      if (!cur) {
        const row = listRowOf(active);
        if (row) cur = controlsInRow(row, items)[0] || null;
      }
      if (!cur) cur = items.find((el) => el.contains(active)) || null;
    }
    e.preventDefault();
    if (!cur) {
      const screen = $(".screen.active");
      const inScreen = items.filter((el) => screen && screen.contains(el));
      const target = key === "ArrowUp" ? items[0] : (inScreen[0] || items[0]);
      landNav(target);
      return;
    }
    if (cur.classList.contains("ncard") && newsGridNav(e, cur, items)) return;
    /* Settings 01 Built-in Fallbacks: explicit, layout-independent navigation so →/Tab/↓ entry
       from the discovered theme list all behave identically (clipped list items scrolled out of
       #theme-scroll must never steal ←/→/↑ from the fallbacks). */
    if (cur.closest(".fallbacks") && fallbackNav(key, cur)) return;
    /* Settings: ArrowDown from anywhere in the top bar lands on the active left-stack section
       (01–07), falling back to 01, instead of jumping into the right-hand content pane. */
    if (key === "ArrowDown" && state.tab === "settings" && cur.closest(".tabbar")) {
      const tabs = items.filter((el) => el.classList.contains("set-tab"));
      const target = tabs.find((el) => el.getAttribute("aria-selected") === "true") || tabs[0];
      if (target) { focusNav(target); return; }
    }
    if (key === "ArrowLeft" || key === "ArrowRight") {
      moveHorizontal(cur, key === "ArrowRight" ? 1 : -1, items);
      return;
    }
    moveVertical(cur, key === "ArrowDown" ? 1 : -1, items);
  }

  /* ---------- Settings direct editing (DBS-41) ---------- */
  const SETTINGS_FORMS = {
    storage: {
      form: "#form-storage", status: "#status-storage",
      fields: {
        storage_mode: "#set-storage-mode",
        separate_tools_dir: "#set-separate-tools",
        separate_datasets_dir: "#set-separate-datasets",
        staging_dir: "#set-staging",
        quarantine_dir: "#set-quarantine",
        state_dir: "#set-state",
        weights_library_dir: "#set-weights",
        tools_library_dir: "#set-tools",
        datasets_library_dir: "#set-datasets",
        nvme_seeding_quota_gb: "#set-nvme-quota",
        archive_free_floor_gb: "#set-free-floor",
        rig_vram_gb: "#set-vram",
      },
      numbers: ["nvme_seeding_quota_gb", "archive_free_floor_gb", "rig_vram_gb"],
      label: "Storage & Paths",
    },
    daemon: {
      form: "#form-daemon", status: "#status-daemon",
      fields: {
        bind_addrs: "#set-bind-addrs",
        bind_interface: "#set-bind-interface",
        bt_listen_port: "#set-bt-listen-port",
        bt_upnp_enabled: "#set-bt-upnp-enabled",
        omarchy_theme_dir: "#set-omarchy-dir",
      },
      numbers: ["bt_listen_port"],
      label: "Daemon settings",
    },
  };
  const settingsDirty = {};
  let daemonTrackersDraft = [];

  function trackerScheme(url) {
    if (url.startsWith("udp://")) return "UDP";
    if (url.startsWith("https://")) return "HTTPS";
    if (url.startsWith("http://")) return "HTTP";
    if (url.startsWith("wss://")) return "WSS";
    return "URL";
  }

  function validateTrackerUrlClient(raw) {
    const t = String(raw || "").trim();
    if (!t) return { ok: false, error: "Enter a tracker URL (udp://, http://, https://, or wss://)." };
    if (/\s/.test(t)) return { ok: false, error: "Tracker URL cannot contain spaces." };
    const m = t.match(/^(udp|http|https|wss):\/\/([^/\s]+)/);
    if (!m || !m[2] || m[2].startsWith(":")) {
      return { ok: false, error: "Tracker URL must start with udp://, http://, https://, or wss:// and include a host." };
    }
    return { ok: true, url: t };
  }

  function updateDaemonDirtyUi() {
    const reset = $("#btn-reset-daemon");
    if (reset) reset.hidden = !settingsDirty.daemon;
  }

  function markDaemonDirty() {
    settingsDirty.daemon = true;
    setSettingsStatus("daemon", "Unsaved changes · Save to Apply", "warn");
    updateDaemonDirtyUi();
  }

  function renderTrackersSettings() {
    const listEl = $("#settings-trackers-list");
    const sumEl = $("#settings-trackers-summary");
    if (!listEl) return;
    let activeCount = 0;
    const html = daemonTrackersDraft.map((t, idx) => {
      if (t.enabled) activeCount++;
      const scheme = trackerScheme(t.url);
      let label = t.name || "";
      if (!label) {
        const m = t.url.match(/^[a-z]+:\/\/([^/:]+)/);
        label = m ? m[1] : t.url;
      }
      return '<div class="tracker-row' + (t.enabled ? "" : " is-off") + '" data-tracker-idx="' + idx + '">'
        + '<label class="check row-check" title="Enable or disable this tracker"><input type="checkbox" data-tracker-toggle="' + idx + '"' + (t.enabled ? " checked" : "") + ' aria-label="Enable ' + esc(label) + '"><span class="box"></span></label>'
        + '<div class="tracker-main">'
          + '<div class="tracker-title-line">'
            + '<span class="tracker-scheme">' + esc(scheme) + "</span>"
            + '<span class="tname">' + esc(label) + "</span>"
            + (t.builtin ? "" : '<span class="tracker-scheme">CUSTOM</span>')
          + "</div>"
          + '<div class="turl">' + esc(t.url) + "</div>"
        + "</div>"
        + '<div class="tracker-meta-right">'
          + '<span class="pill ' + (t.enabled ? "ok" : "off") + '">' + (t.enabled ? "■ active" : "□ off") + "</span>"
          + (t.builtin ? "" : '<button class="btn danger row-remove-btn" type="button" data-tracker-remove="' + idx + '" aria-label="Remove ' + esc(label) + '">Remove</button>')
        + "</div>"
        + "</div>";
    }).join("");
    if (sumEl) sumEl.textContent = activeCount + " active / " + daemonTrackersDraft.length + " total";
    listEl.innerHTML = html || '<div class="empty-state">No trackers configured. Add one below.</div>';
  }

  function syncStorageModeUi() {
    const modeEl = $("#set-storage-mode");
    const sepEl = $("#set-separate-tools");
    if (!modeEl || !sepEl) return;
    const archiveOff = modeEl.value === "staging_only";
    const toolsOff = archiveOff || !sepEl.checked;
    const sepDsEl = $("#set-separate-datasets");
    const datasetsOff = archiveOff || !(sepDsEl && sepDsEl.checked);

    const setDisabledGroup = (wrapId, inputId, disabled) => {
      const wrap = $(wrapId);
      const inp = $(inputId);
      if (wrap) wrap.classList.toggle("is-disabled", disabled);
      if (inp) inp.disabled = disabled;
      const browse = document.querySelector('.browse-btn[data-browse-for="' + inputId.slice(1) + '"]');
      if (browse) browse.disabled = disabled;
    };

    setDisabledGroup("#set-weights-wrap", "#set-weights", archiveOff);
    setDisabledGroup("#set-free-floor-wrap", "#set-free-floor", archiveOff);
    setDisabledGroup("#set-tools-wrap", "#set-tools", toolsOff);
    setDisabledGroup("#set-datasets-wrap", "#set-datasets", datasetsOff);

    const sepWrap = $("#set-separate-tools-wrap");
    const sepHint = $("#set-separate-tools-hint");
    if (sepWrap) sepWrap.classList.toggle("is-disabled", archiveOff);
    sepEl.disabled = archiveOff;
    const sepDsWrap = $("#set-separate-datasets-wrap");
    if (sepDsWrap) sepDsWrap.classList.toggle("is-disabled", archiveOff);
    if (sepDsEl) sepDsEl.disabled = archiveOff;
    if (sepHint) sepHint.textContent = archiveOff ? "(disabled while Staging Only is selected)" : "";
  }

  function fillSettingsForms(force) {
    if (!state.settings) return;
    const cfg = state.settings.config || {};
    Object.keys(SETTINGS_FORMS).forEach((name) => {
      const spec = SETTINGS_FORMS[name];
      if (!$(spec.form)) return;
      if (settingsDirty[name] && !force) return; /* don't clobber unsaved edits on background refresh */
      Object.keys(spec.fields).forEach((key) => {
        const el = $(spec.fields[key]);
        if (!el) return;
        let v = cfg[key];
        if (key === "storage_mode") {
          v = !cfg.archive_enabled ? "staging_only" : (cfg.storage_layout === "single_drive" ? "single_drive" : "two_tier");
        }
        if (key === "bind_addrs") v = (cfg.bind_addrs || []).join(", ");
        if (key === "bind_interface") v = cfg.bind_interface || "";
        if (el.type === "checkbox") el.checked = !!v;
        else el.value = v === undefined || v === null ? "" : String(v);
      });
      if (name === "daemon") {
        const resolved = state.settings.resolved_trackers || [];
        daemonTrackersDraft = resolved.map((t) => ({
          url: t.url,
          name: t.name || null,
          enabled: !!t.enabled,
          builtin: !!t.builtin,
        }));
        renderTrackersSettings();
      }
      settingsDirty[name] = false;
      if (name === "storage") { updateStorageDirtyUi(); syncStorageModeUi(); }
      if (name === "daemon") updateDaemonDirtyUi();
    });
  }

  function setSettingsStatus(name, text, kind) {
    const el = $(SETTINGS_FORMS[name].status);
    if (!el) return;
    el.textContent = text || "";
    el.className = "set-status" + (kind ? " " + kind : "");
  }

  function readSettingsForm(name) {
    const spec = SETTINGS_FORMS[name];
    const body = {};
    Object.keys(spec.fields).forEach((key) => {
      const el = $(spec.fields[key]);
      if (!el) return;
      if (key === "storage_mode") {
        if (el.value === "staging_only") {
          body.storage_layout = "single_drive";
          body.archive_enabled = false;
        } else if (el.value === "single_drive") {
          body.storage_layout = "single_drive";
          body.archive_enabled = true;
        } else {
          body.storage_layout = "two_tier";
          body.archive_enabled = true;
        }
      } else if (el.type === "checkbox") {
        body[key] = el.checked;
      } else if (key === "bind_addrs") {
        body[key] = el.value.split(",").map((x) => x.trim()).filter(Boolean);
      } else if ((spec.numbers || []).includes(key)) {
        body[key] = el.value.trim() === "" ? -1 : Number(el.value);
      } else {
        body[key] = el.value;
      }
    });
    if (name === "daemon") {
      body.trackers = daemonTrackersDraft.map((t) => ({
        url: t.url,
        name: t.name || null,
        enabled: !!t.enabled,
        builtin: !!t.builtin,
      }));
    }
    return body;
  }

  async function saveSettingsForm(name) {
    const spec = SETTINGS_FORMS[name];
    setSettingsStatus(name, "Saving…", "");
    try {
      const res = await api("/v1/settings", { method: "POST", body: JSON.stringify(readSettingsForm(name)) });
      settingsDirty[name] = false;
      if (name === "storage") updateStorageDirtyUi();
      if (name === "daemon") updateDaemonDirtyUi();
      await Promise.all([loadSettings(), loadHealth()]);
      fillSettingsForms(true);
      const restart = (res && res.restart_required) || [];
      let msg = "Saved to config.toml";
      const createdDirs = (res && Array.isArray(res.created_dirs)) ? res.created_dirs : [];
      if (name === "storage" && createdDirs.length) {
        msg += " \u00b7 created " + createdDirs.join(", ");
      }
      if (restart.length) {
        const fields = restart.map((r) => r.field).join(", ");
        msg += " · restart for: " + fields;
        showSettingsRestartBanner(fields);
      }
      setSettingsStatus(name, "✓ " + msg, restart.length ? "warn" : "ok");
      toast(spec.label + " saved to config.toml");
      if (name === "appearance") loadThemes().catch(() => {});
    } catch (err) {
      setSettingsStatus(name, "✕ Not saved: " + err.message, "err");
      toast(spec.label + " not saved: " + err.message);
    }
  }

  function bindSettingsForms() {
    Object.keys(SETTINGS_FORMS).forEach((name) => {
      const spec = SETTINGS_FORMS[name];
      const form = $(spec.form);
      if (!form) return;
      const markDirty = (e) => {
        // Ignore typing in the Add Tracker inputs until user clicks Add Tracker
        if (e && e.target && (e.target.id === "add-tracker-url" || e.target.id === "add-tracker-name")) return;
        settingsDirty[name] = true;
        setSettingsStatus(name, "Unsaved changes · Save to Apply", "warn");
        if (name === "storage") { updateStorageDirtyUi(); syncStorageModeUi(); }
        if (name === "daemon") updateDaemonDirtyUi();
      };
      form.addEventListener("input", markDirty);
      form.addEventListener("change", markDirty);
      form.addEventListener("submit", (e) => { e.preventDefault(); saveSettingsForm(name); });
      const reset = $("#btn-reset-" + name);
      if (reset) {
        reset.addEventListener("click", () => {
          fillSettingsForms(true);
          setSettingsStatus(name, "Changes reset", "");
          if (name === "storage") { updateStorageDirtyUi(); syncStorageModeUi(); }
          if (name === "daemon") updateDaemonDirtyUi();
        });
      }
    });

    // Trackers list toggle/remove + Add Tracker in Settings 07
    const tList = $("#settings-trackers-list");
    if (tList) {
      tList.addEventListener("change", (e) => {
        const cb = e.target.closest("input[data-tracker-toggle]");
        if (!cb) return;
        const idx = Number(cb.dataset.trackerToggle);
        if (daemonTrackersDraft[idx]) {
          daemonTrackersDraft[idx].enabled = !!cb.checked;
          renderTrackersSettings();
          markDaemonDirty();
        }
      });
      tList.addEventListener("click", (e) => {
        const rm = e.target.closest("button[data-tracker-remove]");
        if (!rm) return;
        const idx = Number(rm.dataset.trackerRemove);
        if (daemonTrackersDraft[idx] && !daemonTrackersDraft[idx].builtin) {
          daemonTrackersDraft.splice(idx, 1);
          renderTrackersSettings();
          markDaemonDirty();
        }
      });
    }
    const addTrackerBtn = $("#btn-add-tracker");
    if (addTrackerBtn) {
      addTrackerBtn.addEventListener("click", () => {
        const urlEl = $("#add-tracker-url");
        const nameEl = $("#add-tracker-name");
        const errEl = $("#add-tracker-err");
        if (errEl) errEl.textContent = "";
        const check = validateTrackerUrlClient(urlEl ? urlEl.value : "");
        if (!check.ok) {
          if (errEl) errEl.textContent = check.error;
          return;
        }
        if (daemonTrackersDraft.some((t) => t.url === check.url)) {
          if (errEl) errEl.textContent = "That tracker URL is already in the list.";
          return;
        }
        const label = nameEl ? nameEl.value.trim() : "";
        daemonTrackersDraft.push({
          url: check.url,
          name: label || null,
          enabled: true,
          builtin: false,
        });
        if (urlEl) urlEl.value = "";
        if (nameEl) nameEl.value = "";
        renderTrackersSettings();
        markDaemonDirty();
      });
    }

    // News Feeds toggle/remove + Add Feed + Save/Reset in Settings 06
    const fList = $("#settings-feeds-list");
    if (fList) {
      fList.addEventListener("change", (e) => {
        const cb = e.target.closest("input[data-feed-toggle]");
        if (!cb || !newsFeedsDraft) return;
        const id = cb.dataset.feedToggle;
        const f = newsFeedsDraft.feeds.find((x) => x.id === id);
        if (f) {
          f.enabled = !!cb.checked;
          settingsDirty.news = true;
          updateNewsDirtyUi();
          setNewsStatus("Unsaved changes · Save to Apply", "warn");
          renderNewsFeedsDraft();
        }
      });
      fList.addEventListener("click", (e) => {
        const rm = e.target.closest("button[data-feed-remove]");
        if (!rm || !newsFeedsDraft) return;
        const id = rm.dataset.feedRemove;
        const idx = newsFeedsDraft.feeds.findIndex((x) => x.id === id && !x.builtin);
        if (idx >= 0) {
          newsFeedsDraft.feeds.splice(idx, 1);
          settingsDirty.news = true;
          updateNewsDirtyUi();
          setNewsStatus("Unsaved changes · Save to Apply", "warn");
          renderNewsFeedsDraft();
        }
      });
    }
    const addFeedBtn = $("#btn-add-feed");
    if (addFeedBtn) {
      addFeedBtn.addEventListener("click", () => {
        const errEl = $("#add-feed-err");
        if (errEl) errEl.textContent = "";
        const name = ($("#add-feed-name") ? $("#add-feed-name").value : "").trim();
        const url = ($("#add-feed-url") ? $("#add-feed-url").value : "").trim();
        const kind = $("#add-feed-kind") ? $("#add-feed-kind").value : "models";
        const format = $("#add-feed-format") ? $("#add-feed-format").value : "auto";
        const interval = Number($("#add-feed-interval") ? $("#add-feed-interval").value : 60);
        if (!name) {
          if (errEl) errEl.textContent = "Enter a feed name.";
          return;
        }
        if (!/^https?:\/\/[^/\s]+/.test(url) || /\s/.test(url)) {
          if (errEl) errEl.textContent = "Feed URL must start with http:// or https:// and include a host.";
          return;
        }
        if (!Number.isFinite(interval) || interval < 5 || interval > 1440) {
          if (errEl) errEl.textContent = "Poll interval must be between 5 and 1440 minutes.";
          return;
        }
        if (!newsFeedsDraft) newsFeedsDraft = { policy_enabled: false, feeds: [] };
        if (newsFeedsDraft.feeds.some((f) => f.url === url)) {
          if (errEl) errEl.textContent = "That feed URL is already configured.";
          return;
        }
        const slug = "custom-" + name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") + "-" + (Date.now() % 10000);
        newsFeedsDraft.feeds.push({
          id: slug,
          name,
          url,
          kind,
          format,
          enabled: true,
          active: true,
          builtin: false,
          poll_interval_minutes: Math.round(interval),
          status: "pending",
          last_updated_ts: null,
          last_error: null,
          last_items: 0,
        });
        if ($("#add-feed-name")) $("#add-feed-name").value = "";
        if ($("#add-feed-url")) $("#add-feed-url").value = "";
        settingsDirty.news = true;
        updateNewsDirtyUi();
        setNewsStatus("Unsaved changes · Save to Apply", "warn");
        renderNewsFeedsDraft();
      });
    }
    const saveNewsBtn = $("#btn-save-news");
    if (saveNewsBtn) saveNewsBtn.addEventListener("click", () => saveNewsFeedsSettings());
    const resetNewsBtn = $("#btn-reset-news");
    if (resetNewsBtn) {
      resetNewsBtn.addEventListener("click", () => {
        settingsDirty.news = false;
        newsFeedsDraft = cloneNewsFeedsDraft(newsFeedsServer);
        updateNewsDirtyUi();
        setNewsStatus("Changes reset", "");
        renderNewsFeedsDraft();
      });
    }
  }

  /* ---------- Context-aware footer HINTS (DBS-41 polish) ---------- */
  function hintParts(parts) {
    return parts.map((p) => {
      const i = p.indexOf(" ");
      if (i < 0) return "<kbd>" + esc(p) + "</kbd>";
      return "<kbd>" + esc(p.slice(0, i)) + "</kbd> " + esc(p.slice(i + 1));
    }).join(" · ");
  }


  /* ---------- Settings 02 · Dual-Pool Widget Editor (Drag & Drop + Omarchy Keyboard Nav) ---------- */
  const stagedWidgets = {
    dashboard_vitals: DEFAULT_DASHBOARD_VITALS.slice(),
    footer_widgets: DEFAULT_FOOTER_WIDGETS.slice(),
    dirty: false,
  };
  let dragWidget = null;

  function arraysEqual(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
  }

  function updateWidgetDirtyUi(msg, tone) {
    const savedV = activeDashboardVitals();
    const savedF = activeFooterWidgets();
    stagedWidgets.dirty = !arraysEqual(stagedWidgets.dashboard_vitals, savedV)
      || !arraysEqual(stagedWidgets.footer_widgets, savedF);
    const resetBtn = $("#btn-reset-widgets");
    if (resetBtn) resetBtn.hidden = !stagedWidgets.dirty;
    const statusEl = $("#status-widgets");
    if (statusEl) {
      if (msg !== undefined) {
        statusEl.textContent = msg;
        statusEl.className = "set-status" + (tone ? " " + tone : "");
      } else if (stagedWidgets.dirty) {
        statusEl.textContent = "Unsaved changes · Save to Apply";
        statusEl.className = "set-status warn";
      } else {
        statusEl.textContent = "";
        statusEl.className = "set-status";
      }
    }
  }

  function syncStagedWidgetsFromSettings(force) {
    if (stagedWidgets.dirty && !force) return;
    stagedWidgets.dashboard_vitals = activeDashboardVitals().slice();
    stagedWidgets.footer_widgets = activeFooterWidgets().slice();
    stagedWidgets.dirty = false;
    renderWidgetPools(null);
    updateWidgetDirtyUi("", "");
  }

  function widgetPreviewContent(target, v) {
    if (target === "footer_widgets") {
      return '<span class="fw-lbl">' + esc(v.shortLabel) + '</span>'
        + '<span class="fw-val">' + v.footerHtml + '</span>';
    }
    const meter = typeof v.meterPct === "number"
      ? '<div class="meter"><i style="width:' + v.meterPct.toFixed(1) + '%"></i></div>' : "";
    return '<div class="lbl">' + esc(v.label) + '</div>'
      + '<div class="val' + (v.valClass ? " " + v.valClass : "") + '"'
      + (v.valStyle ? ' style="' + v.valStyle + '"' : "") + '>' + v.valHtml + '</div>'
      + meter + '<div class="sub">' + esc(v.subText) + '</div>';
  }

  /* Update live values in place so polling does not interrupt keyboard focus or dragging. */
  function refreshWidgetPreviewValues(telemetry) {
    const section = $('.set-section[data-set="dashboard"]');
    if (!section) return;
    const items = $$(".witem", section);
    if (!items.length) return;
    const t = telemetry || getWidgetTelemetry();
    items.forEach((item) => {
      const preview = item.querySelector(".witem-preview");
      if (!preview) return;
      const html = widgetPreviewContent(item.dataset.target, buildWidgetView(item.dataset.widgetId, t));
      if (preview.innerHTML !== html) preview.innerHTML = html;
    });
  }

  function renderWidgetPoolTarget(target) {
    const activeIds = stagedWidgets[target] || [];
    const activeSet = new Set(activeIds);
    const availIds = WIDGET_CATALOG.map((w) => w.id).filter((id) => !activeSet.has(id));
    const availEl = document.getElementById("pool-avail-" + target);
    const activeEl = document.getElementById("pool-active-" + target);
    if (!availEl || !activeEl) return;
    const footer = target === "footer_widgets";
    const t = getWidgetTelemetry();
    document.getElementById("count-" + target).textContent = activeIds.length + " active";
    document.getElementById("avail-count-" + target).textContent = String(availIds.length);
    document.getElementById("active-count-" + target).textContent = String(activeIds.length);

    const draw = (el, ids, active) => {
      if (!footer) {
        el.dataset.count = String(ids.length);
        el.style.gridTemplateColumns = active && ids.length > 0 && ids.length <= 5
          ? "repeat(" + ids.length + ", minmax(0, 1fr))" : "";
      }
      if (!ids.length) {
        el.classList.add("is-empty");
        el.innerHTML = '<div class="wpool-empty">' + (active
          ? "No active widgets — drag one up from Available, or focus one and press Alt+↑."
          : "All 18 widgets are active. Drag a widget down here to remove it.") + '</div>';
        return;
      }
      el.classList.remove("is-empty");
      el.innerHTML = ids.map((id, idx) => {
        const w = WIDGET_BY_ID[id] || { id: id, label: id, category: "" };
        const v = buildWidgetView(id, t);
        const pool = active ? "active" : "available";
        const cls = footer ? "witem foot-widget" : "witem vbox" + (v.extraClass ? " " + v.extraClass : "");
        const aria = active
          ? w.label + " (position " + (idx + 1) + " of " + ids.length + ", Alt+Left/Right to reorder, Alt+Down to remove)"
          : w.label + " (inactive, press Alt+Up or Enter to activate)";
        const button = (act, symbol, label, disabled, extra) =>
          '<button class="witem-btn' + (extra ? " " + extra : "") + '" type="button" tabindex="-1" draggable="false" data-wact="' + act + '"'
          + (disabled ? " disabled" : "") + ' title="' + esc(label) + '" aria-label="' + esc(label) + '">' + symbol + '</button>';
        const actions = active
          ? button("left", "←", "Move " + w.label + " left", idx === 0)
            + button("right", "→", "Move " + w.label + " right", idx === ids.length - 1)
            + button("remove", "×", "Remove " + w.label + " to Available", false, "rm")
          : button("add", "+", "Activate " + w.label, false, "add");
        return '<div class="' + cls + (active ? " is-active" : "") + '" role="option" aria-selected="' + active + '" tabindex="0" draggable="true" aria-describedby="widget-kb-help"'
          + ' data-target="' + esc(target) + '" data-pool="' + pool + '" data-widget-id="' + esc(id) + '"'
          + (active ? ' data-index="' + idx + '"' : "")
          + ' aria-label="' + esc(aria) + '">'
          + '<span class="witem-preview">' + widgetPreviewContent(target, v) + '</span>'
          + '<span class="witem-controls"><span class="witem-meta" aria-hidden="true">'
          + (active ? '<span class="witem-idx">' + (idx + 1) + '</span>' : "")
          + '<span class="witem-cat">' + esc(w.category) + '</span></span>'
          + '<span class="witem-acts">' + actions + '</span></span></div>';
      }).join("");
    };
    draw(activeEl, activeIds, true);
    draw(availEl, availIds, false);
  }

  function renderWidgetPools(focusSpec) {
    renderWidgetPoolTarget("dashboard_vitals");
    renderWidgetPoolTarget("footer_widgets");
    if (focusSpec) {
      let el = null;
      if (focusSpec.id) {
        el = document.querySelector(
          '.witem[data-target="' + focusSpec.target + '"][data-pool="' + focusSpec.pool + '"][data-widget-id="' + focusSpec.id + '"]'
        );
      }
      if (!el && typeof focusSpec.fallbackIdx === "number") {
        const list = $(
          '.witem[data-target="' + focusSpec.target + '"][data-pool="' + focusSpec.pool + '"]'
        );
        if (list.length) el = list[Math.max(0, Math.min(focusSpec.fallbackIdx, list.length - 1))];
      }
      if (!el && focusSpec.altPool) {
        el = document.querySelector(
          '.witem[data-target="' + focusSpec.target + '"][data-pool="' + focusSpec.altPool + '"][data-widget-id="' + focusSpec.id + '"]'
        ) || document.querySelector('.witem[data-target="' + focusSpec.target + '"][data-pool="' + focusSpec.altPool + '"]');
      }
      if (el) {
        el.focus({ preventScroll: true });
        el.scrollIntoView({ block: "nearest" });
        updateFooterHints();
      }
    }
  }

  function activateWidget(target, id, insertIndex) {
    const arr = stagedWidgets[target];
    if (!arr || arr.includes(id)) return;
    if (typeof insertIndex === "number" && insertIndex >= 0 && insertIndex <= arr.length) {
      arr.splice(insertIndex, 0, id);
    } else {
      arr.push(id);
    }
    updateWidgetDirtyUi();
    renderWidgetPools({ target, pool: "active", id });
  }

  function deactivateWidget(target, id, fromKeyboard) {
    const arr = stagedWidgets[target];
    if (!arr) return;
    const idx = arr.indexOf(id);
    if (idx < 0) return;
    arr.splice(idx, 1);
    updateWidgetDirtyUi();
    if (fromKeyboard) {
      renderWidgetPools({ target, pool: "available", id });
    } else {
      renderWidgetPools(null);
    }
  }

  function moveActiveWidget(target, id, delta) {
    const arr = stagedWidgets[target];
    if (!arr) return;
    const idx = arr.indexOf(id);
    const next = idx + delta;
    if (idx < 0 || next < 0 || next >= arr.length) return;
    const tmp = arr[idx];
    arr[idx] = arr[next];
    arr[next] = tmp;
    updateWidgetDirtyUi();
    renderWidgetPools({ target, pool: "active", id });
  }

  function reorderActiveWidgetTo(target, id, destIdx) {
    const arr = stagedWidgets[target];
    if (!arr) return;
    const from = arr.indexOf(id);
    if (from < 0) return;
    arr.splice(from, 1);
    let to = destIdx;
    if (from < destIdx) to -= 1;
    to = Math.max(0, Math.min(to, arr.length));
    arr.splice(to, 0, id);
    updateWidgetDirtyUi();
    renderWidgetPools({ target, pool: "active", id });
  }

  /* Settings 02 controls and pools in their visual top-to-bottom order.
     The sticky Save/Reset header is at the top; the news ticker is below the pools. */
  function widgetSettingsStops() {
    const stops = [];
    const header = [$("#btn-reset-widgets"), $("#btn-save-widgets")].filter(visible);
    if (header.length) stops.push({ items: header, header: true });
    const add = (id, isPool) => {
      const el = document.getElementById(id);
      if (!el) return;
      const items = isPool ? Array.from(el.querySelectorAll(".witem")) : (visible(el) ? [el] : []);
      if (items.length) stops.push({ el: el, items: items, pool: isPool });
    };
    add("btn-defaults-vitals", false);
    add("pool-active-dashboard_vitals", true);
    add("pool-avail-dashboard_vitals", true);
    add("btn-defaults-footer", false);
    add("pool-active-footer_widgets", true);
    add("pool-avail-footer_widgets", true);
    add("sw-show-ticker", false);
    return stops;
  }

  function nextWidgetSettingsStop(source, dir) {
    const stops = widgetSettingsStops();
    const item = source.closest(".witem");
    const pool = item ? item.closest(".wpool-list") : null;
    const i = stops.findIndex((stop) => stop.pool ? stop.el === pool : stop.items.includes(source));
    if (i < 0) return null;
    const stop = stops[i + dir];
    if (!stop) return null;
    let candidates = stop.items;
    if (stop.pool) {
      const tops = candidates.map((el) => el.getBoundingClientRect().top);
      const edge = dir > 0 ? Math.min.apply(null, tops) : Math.max.apply(null, tops);
      candidates = candidates.filter((el, n) => Math.abs(tops[n] - edge) < 4);
    }
    const r = source.getBoundingClientRect();
    const center = r.left + r.width / 2;
    return candidates.reduce((best, el) => {
      const a = el.getBoundingClientRect(), b = best.getBoundingClientRect();
      return Math.abs(a.left + a.width / 2 - center) < Math.abs(b.left + b.width / 2 - center) ? el : best;
    });
  }

  function widgetSettingsControlKey(e) {
    const source = document.activeElement;
    if (!source || anyModalOpen() || e.ctrlKey || e.metaKey || e.altKey) return false;
    if (!["btn-reset-widgets", "btn-save-widgets", "btn-defaults-vitals", "btn-defaults-footer", "sw-show-ticker"].includes(source.id)) return false;
    const key = e.key;
    const letter = !e.shiftKey && ["j", "k", "J", "K"].includes(key);
    if (key !== "ArrowUp" && key !== "ArrowDown" && !letter) return false;
    const dir = key === "ArrowUp" || key.toLowerCase() === "k" ? -1 : 1;
    const next = nextWidgetSettingsStop(source, dir);
    if (!next) {
      if (letter) { e.preventDefault(); return true; }
      return false;
    }
    e.preventDefault();
    next.focus({ preventScroll: true });
    next.scrollIntoView({ block: "nearest", inline: "nearest" });
    updateFooterHints();
    return true;
  }

  function widgetPoolKey(e) {
    const focused = document.activeElement;
    /* Focus can land on a widget's inline ←/→/×/+ button (e.g. after a mouse click);
       treat that as the widget itself so the pool keybinds keep working. */
    const active = focused && focused.closest ? focused.closest(".witem") : null;
    if (!active) return widgetSettingsControlKey(e);
    if (anyModalOpen()) return false;
    const target = active.dataset.target;
    const pool = active.dataset.pool;
    const id = active.dataset.widgetId;
    const key = e.key;
    const done = () => { e.preventDefault(); return true; };

    if (e.ctrlKey || e.metaKey) return false;
    if (e.altKey && !e.shiftKey) {
      if (key === "ArrowUp" && pool === "available") {
        if (!e.repeat) activateWidget(target, id);
        return done();
      }
      if (key === "ArrowDown" && pool === "active") {
        if (!e.repeat) deactivateWidget(target, id, true);
        return done();
      }
    }
    if ((e.altKey && !e.shiftKey) || (e.shiftKey && !e.altKey)) {
      if ((key === "ArrowLeft" || key === "ArrowRight") && pool === "active") {
        moveActiveWidget(target, id, key === "ArrowLeft" ? -1 : 1);
        return done();
      }
      /* Swallow every other Alt+Arrow / Shift+Arrow here so the browser never
         runs Back/Forward history and spatial nav never drops focus onto a
         widget's inline button. Shift+↑/↓ still fall through to row navigation. */
      if (e.altKey && ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(key)) return done();
      if (e.shiftKey && (key === "ArrowLeft" || key === "ArrowRight")) return done();
      if (!(e.shiftKey && (key === "ArrowUp" || key === "ArrowDown"))) return false;
    } else if (e.altKey || e.shiftKey) {
      if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(key)) return done();
      return false;
    }

    if (key === "Enter" || key === " ") {
      if (!e.repeat) {
        if (pool === "available") activateWidget(target, id);
        else deactivateWidget(target, id, true);
      }
      return done();
    }
    if (key === "Delete" || key === "Backspace") {
      /* Available widgets have nothing to remove; still swallow Backspace so it
         can never fall through to the browser. */
      if (pool === "active" && !e.repeat) deactivateWidget(target, id, true);
      return done();
    }

    const current = active.closest(".wpool-list");
    const list = Array.from(current.querySelectorAll(".witem"));
    const idx = list.indexOf(active);
    const focus = (el) => {
      el.focus({ preventScroll: true });
      el.scrollIntoView({ block: "nearest", inline: "nearest" });
      updateFooterHints();
      return done();
    };
    const k = key.toLowerCase();
    if (key === "ArrowLeft" || key === "ArrowRight" || k === "h" || k === "l") {
      const dir = key === "ArrowLeft" || k === "h" ? -1 : 1;
      const next = idx + dir;
      return next >= 0 && next < list.length ? focus(list[next]) : done();
    }
    if (key === "Home" || key === "End") {
      return focus(list[key === "Home" ? 0 : list.length - 1]);
    }
    if (key === "ArrowUp" || key === "ArrowDown" || k === "k" || k === "j") {
      const dir = key === "ArrowUp" || k === "k" ? -1 : 1;
      const rect = active.getBoundingClientRect();
      const center = rect.left + rect.width / 2;
      const rowsOf = (items) => {
        const rows = [];
        items.forEach((el) => {
          const top = el.getBoundingClientRect().top;
          let row = rows.find((r) => Math.abs(r.top - top) < 4);
          if (!row) { row = { top: top, items: [] }; rows.push(row); }
          row.items.push(el);
        });
        return rows.sort((a, b) => a.top - b.top);
      };
      const nearest = (row) => row.items.reduce((best, el) => {
        const r = el.getBoundingClientRect();
        const b = best.getBoundingClientRect();
        return Math.abs(r.left + r.width / 2 - center) < Math.abs(b.left + b.width / 2 - center) ? el : best;
      });
      const rows = rowsOf(list);
      const ri = rows.findIndex((r) => r.items.includes(active));
      if (rows[ri + dir]) return focus(nearest(rows[ri + dir]));
      const nextStop = nextWidgetSettingsStop(active, dir);
      if (nextStop) return focus(nextStop);
      /* ↑/↓ leave Settings 02 through its outer edges; j/k stay put at the boundary. */
      return (key === "ArrowUp" || key === "ArrowDown") ? false : done();
    }
    return false;
  }

  async function saveWidgetSettings() {
    const btn = $("#btn-save-widgets");
    if (btn) btn.disabled = true;
    try {
      const res = await api("/v1/settings", {
        method: "POST",
        body: JSON.stringify({
          dashboard_vitals: stagedWidgets.dashboard_vitals,
          footer_widgets: stagedWidgets.footer_widgets,
        }),
      });
      state.settings = res;
      stagedWidgets.dashboard_vitals = activeDashboardVitals().slice();
      stagedWidgets.footer_widgets = activeFooterWidgets().slice();
      stagedWidgets.dirty = false;
      renderWidgetPools(null);
      applyVitalsConfig();
      updateWidgetDirtyUi("Saved", "ok");
      toast("Dashboard Vitals & Footer widgets saved");
    } catch (err) {
      updateWidgetDirtyUi("Save failed: " + err.message, "err");
      toast("Failed to save widgets: " + err.message);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  function clearWidgetDropHints() {
    $$(".witem.drop-before, .witem.drop-after").forEach((el) => {
      el.classList.remove("drop-before", "drop-after");
    });
    $$(".wpool.drop-over, .wpool-list.drop-over").forEach((el) => el.classList.remove("drop-over"));
  }

  /* Find the horizontal insertion point, including gaps between wrapped rows. */
  function widgetDropTarget(e) {
    if (!dragWidget || !(e.target instanceof Element)) return null;
    const pool = e.target.closest(".wpool");
    const list = pool && pool.querySelector(".wpool-list");
    if (!list || list.dataset.target !== dragWidget.target) return null;
    const items = Array.from(list.querySelectorAll(".witem"));
    let result = { pool: pool, list: list, item: null, before: false, index: items.length };
    if (list.dataset.pool !== "active" || !items.length) return result;
    let best = null;
    let bestScore = Infinity;
    items.forEach((item, idx) => {
      const r = item.getBoundingClientRect();
      const dx = e.clientX < r.left ? r.left - e.clientX : e.clientX > r.right ? e.clientX - r.right : 0;
      const dy = e.clientY < r.top ? r.top - e.clientY : e.clientY > r.bottom ? e.clientY - r.bottom : 0;
      const score = dy * 10000 + dx;
      if (score < bestScore) {
        bestScore = score;
        best = { item: item, idx: idx, r: r };
      }
    });
    result.item = best.item;
    result.before = e.clientX < best.r.left + best.r.width / 2;
    // Dropping into the trailing empty area of the last row appends the widget.
    const last = items[items.length - 1].getBoundingClientRect();
    if (e.clientY > last.bottom || (e.clientY >= last.top && e.clientX > last.right)) {
      result.item = items[items.length - 1];
      result.before = false;
    }
    result.index = items.indexOf(result.item) + (result.before ? 0 : 1);
    return result;
  }

  function bindWidgetEditors() {
    const sec = $('.set-section[data-set="dashboard"]');
    if (!sec) return;

    sec.addEventListener("click", (e) => {
      const actBtn = e.target.closest(".witem-btn");
      if (!actBtn) return;
      const item = actBtn.closest(".witem");
      if (!item) return;
      const target = item.dataset.target;
      const id = item.dataset.widgetId;
      const act = actBtn.dataset.wact;
      if (act === "add") activateWidget(target, id);
      else if (act === "remove") deactivateWidget(target, id, false);
      else if (act === "left") moveActiveWidget(target, id, -1);
      else if (act === "right") moveActiveWidget(target, id, 1);
    });

    sec.addEventListener("dragstart", (e) => {
      const item = e.target.closest(".witem");
      if (!item) return;
      dragWidget = {
        target: item.dataset.target,
        pool: item.dataset.pool,
        id: item.dataset.widgetId,
      };
      item.classList.add("dragging");
      if (e.dataTransfer) {
        e.dataTransfer.effectAllowed = "move";
        e.dataTransfer.setData("text/plain", item.dataset.widgetId);
      }
    });

    sec.addEventListener("dragend", () => {
      $(".witem.dragging").forEach((el) => el.classList.remove("dragging"));
      clearWidgetDropHints();
      dragWidget = null;
    });

    sec.addEventListener("dragover", (e) => {
      const drop = widgetDropTarget(e);
      clearWidgetDropHints();
      if (!drop) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
      drop.pool.classList.add("drop-over");
      if (drop.item && drop.item.dataset.widgetId !== dragWidget.id) {
        drop.item.classList.add(drop.before ? "drop-before" : "drop-after");
      }
    });

    sec.addEventListener("dragleave", (e) => {
      const pool = e.target instanceof Element ? e.target.closest(".wpool") : null;
      if (pool && !pool.contains(e.relatedTarget)) clearWidgetDropHints();
    });

    sec.addEventListener("drop", (e) => {
      if (!dragWidget) return;
      const drop = widgetDropTarget(e);
      if (!drop) return;
      e.preventDefault();
      const target = dragWidget.target;
      const id = dragWidget.id;
      const source = dragWidget.pool;
      dragWidget = null;
      clearWidgetDropHints();
      if (drop.list.dataset.pool === "available") {
        if (source === "active") deactivateWidget(target, id, false);
        return;
      }
      if (source === "available") activateWidget(target, id, drop.index);
      else reorderActiveWidgetTo(target, id, drop.index);
    });

    const saveBtn = $("#btn-save-widgets");
    if (saveBtn) saveBtn.addEventListener("click", saveWidgetSettings);

    const resetBtn = $("#btn-reset-widgets");
    if (resetBtn) resetBtn.addEventListener("click", () => syncStagedWidgetsFromSettings(true));

    const defVitals = $("#btn-defaults-vitals");
    if (defVitals) {
      defVitals.addEventListener("click", () => {
        stagedWidgets.dashboard_vitals = (state.settings && Array.isArray(state.settings.default_dashboard_vitals)
          ? state.settings.default_dashboard_vitals
          : DEFAULT_DASHBOARD_VITALS).slice();
        updateWidgetDirtyUi();
        renderWidgetPools(null);
      });
    }

    const defFooter = $("#btn-defaults-footer");
    if (defFooter) {
      defFooter.addEventListener("click", () => {
        stagedWidgets.footer_widgets = (state.settings && Array.isArray(state.settings.default_footer_widgets)
          ? state.settings.default_footer_widgets
          : DEFAULT_FOOTER_WIDGETS).slice();
        updateWidgetDirtyUi();
        renderWidgetPools(null);
      });
    }
  }

  function footerHintParts(el) {
    if (newsModalOpen()) {
      const a = document.activeElement;
      if (a && a.id === "news-read-more") return a.getAttribute("aria-disabled") === "true"
        ? ["↑↓←→ action", "No source link", "Esc close"] : ["Enter/Space open article", "↑↓←→ action", "Esc close"];
      if (a && a.id === "news-mark-unread") return a.disabled
        ? ["↑↓←→ action", "Already unread", "Esc close"] : ["Enter mark unread", "↑↓←→ action", "Esc close"];
      if (a && a.id === "news-close") return ["↑↓←→ action", "Enter close", "Esc close"];
      return ["↑↓←→ action", "Enter activate", "Esc close"];
    }
    if (folderModalOpen()) {
      const a = document.activeElement;
      if (a && a.id === "folder-select") return ["Enter select folder", "↑↓ folders", "Esc close"];
      if (a && a.classList && a.classList.contains("folder-entry")) return ["Enter open", "↑↓ folders", "Backspace up", "Esc close"];
      return ["Enter activate", "↑↓ folders", "←→ toolbar", "Backspace up", "Esc close"];
    }
    if (keybindsModalOpen()) return ["↑↓ scroll", "PgUp/PgDn jump", "Home/End top/bottom", "Esc close"];
    if (legendModalOpen()) return ["↑↓ scroll", "PgUp/PgDn jump", "Home/End top/bottom", "Esc close"];
    if (anyModalOpen()) return ["Esc close", "Tab/↑↓ move"];
    const tab = state.tab;
    const tabHints = {
      dashboard: ["↑↓ lists", "Enter open"],
      search: ["↑↓ results", "Enter inspect"],
      traffic: ["↑↓ rows", "←→ sub-tabs"],
      library: ["↑↓ rows", "←→ actions"],
      news: ["↑↓←→ cards", "Enter read"],
      settings: ["↑↓ sections", "→ edit pane"],
      onboarding: ["↑↓ fields", "Enter next"],
    };
    if (!el || el === document.body || el === document.documentElement) {
      return (tabHints[tab] || ["↑↓←→ nav"]).concat(["1-5/6 tabs", "r refresh"]);
    }
    if (el.dataset && el.dataset.updateHint) return ["Enter " + el.dataset.updateHint.toLowerCase(), "↑↓←→ move"];
    if (el.id === "update-notes" || el.id === "settings-update-notes") return ["Enter open release notes", "↑↓←→ move"];
    if (el.id === "btn-check-updates") return ["Enter check for updates", "↑↓ fields", "← sections"];
    const hintItem = el.closest ? el.closest(".witem") : null;
    if (hintItem) {
      return hintItem.dataset.pool === "active"
        ? ["←/→/h/l focus", "↑/↓/k/j rows", "Alt/Shift+←→ reorder", "Alt+↓/Enter/Space/Del/Backspace remove", "Ctrl/Cmd+S save"]
        : ["←/→/h/l focus", "↑/↓/k/j rows", "Alt+↑/Enter/Space activate", "Ctrl/Cmd+S save"];
    }
    if (el.id === "btn-defaults-vitals" || el.id === "btn-defaults-footer") {
      return ["↑/↓/k/j move", "Enter/Space reset defaults", "← sections"];
    }
    const tag = el.tagName;
    const type = tag === "INPUT" ? String(el.type || "text").toLowerCase() : "";
    const inSettingsPane = !!el.closest(".set-section");
    if (el.closest(".tabbar")) return ["←→ tabs", "↓ content", "1-5/6 jump"];
    if (el.closest && el.closest(".appearance-head-actions")) return ["Enter activate", "←→ header buttons", "↓ fields", "← sections"];
    if (el.classList.contains("browse-btn")) return ["Enter browse folders", "← path input", "↑↓ fields", "← sections"];
    if (el.id === "btn-save-theme" || el.id === "btn-reset-theme") return ["Enter activate", "←→ header buttons", "↓ themes", "← sections"];
    if (el.classList.contains("set-tab")) return ["↑↓ sections", "→ edit pane", "↑ back to tabs"];
    if (tag === "SELECT") return ["Space/Enter open", "←→↑↓ move"];
    if (tag === "INPUT" && (type === "checkbox" || type === "radio")) return ["Space/Enter toggle", "←→↑↓ move"];
    if (el.classList.contains("switch")) return ["Space/Enter toggle", "←→↑↓ move"];
    if (tag === "TEXTAREA" || el.isContentEditable || (tag === "INPUT" && !/^(button|submit|reset|range|file)$/.test(type))) {
      if (el.closest(".path-row")) return ["Type path", "→ Browse", "↑↓ fields", "Esc exit"];
      if (el.closest(".set-form") || el.closest("#screen-onboarding") || el.id === "vetting-confirm-input") return ["Type value", "↑↓ fields", "Esc exit"];
      return ["Type filter", "↓ results", "Esc exit"];
    }
    if (el.classList.contains("ncard") || el.closest(".ncard")) return ["Enter read", "←→↑↓ grid", "r refresh"];
    if (el.classList && el.classList.contains("news-read-pill")) return ["←→ All/Unread/Read", "Enter apply", "↑↓ categories/cards"];
    if (inSettingsPane) {
      if (el.classList.contains("theme-filter-pill")) return ["←→ filter", "Enter apply", "↓ themes", "Tab themes"];
      if (el.classList.contains("titem") && el.closest("#theme-scroll")) return ["↑↓ theme", "Alt+↑↓ ±10", "→/Tab fallbacks", "Ctrl/Cmd+S save"];
      if (el.matches && el.matches('.theme-opt[data-theme-pick]')) return ["Enter select", "↑↓ preview", "← sections", "Ctrl/Cmd+S save"];
      if (el.classList.contains("tui-opt")) return ["Enter select", "↑↓ switch", "← sections"];
      if (tag === "BUTTON") return ["Enter activate", "↑↓ fields", "← sections"];
      return ["← sections", "↑↓ fields"];
    }
    const row = listRowOf(el);
    if (row || el.closest(".ltable")) {
      if (tab === "library") return ["Enter act", "←→ row actions", "↑↓ rows"];
      if (tab === "search") return ["Enter inspect", "←→ row actions", "↑↓ rows"];
      if (tab === "traffic") return ["Enter inspect", "←→ row actions", "↑↓ rows"];
      return ["Enter open", "←→ row actions", "↑↓ rows"];
    }
    if (el.classList.contains("subtab")) return ["←→ sub-tabs", "Enter select", "↓ rows"];
    if (el.closest("#screen-onboarding")) return ["↑↓ fields", "←→ buttons", "Esc back"];
    return (tabHints[tab] || ["↑↓←→ nav"]).concat(["r refresh"]);
  }

  /* Styled hover/focus tooltips for [data-tip] (legend moved out of the footer). */
  let tipEl = null;
  let tipTarget = null;
  function showTip(target) {
    if (!target) return;
    if (!tipEl) {
      tipEl = document.createElement("div");
      tipEl.className = "omog-tip";
      tipEl.id = "omog-tip";
      tipEl.setAttribute("role", "tooltip");
      tipEl.hidden = true;
      document.body.appendChild(tipEl);
    }
    const text = target.getAttribute("data-tip");
    if (!text) return;
    tipTarget = target;
    tipEl.textContent = text;
    tipEl.hidden = false;
    const r = target.getBoundingClientRect();
    const tw = tipEl.offsetWidth;
    const th = tipEl.offsetHeight;
    let left = r.left + r.width / 2 - tw / 2;
    left = Math.max(6, Math.min(left, window.innerWidth - tw - 6));
    let top = r.top - th - 8;
    if (top < 6) top = r.bottom + 8;
    if (top + th > window.innerHeight - 6) top = Math.max(6, window.innerHeight - th - 6);
    tipEl.style.left = Math.round(left) + "px";
    tipEl.style.top = Math.round(top) + "px";
  }
  function hideTip(target) {
    if (!tipEl) return;
    if (target && tipTarget && target !== tipTarget) return;
    tipEl.hidden = true;
    tipTarget = null;
  }
  function bindTips() {
    const find = (e) => (e.target && e.target.closest ? e.target.closest("[data-tip]") : null);
    document.addEventListener("mouseover", (e) => { const t = find(e); if (t) showTip(t); });
    document.addEventListener("mouseout", (e) => { const t = find(e); if (t) hideTip(t); });
    document.addEventListener("focusin", (e) => { const t = find(e); if (t && t.matches(":focus-visible")) showTip(t); else hideTip(); });
    document.addEventListener("focusout", () => hideTip());
    window.addEventListener("scroll", () => hideTip(), true);
    window.addEventListener("resize", () => hideTip());
  }

  /* DBS-65 · Floating [data-tooltip] popups.
     Rendered once on <body> with position: fixed + z-index 9999, so they are never
     clipped by scroll containers (e.g. #library-list) or painted under adjacent
     cards / the filter bar. Keeps the 0.45s hover/focus show delay, hides at once. */
  const FLOAT_TIP_DELAY = 450;
  let floatTipEl = null;
  let floatTipTarget = null;
  let floatTipTimer = 0;
  function floatTipNode() {
    if (!floatTipEl) {
      floatTipEl = document.createElement("div");
      floatTipEl.id = "omog-float-tip";
      floatTipEl.setAttribute("role", "tooltip");
      floatTipEl.setAttribute("aria-hidden", "true");
      document.body.appendChild(floatTipEl);
    }
    return floatTipEl;
  }
  function placeFloatTip(target) {
    const tip = floatTipNode();
    const r = target.getBoundingClientRect();
    const tw = tip.offsetWidth;
    const th = tip.offsetHeight;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const gap = 8;
    const pad = 6;
    const pos = target.getAttribute("data-tooltip-pos") === "bottom" ? "bottom" : "top";
    const align = target.getAttribute("data-tooltip-align") || "center";
    let top;
    if (pos === "bottom") {
      top = r.bottom + gap;
      if (top + th > vh - pad && r.top - gap - th >= pad) top = r.top - gap - th;
    } else {
      top = r.top - gap - th;
      if (top < pad && r.bottom + gap + th <= vh - pad) top = r.bottom + gap;
    }
    let left;
    if (align === "right") left = r.right - tw;
    else if (align === "left") left = r.left;
    else left = r.left + r.width / 2 - tw / 2;
    left = Math.max(pad, Math.min(left, vw - tw - pad));
    top = Math.max(pad, Math.min(top, vh - th - pad));
    tip.style.left = Math.round(left) + "px";
    tip.style.top = Math.round(top) + "px";
  }
  function showFloatTip(target) {
    const text = target && target.getAttribute("data-tooltip");
    if (!text) return;
    const tip = floatTipNode();
    floatTipTarget = target;
    tip.textContent = text;
    tip.classList.remove("show");
    placeFloatTip(target);
    tip.classList.add("show");
  }
  function hideFloatTip() {
    clearTimeout(floatTipTimer);
    floatTipTimer = 0;
    floatTipTarget = null;
    if (floatTipEl) floatTipEl.classList.remove("show");
  }
  function scheduleFloatTip(target) {
    if (!target || target === floatTipTarget) return;
    hideFloatTip();
    floatTipTimer = setTimeout(() => {
      floatTipTimer = 0;
      if (target.isConnected && (target.matches(":hover") || target.matches(":focus-visible"))) showFloatTip(target);
    }, FLOAT_TIP_DELAY);
  }
  function bindFloatTips() {
    const find = (e) => (e.target && e.target.closest ? e.target.closest("[data-tooltip]") : null);
    document.addEventListener("mouseover", (e) => {
      const t = find(e);
      if (t) scheduleFloatTip(t);
    });
    document.addEventListener("mouseout", (e) => {
      const t = find(e);
      if (!t) return;
      const to = e.relatedTarget;
      if (to && t.contains(to)) return;
      if (t === floatTipTarget || floatTipTimer) {
        if (!(document.activeElement === t && t.matches(":focus-visible"))) hideFloatTip();
      }
    });
    document.addEventListener("focusin", (e) => {
      const t = find(e);
      if (t && t.matches(":focus-visible")) scheduleFloatTip(t);
    });
    document.addEventListener("focusout", (e) => {
      const t = find(e);
      if (t && (t === floatTipTarget || floatTipTimer) && !t.matches(":hover")) hideFloatTip();
    });
    document.addEventListener("pointerdown", () => hideFloatTip(), true);
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") hideFloatTip(); }, true);
    // Focusing a Library row scrolls it into view, which fires a scroll event right
    // after focusin; keep (and reposition) the tooltip while its target is still
    // hovered or keyboard-focused instead of cancelling it.
    const onViewportChange = () => {
      const t = floatTipTarget;
      if (t && floatTipEl && floatTipEl.classList.contains("show") && t.isConnected && (t.matches(":hover") || t.matches(":focus-visible"))) {
        placeFloatTip(t);
        return;
      }
      if (!t && floatTipTimer) return;
      hideFloatTip();
    };
    window.addEventListener("scroll", onViewportChange, true);
    window.addEventListener("resize", onViewportChange);
  }


  function updateFooterHints() {
    const out = $("#foot-hints");
    if (!out) return;
    const active = document.activeElement;
    let parts = footerHintParts(active);
    const saveSec = active && active.closest && state.tab === "settings" && !anyModalOpen() ? active.closest(".set-section") : null;
    if (saveSec && $(".appearance-head-actions .btn.primary", saveSec) && !parts.some((x) => x.includes("Ctrl/Cmd+S"))) {
      parts = parts.concat(["Ctrl/Cmd+S save"]);
    }
    const html = hintParts(parts);
    if (out.innerHTML !== html) out.innerHTML = html;
  }

  function bindFooterHints() {
    document.addEventListener("focusin", () => updateFooterHints());
    document.addEventListener("focusout", () => setTimeout(updateFooterHints, 0));
    window.addEventListener("hashchange", () => setTimeout(updateFooterHints, 0));
    const mo = new MutationObserver(() => updateFooterHints());
    $$(".modal-backdrop").forEach((m) => mo.observe(m, { attributes: true, attributeFilter: ["hidden"] }));
    updateFooterHints();
  }

  /* ---------- Select Folder picker for Settings 03 path fields (DBS-45) ---------- */
  const folderPicker = { targetId: null, label: "", data: null, seq: 0, showHidden: false };

  /* ---------- News Article modal keyboard navigation ----------
     Arrow keys used to be ignored while any modal was open, so focus stayed on ×.
     Inside the News modal, ↑↓←→ walk a ring: × → Mark unread → Read More ↗ → ×. */
  function newsModalOpen() {
    const bd = $("#news-backdrop");
    return !!(bd && !bd.hidden);
  }

  function newsModalRing() {
    return ["news-close", "news-mark-unread", "news-read-more"]
      .map((id) => document.getElementById(id))
      .filter((el) => el && !el.hidden && !el.disabled && !el.closest("[hidden]"));
  }

  /* Returns true when the key was handled by the News modal. */
  function newsModalKey(e) {
    if (!newsModalOpen() || e.altKey || e.ctrlKey || e.metaKey) return false;
    const active = document.activeElement;
    if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key)) {
      const ring = newsModalRing();
      if (!ring.length) return false;
      e.preventDefault();
      const fwd = e.key === "ArrowDown" || e.key === "ArrowRight";
      const i = ring.indexOf(active);
      let n;
      if (i < 0) n = fwd ? 0 : ring.length - 1;
      else n = (i + (fwd ? 1 : -1) + ring.length) % ring.length;
      ring[n].focus({ preventScroll: true });
      updateFooterHints();
      return true;
    }
    // Keep Tab / Shift+Tab inside the modal, walking the same ring.
    if (e.key === "Tab") {
      const ring = newsModalRing();
      if (!ring.length) return false;
      e.preventDefault();
      const i = ring.indexOf(active);
      const n = i < 0 ? 0 : (i + (e.shiftKey ? -1 : 1) + ring.length) % ring.length;
      ring[n].focus({ preventScroll: true });
      updateFooterHints();
      return true;
    }
    // Links don't activate on Space natively; make Read More open on Space too.
    if ((e.key === " " || e.key === "Spacebar") && active && active.id === "news-read-more") {
      e.preventDefault();
      if (active.getAttribute("aria-disabled") !== "true") active.click();
      return true;
    }
    return false;
  }

  /* ---------- About modal keyboard navigation ----------
     ↑↓←→ and Tab walk a closed ring across × and every link inside #about-modal. */
  function aboutModalOpen() {
    const bd = $("#about-backdrop");
    return !!(bd && !bd.hidden);
  }

  function aboutModalRing() {
    const modal = $("#about-modal");
    if (!modal) return [];
    return $$('button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])', modal)
      .filter((el) => !el.hidden && !el.closest("[hidden]"));
  }

  function aboutModalKey(e) {
    if (!aboutModalOpen() || e.altKey || e.ctrlKey || e.metaKey) return false;
    const active = document.activeElement;
    const ring = aboutModalRing();
    if (!ring.length) return false;
    if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key)) {
      e.preventDefault();
      const fwd = e.key === "ArrowDown" || e.key === "ArrowRight";
      const i = ring.indexOf(active);
      const n = i < 0 ? (fwd ? 0 : ring.length - 1) : (i + (fwd ? 1 : -1) + ring.length) % ring.length;
      ring[n].focus({ preventScroll: true });
      ring[n].scrollIntoView({ block: "nearest" });
      updateFooterHints();
      return true;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      const i = ring.indexOf(active);
      const n = i < 0 ? (e.shiftKey ? ring.length - 1 : 0) : (i + (e.shiftKey ? -1 : 1) + ring.length) % ring.length;
      ring[n].focus({ preventScroll: true });
      ring[n].scrollIntoView({ block: "nearest" });
      updateFooterHints();
      return true;
    }
    if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      const target = e.key === "Home" ? ring[0] : ring[ring.length - 1];
      target.focus({ preventScroll: true });
      target.scrollIntoView({ block: "nearest" });
      updateFooterHints();
      return true;
    }
    if ((e.key === " " || e.key === "Spacebar") && active && active.tagName === "A" && active.closest("#about-modal")) {
      e.preventDefault();
      active.click();
      return true;
    }
    return false;
  }

  /* ---------- ? Keybinds modal keyboard scrolling ----------
     Arrow keys used to sit on × while the shortcuts list ran past the modal bottom.
     ↑/↓ scroll the bounded list body, PgUp/PgDn jump ~80% of its height, Home/End go
     to the top/bottom. Esc / ? still close via the shared modal handling. */
  function legendModalOpen() {
    const bd = $("#legend-backdrop");
    return !!(bd && !bd.hidden);
  }
  function legendModalKey(e) {
    if (!legendModalOpen() || e.altKey || e.ctrlKey || e.metaKey) return false;
    const body = $("#legend-modal-body");
    if (!body) return false;
    const step = 64;
    const page = Math.max(160, Math.round(body.clientHeight * 0.85));
    if (e.key === "ArrowDown") { e.preventDefault(); body.scrollBy({ top: step, behavior: "smooth" }); return true; }
    if (e.key === "ArrowUp") { e.preventDefault(); body.scrollBy({ top: -step, behavior: "smooth" }); return true; }
    if (e.key === "PageDown" || e.key === " ") { e.preventDefault(); body.scrollBy({ top: page, behavior: "smooth" }); return true; }
    if (e.key === "PageUp") { e.preventDefault(); body.scrollBy({ top: -page, behavior: "smooth" }); return true; }
    if (e.key === "Home") { e.preventDefault(); body.scrollTo({ top: 0, behavior: "smooth" }); return true; }
    if (e.key === "End") { e.preventDefault(); body.scrollTo({ top: body.scrollHeight, behavior: "smooth" }); return true; }
    return false;
  }

  function keybindsModalOpen() {
    const bd = $("#keybinds-backdrop");
    return !!(bd && !bd.hidden);
  }

  function keybindsModalKey(e) {
    if (!keybindsModalOpen() || e.altKey || e.ctrlKey || e.metaKey) return false;
    const body = $("#keybinds-modal-body");
    if (!body) return false;
    const reduce = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const behavior = reduce ? "auto" : "smooth";
    const page = Math.max(80, Math.round(body.clientHeight * 0.8));
    let top = null;
    if (e.key === "ArrowDown") top = body.scrollTop + 72;
    else if (e.key === "ArrowUp") top = body.scrollTop - 72;
    else if (e.key === "PageDown") top = body.scrollTop + page;
    else if (e.key === "PageUp") top = body.scrollTop - page;
    else if (e.key === "Home") top = 0;
    else if (e.key === "End") top = body.scrollHeight;
    if (top === null) return false;
    e.preventDefault();
    const max = Math.max(0, body.scrollHeight - body.clientHeight);
    body.scrollTo({ top: Math.max(0, Math.min(max, top)), behavior });
    return true;
  }

  function folderModalOpen() {
    const bd = $("#folder-backdrop");
    return !!(bd && !bd.hidden);
  }

  function folderEntries() {
    return $$(".folder-entry", $("#folder-list"));
  }

  function setFolderNotice(text, kind) {
    const el = $("#folder-notice");
    if (!el) return;
    el.textContent = text || "";
    el.hidden = !text;
    el.className = "folder-notice mono" + (kind ? " " + kind : "");
  }

  function renderFolderPicker(data, focusName) {
    folderPicker.data = data;
    const cur = data.current_path || "/";
    $("#folder-title").textContent = "Select Folder · " + folderPicker.label;

    const roots = $("#folder-roots");
    roots.innerHTML = (data.quick_roots || []).map((r) =>
      '<button class="btn" type="button" data-folder-go="' + esc(r.path) + '"'
      + (r.path === cur ? ' aria-current="true"' : "")
      + ' title="' + esc(r.path) + '">' + esc(r.label) + "</button>").join("");

    const up = $("#folder-up");
    up.disabled = !data.parent_path;
    up.dataset.folderGo = data.parent_path || "";

    const crumbs = $("#folder-crumbs");
    const parts = cur.split("/").filter(Boolean);
    let acc = "";
    let html = '<button type="button" data-folder-go="/"' + (parts.length ? "" : ' aria-current="location"') + ' aria-label="/">/</button>';
    parts.forEach((seg, i) => {
      acc += "/" + seg;
      if (i > 0) html += '<span class="sep" aria-hidden="true">/</span>';
      html += '<button type="button" data-folder-go="' + esc(acc) + '"'
        + (i === parts.length - 1 ? ' aria-current="location"' : "")
        + ' title="' + esc(acc) + '">' + esc(seg) + "</button>";
    });
    crumbs.innerHTML = html;

    const notices = [];
    if (data.warning) notices.push(data.warning);
    if (data.fell_back && data.requested_path && data.requested_path !== cur) {
      notices.push("“" + data.requested_path + "” doesn't exist yet · showing nearest folder " + cur);
    }
    setFolderNotice(notices.join(" · "), data.warning ? "err" : "");

    const list = $("#folder-list");
    const entries = data.entries || [];
    if (!entries.length) {
      list.innerHTML = '<div class="folder-empty">' + (data.warning ? "Can't list this folder." : "No subfolders here.") + "</div>";
    } else {
      list.innerHTML = entries.map((en) =>
        '<button class="folder-entry' + (en.readable ? "" : " locked") + '" type="button" role="option" aria-selected="false"'
        + ' data-folder-go="' + esc(en.path) + '" data-folder-name="' + esc(en.name) + '">'
        + '<span class="ficon" aria-hidden="true">▸</span><span class="fname">' + esc(en.name) + "</span>"
        + (en.readable ? "" : '<span class="flock">■ no access</span>')
        + "</button>").join("");
    }
    const curEl = $("#folder-current");
    curEl.textContent = "Selected: " + cur;
    curEl.title = cur;

    let target = null;
    if (focusName) target = folderEntries().find((b) => b.dataset.folderName === focusName) || null;
    if (!target) target = folderEntries()[0] || $("#folder-select");
    if (target) target.focus({ preventScroll: true });
    updateFooterHints();
  }

  async function loadFolder(path, focusName) {
    const seq = ++folderPicker.seq;
    let url = "/v1/fs/dirs?hidden=" + (folderPicker.showHidden ? "1" : "0");
    if (path) url += "&path=" + encodeURIComponent(path);
    try {
      const data = await api(url);
      if (seq !== folderPicker.seq || !folderModalOpen()) return;
      renderFolderPicker(data, focusName);
    } catch (err) {
      if (seq !== folderPicker.seq) return;
      setFolderNotice("Could not list folders: " + err.message, "err");
    }
  }

  function openFolderPicker(btn) {
    const input = document.getElementById(btn.dataset.browseFor);
    if (!input) return;
    folderPicker.targetId = input.id;
    folderPicker.label = btn.dataset.browseLabel || "Folder";
    folderPicker.showHidden = false;
    const hid = $("#folder-show-hidden");
    if (hid) hid.checked = false;
    openBackdrop("folder-backdrop", btn, "#folder-list");
    setFolderNotice("");
    $("#folder-title").textContent = "Select Folder · " + folderPicker.label;
    $("#folder-list").innerHTML = '<div class="folder-empty">Loading folders…</div>';
    loadFolder(input.value.trim(), null);
  }

  function folderUp() {
    const d = folderPicker.data;
    if (!d || !d.parent_path) return;
    const curName = (d.current_path || "").split("/").filter(Boolean).pop() || null;
    loadFolder(d.parent_path, curName);
  }

  function selectFolderForTarget() {
    const d = folderPicker.data;
    const input = folderPicker.targetId ? document.getElementById(folderPicker.targetId) : null;
    if (!d || !input) { closeAnyModal(); return; }
    const changed = input.value !== d.current_path;
    input.value = d.current_path;
    if (changed) {
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    }
    closeAnyModal();
    input.focus({ preventScroll: true });
    try { input.setSelectionRange(input.value.length, input.value.length); } catch (_) { /* ignore */ }
    updateFooterHints();
  }

  function folderStep(dir) {
    const items = folderEntries();
    if (!items.length) return;
    const i = items.indexOf(document.activeElement);
    let n;
    if (i < 0) n = dir > 0 ? 0 : items.length - 1;
    else n = Math.max(0, Math.min(items.length - 1, i + dir));
    items[n].focus({ preventScroll: true });
    items[n].scrollIntoView({ block: "nearest" });
  }

  /* Returns true when the key was handled by the folder picker. */
  function folderModalKey(e) {
    if (!folderModalOpen()) return false;
    const active = document.activeElement;
    const inCheck = active && active.id === "folder-show-hidden";
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      folderStep(e.key === "ArrowDown" ? 1 : -1);
      return true;
    }
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      const ring = [$("#folder-close"), ...$$("#folder-roots button"), $("#folder-up"), ...$$("#folder-crumbs button"), $("#folder-show-hidden"), $("#folder-select")]
        .filter((el) => el && !el.disabled && visible(el));
      const i = ring.indexOf(active);
      if (i >= 0) {
        e.preventDefault();
        const n = Math.max(0, Math.min(ring.length - 1, i + (e.key === "ArrowRight" ? 1 : -1)));
        ring[n].focus({ preventScroll: true });
      } else if (e.key === "ArrowRight" && active && active.classList.contains("folder-entry")) {
        e.preventDefault();
        loadFolder(active.dataset.folderGo, null);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        folderUp();
      }
      return true;
    }
    if (e.key === "Backspace" && !inCheck && !(active && /^(INPUT|TEXTAREA)$/.test(active.tagName) && active.type !== "checkbox")) {
      e.preventDefault();
      folderUp();
      return true;
    }
    if (e.key === "Enter" && active && active.classList.contains("folder-entry")) {
      e.preventDefault();
      loadFolder(active.dataset.folderGo, null);
      return true;
    }
    return false;
  }

  function updateStorageDirtyUi() {
    const reset = $("#btn-reset-storage");
    if (reset) reset.hidden = !settingsDirty.storage;
  }

  function bindFolderPicker() {
    $$(".browse-btn[data-browse-for]").forEach((btn) => {
      btn.addEventListener("click", () => openFolderPicker(btn));
    });
    const bd = $("#folder-backdrop");
    if (!bd) return;
    bd.addEventListener("click", (e) => {
      const go = e.target.closest("[data-folder-go]");
      if (go && !go.disabled && go.dataset.folderGo) { loadFolder(go.dataset.folderGo, null); }
    });
    bd.addEventListener("mousedown", (e) => { if (e.target === e.currentTarget) closeAnyModal(); });
    $("#folder-close").addEventListener("click", closeAnyModal);
    $("#folder-select").addEventListener("click", selectFolderForTarget);
    $("#folder-show-hidden").addEventListener("change", (e) => {
      folderPicker.showHidden = !!e.target.checked;
      loadFolder(folderPicker.data ? folderPicker.data.current_path : null, null);
    });
    const reset = $("#btn-reset-storage");
    if (reset) reset.addEventListener("click", () => { settingsDirty.storage = false; updateStorageDirtyUi(); });
    updateStorageDirtyUi();
  }

  /* ---------- Event Wiring ---------- */
  function bindEvents() {
    $$("[data-go]").forEach((a) => a.addEventListener("click", (e) => {
      e.preventDefault();
      go(a.dataset.go);
    }));

    $("#brand-about").addEventListener("click", (e) => {
      if (wizardIsOpen()) { e.preventDefault(); e.stopPropagation(); return; }
      openAbout(e.currentTarget);
    });

    $("#btn-refresh").addEventListener("click", (e) => {
      if (e.shiftKey) refreshGlobal();
      else refreshActiveTab();
    });

    /* Dashboard transfer cards: click / Enter opens Inspect */
    ["#dash-dl-rows", "#dash-ul-rows", "#traffic-dl-rows", "#traffic-ul-rows"].forEach((sel) => {
      const box = $(sel);
      if (!box) return;
      box.addEventListener("click", (e) => {
        const insp = e.target.closest("[data-inspect]");
        if (insp) { openInspect(insp.dataset.inspect, insp); return; }
        const row = e.target.closest("[data-inspect-id]");
        if (row) openInspect(row.dataset.inspectId, row);
      });
      box.addEventListener("keydown", (e) => {
        if (e.key !== "Enter") return;
        const row = e.target.closest("[data-inspect-id]");
        if (row && e.target === row) { e.preventDefault(); openInspect(row.dataset.inspectId, row); }
      });
    });


    /* Need Attention jumps */
    $("#attn-body").addEventListener("click", (e) => {
      const a = e.target.closest("a[data-jump]");
      if (!a) return;
      e.preventDefault();
      if (a.dataset.jump === "quarantine") {
        state.trafficSub = "quarantine";
        go("traffic", "sub=quarantine");
        loadSwarm().catch(() => {});
      } else {
        go("search");
      }
    });

    /* A / V / NV toggles */
    $$(".avnv").forEach((seg) => {
      $$("button", seg).forEach((b) => b.addEventListener("click", () => {
        const g = seg.dataset.group;
        state.avnv[g] = b.dataset.mode;
        $$("button", seg).forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
        if (g === "search") {
          startSearch();
          if (state.searchCat === "tool") state.searchToolsVettingOverride = b.dataset.mode;
          loadDrops().catch(() => {});
        }
        else if (g === "library") loadLibrary().catch(() => {});
        else loadSwarm().catch(() => {});
      }));
    });

    /* Search filters */
    let lastSearchInputValue = searchQueryValue();
    const onSearchInputChanged = () => {
      clearTimeout(searchTimer);
      const hasQ = !!searchQueryValue();
      const wasEmpty = !lastSearchInputValue;
      lastSearchInputValue = searchQueryValue();
      if (!hasQ) {
        /* Only a real clear (text went from non-empty to empty) resets results,
           so a stray "search" event on an already-empty box never wipes an
           explicit category/filter browse. */
        if (!wasEmpty) clearSearchToIdle();
        return;
      }
      startSearch();
      searchTimer = setTimeout(() => loadDrops({ live: true }).catch(() => {}), 450);
    };
    $("#search-input").addEventListener("input", onSearchInputChanged);
    /* Native × clear button on <input type="search"> fires a "search" event. */
    $("#search-input").addEventListener("search", onSearchInputChanged);
    $("#search-input").addEventListener("keydown", (e) => {
      if (e.key !== "Enter") return;
      e.preventDefault();
      clearTimeout(searchTimer);
      startSearch();
      loadDrops({ live: !!searchQueryValue() }).catch(() => {});
    });
    $("#search-run-btn").addEventListener("click", () => {
      clearTimeout(searchTimer);
      startSearch();
      loadDrops({ live: !!searchQueryValue() }).catch(() => {});
    });
    $$("[data-search-cat]").forEach((b) => b.addEventListener("click", () => {
      if (state.searchCat === "tool" && b.dataset.searchCat !== "tool") state.searchToolsVettingOverride = null;
      state.searchCat = b.dataset.searchCat;
      startSearch();
      applySearchVettingDefault();
      $$("[data-search-cat]").forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
      loadDrops().catch(() => {});
    }));
    /* Filter toggles are real checkboxes (label click / Space toggles natively). */
    $("#filter-fits").addEventListener("change", (e) => {
      startSearch();
      state.searchFits = e.currentTarget.checked;
      state.searchLimit = 100;
      renderSearchResults();
    });
    $("#filter-endangered").addEventListener("change", (e) => {
      startSearch();
      state.searchEndangered = e.currentTarget.checked;
      state.searchLimit = 100;
      renderSearchResults();
    });
    $("#filter-hub").addEventListener("change", (e) => { startSearch(); state.searchHub = e.target.value; state.searchLimit = 100; renderSearchResults(); });
    $("#filter-sort").addEventListener("change", (e) => { startSearch(); state.searchSort = e.target.value; state.searchLimit = 100; renderSearchResults(); });

    /* Search results actions (Inspect, Pull & Show more) */
    $("#search-results").addEventListener("click", async (e) => {
      const more = e.target.closest("[data-search-more]");
      if (more) { state.searchLimit = Number(state.searchLimit || 100) + 100; renderSearchResults(); return; }
      const insp = e.target.closest("[data-inspect]");
      if (insp) { openInspect(insp.dataset.inspect, insp); return; }
      const pull = e.target.closest("[data-pull-item]");
      if (pull && !pull.disabled) {
        try {
          await api("/v1/queue", {
            method: "POST",
            body: JSON.stringify({ item_id: pull.dataset.pullItem, agent_id: "web-ui", reason: "Queued from Search" }),
          });
          toast("Queued pull for " + pull.dataset.pullItem);
          loadQueue().catch(() => {});
        } catch (err) {
          toast("Pull failed: " + err.message);
        }
      }
    });

    /* YOLO Mode checkboxes (Agent Queue panel + Settings 04), kept in sync */
    ["#queue-yolo-toggle", "#settings-yolo-toggle"].forEach((sel) => {
      const el = $(sel);
      if (el) el.addEventListener("change", (e) => { setYoloMode(e.currentTarget.checked); });
    });

    /* Agent Queue approve / reject */
    $("#queue-list").addEventListener("click", async (e) => {
      const terms = e.target.closest("[data-terms-inspect]");
      if (terms) { openInspect(terms.dataset.termsInspect, terms); return; }
      const btn = e.target.closest("[data-queue-act]");
      if (!btn || btn.disabled) return;
      const act = btn.dataset.queueAct;
      const id = btn.dataset.req;
      try {
        await api("/v1/queue/" + encodeURIComponent(id) + "/" + act, { method: "POST" });
        toast((act === "approve" ? "Approved " : "Rejected ") + id);
        await loadQueue();
      } catch (err) {
        toast("Queue action failed: " + err.message);
      }
    });

    /* Traffic subtabs, stage filters, quarantine delete, give-back toggle */
    $$("#traffic-subtabs .subtab").forEach((b) => b.addEventListener("click", () => {
      state.trafficSub = b.dataset.sub;
      loadSwarm().catch(() => {});
    }));
    $$("[data-traffic-stage]").forEach((b) => b.addEventListener("click", () => {
      state.trafficStage = b.dataset.trafficStage;
      $$("[data-traffic-stage]").forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
      loadSwarm().catch(() => {});
    }));
    const trafficSelect = (id, key) => {
      const el = $(id);
      if (el) el.addEventListener("change", (e) => { state[key] = e.target.value; loadSwarm().catch(() => {}); });
    };
    trafficSelect("#traffic-filter-status", "trafficStatus");
    trafficSelect("#traffic-filter-source", "trafficSource");
    trafficSelect("#traffic-filter-size", "trafficSize");
    trafficSelect("#traffic-sort", "trafficSort");
    const stageSel = $("#traffic-filter-stage");
    if (stageSel) stageSel.addEventListener("change", (e) => {
      state.trafficStage = e.target.value;
      $$("[data-traffic-stage]").forEach((x) => x.setAttribute("aria-pressed", String(x.dataset.trafficStage === state.trafficStage)));
      loadSwarm().catch(() => {});
    });
    $$("[data-traffic-stage]").forEach((b) => b.addEventListener("click", () => { if (stageSel) stageSel.value = ["all", "downloading", "vetting", "seeding"].includes(state.trafficStage) ? state.trafficStage : "all"; }));
    $("#traffic-endangered").addEventListener("change", (e) => {
      state.trafficEndangered = e.currentTarget.checked;
      loadSwarm().catch(() => {});
    });

    $("#quarantine-list").addEventListener("click", async (e) => {
      const review = e.target.closest("[data-review-quarantine]");
      if (review) {
        try {
          const rep = await api("/v1/quarantine/" + encodeURIComponent(review.dataset.reviewQuarantine)).catch(() => null);
          await openInspect(review.dataset.variant, review);
          const reasons = rep ? (Array.isArray(rep.reasons) ? rep.reasons.join("; ") : (rep.reason || rep.summary || "")) : "";
          const msg = "Quarantine review · " + review.dataset.variant + (reasons ? " · " + reasons : " · held until reviewed");
          setFootStatus(msg);
          toast(msg);
        } catch (err) {
          toast("Review failed: " + err.message);
        }
        return;
      }
      const btn = e.target.closest("[data-del-quarantine]");
      if (!btn) return;
      try {
        await api("/v1/quarantine/" + encodeURIComponent(btn.dataset.delQuarantine), { method: "DELETE" });
        toast("Deleted quarantined transfer");
        await loadSwarm();
      } catch (err) {
        toast("Delete failed: " + err.message);
      }
    });
    $("#giveback-panel-body").addEventListener("click", async (e) => {
      if (e.target.id === "btn-gb-toggle-traffic") {
        const next = !(state.settings && state.settings.give_back_enabled);
        await saveGiveBack(next);
      } else if (e.target.id === "btn-gb-open-settings") {
        go("settings");
        openSettingsSection("giveback");
      }
    });

    /* Library search, subtabs, direct Seed / Stop seeding (JSON body for /-containing IDs!) */
    $("#library-search").addEventListener("input", () => renderLibrary());
    $("#library-search-btn").addEventListener("click", () => renderLibrary());
    $$("#library-subtabs .subtab").forEach((b) => b.addEventListener("click", () => {
      state.libSub = b.dataset.sub;
      renderLibrary();
    }));
    const libSelect = (id, key) => { const el = $(id); if (el) el.addEventListener("change", (e) => { state[key] = e.target.value; renderLibrary(); }); };
    libSelect("#library-filter-org", "libOrg");
    libSelect("#library-filter-format", "libFormat");
    libSelect("#library-filter-ready", "libReady");
    libSelect("#library-filter-category", "libCategory");
    libSelect("#library-sort", "libSort");
    $("#library-seeding-only").addEventListener("change", (e) => {
      state.libSeedingOnly = e.currentTarget.checked;
      renderLibrary();
    });
    $("#library-list").addEventListener("click", async (e) => {
      const cp = e.target.closest("[data-copy-path]");
      if (cp) { copyText(cp.dataset.copyPath, "path"); return; }
      const cm = e.target.closest("[data-copy-magnet]");
      if (cm) { copyText(cm.dataset.copyMagnet, "magnet URI"); return; }
      const li = e.target.closest("[data-lib-inspect]");
      if (li) {
        const id = li.dataset.libInspect;
        try {
          await api("/v1/inspect/" + id);
          openInspect(id, li);
        } catch (_) {
          const entry = state.library.find((x) => x.id === id);
          if (entry) showLibraryDetails(entry, li);
        }
        return;
      }
      const btn = e.target.closest("[data-seed-id]");
      if (!btn || btn.disabled) return;
      const id = btn.dataset.seedId;
      const currentlySeeding = btn.dataset.seeding === "1";
      const endpoint = currentlySeeding ? "/v1/library/stop-seeding" : "/v1/library/seed";
      btn.disabled = true;
      try {
        const res = await api(endpoint, { method: "POST", body: JSON.stringify({ id }) });
        toast(currentlySeeding ? "Stopped seeding " + id : "Seeding " + id + (res.magnet_uri ? " · magnet URI ready" : " (" + (res.status || "ok") + ")"));
        await loadLibrary();
      } catch (err) {
        toast("Seeding action failed: " + err.message);
        await loadLibrary();
      } finally {
        btn.disabled = false;
      }
    });

    $("#insp-ledger").addEventListener("click", (e) => {
      const cm = e.target.closest("[data-copy-magnet]");
      if (cm) { copyText(cm.dataset.copyMagnet, "magnet URI"); }
    });
    $("#traffic-dl-rows").addEventListener("click", async (e) => {
      const pauseBtn = e.target.closest("[data-tx-pause]");
      const resumeBtn = e.target.closest("[data-tx-resume]");
      const cancelBtn = e.target.closest("[data-tx-cancel]");
      const btn = pauseBtn || resumeBtn || cancelBtn;
      if (!btn) return;
      const tid = pauseBtn ? pauseBtn.dataset.txPause : resumeBtn ? resumeBtn.dataset.txResume : cancelBtn.dataset.txCancel;
      const action = pauseBtn ? "pause" : resumeBtn ? "resume" : "cancel";
      btn.disabled = true;
      try {
        await api("/v1/transfers/" + encodeURIComponent(tid) + "/" + action, { method: "POST" });
        toast("Transfer " + action + "d: " + tid);
        await loadSwarm();
      } catch (err) {
        toast("Transfer " + action + " failed: " + err.message);
      } finally {
        btn.disabled = false;
      }
    });

    /* News controls, checkboxes, refresh, article modal */
    let newsTimer = null;
    $("#news-search").addEventListener("input", () => {
      clearTimeout(newsTimer);
      newsTimer = setTimeout(() => loadNews().catch(() => {}), 150);
    });
    $("#news-search-btn").addEventListener("click", () => loadNews().catch(() => {}));
    $$('#screen-news .check input[data-cat]').forEach((i) => i.addEventListener("change", () => loadNews().catch(() => {})));
    const newsSourceSel = $("#news-source-filter");
    if (newsSourceSel) {
      newsSourceSel.addEventListener("change", () => {
        state.newsSource = newsSourceSel.value || "";
        loadNews().catch(() => {});
      });
    }
    $("#news-refresh-btn").addEventListener("click", () => refreshActiveTab());
    $("#news-mark-all-btn").addEventListener("click", () => markAllNewsRead());
    $("#btn-enable-policy-inline").addEventListener("click", async () => {
      try {
        const res = await api("/v1/settings", { method: "POST", body: JSON.stringify({ news_policy_enabled: true }) });
        // Settings must be current BEFORE News reloads: loadNews reads
        // state.settings.news_policy_enabled to decide whether to show the opt-in
        // bar and include Policy stories, so loading them in parallel raced.
        if (res && typeof res === "object" && "news_policy_enabled" in res) state.settings = res;
        await loadSettings();
        const polBox = $('#screen-news input[data-cat="policy"]');
        if (polBox) polBox.checked = true;
        const hint = $("#news-policy-hint");
        if (hint && state.settings && state.settings.news_policy_enabled) hint.hidden = true;
        await api("/v1/news/refresh", { method: "POST" }).catch(() => null);
        await Promise.all([loadNewsFeeds(), loadNews(), loadNewsTicker()]);
        toast("Policy & Access news opt-in enabled");
      } catch (err) {
        toast("Failed to enable Policy feeds: " + err.message);
      }
    });
    $("#btn-open-news-settings").addEventListener("click", () => {
      go("settings");
      openSettingsSection("news");
    });
    $("#news-grid").addEventListener("click", (e) => {
      const card = e.target.closest(".ncard");
      if (!card) return;
      const item = state.news.find((n) => n.id === card.dataset.newsId);
      if (item) openNewsModal(item, card);
    });
    $("#news-grid").addEventListener("keydown", (e) => {
      const card = e.target.closest(".ncard");
      if (card && (e.key === "Enter" || e.key === " ")) {
        e.preventDefault();
        const item = state.news.find((n) => n.id === card.dataset.newsId);
        if (item) openNewsModal(item, card);
      }
    });

    /* Ticker controls */
    /* Step on pointerdown for mouse/touch: focusing a ticker button can shorten the
       footer hints, which at some widths unwraps the footer and shifts the ticker down
       between mousedown and mouseup, so the click would land on the ticker instead.
       Keyboard activation (Enter/Space) fires click with detail 0 and is handled there. */
    const bindTickStep = (sel, delta) => {
      const btn = $(sel);
      btn.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        state.tickIdx += delta;
        renderTicker();
      });
      btn.addEventListener("click", (e) => {
        if (e.detail !== 0) return;
        state.tickIdx += delta;
        renderTicker();
      });
    };
    bindTickStep("#tick-prev", -1);
    bindTickStep("#tick-next", 1);
    $("#tick-open").addEventListener("click", (e) => {
      const item = state.tickerItems[state.tickIdx];
      if (item) openNewsModal(item, e.currentTarget);
    });
    const tk = $("#ticker");
    tk.addEventListener("mouseenter", () => { state.tickPaused = true; });
    tk.addEventListener("mouseleave", () => { state.tickPaused = false; });
    tk.addEventListener("focusin", () => { state.tickPaused = true; });
    tk.addEventListener("focusout", () => { state.tickPaused = false; });

    /* Settings nav & controls */
    function openSettingsSection(sec) {
      // Removed sections (e.g. the old 08 Keybinds) fall back cleanly to 01 Appearance.
      if (!$(`.set-tab[data-set="${sec}"]`)) sec = "appearance";
      $$(".set-tab").forEach((x) => x.setAttribute("aria-selected", String(x.dataset.set === sec)));
      $$(".set-section").forEach((s) => { s.hidden = s.dataset.set !== sec; });
      if (sec !== "appearance") resetStagedTheme(true);
    }
    $$(".set-tab").forEach((b) => b.addEventListener("click", () => openSettingsSection(b.dataset.set)));

    const themesBody = $("#settings-themes-body");
    themesBody.addEventListener("mouseover", (e) => {
      const opt = e.target.closest("[data-theme-pick]");
      if (opt) previewTheme(opt.dataset.themePick);
    });
    themesBody.addEventListener("focusin", (e) => {
      const opt = e.target.closest("[data-theme-pick]");
      if (opt) previewTheme(opt.dataset.themePick);
      updateFooterHints();
    });
    themesBody.addEventListener("focusout", (e) => {
      if (!themesBody.contains(e.relatedTarget)) previewTheme(stagedThemePick);
    });
    themesBody.closest('.set-section[data-set="appearance"]').addEventListener("click", async (e) => {
      const saveBtn = e.target.closest("#btn-save-theme");
      if (saveBtn) {
        setThemeStatus("Saving…", "");
        try {
          const res = await api("/v1/settings", {
            method: "POST",
            body: JSON.stringify({
              web_theme: stagedThemePick,
              theme_follow_omarchy: stagedTuiFollow,
            }),
          });
          state.settings = res;
          savedThemePick = stagedThemePick;
          savedTuiFollow = stagedTuiFollow;
          await loadThemes();
          setThemeStatus("✓ Saved to config.toml", "ok");
          const tuiMsg = stagedTuiFollow
            ? "TUI follows Omarchy"
            : "TUI follows selected Omog theme";
          toast("Theme settings saved (" + savedThemePick + " · " + tuiMsg + ")");
        } catch (err) {
          setThemeStatus("✕ Not saved: " + err.message, "err");
          toast("Theme update failed: " + err.message);
        }
        return;
      }

      const resetBtn = e.target.closest("#btn-reset-theme");
      if (resetBtn) {
        resetStagedTheme(false);
        setThemeStatus("Changes reset", "");
        return;
      }

      const tuiOpt = e.target.closest("[data-tui-pick]");
      if (tuiOpt) {
        stagedTuiFollow = tuiOpt.dataset.tuiPick === "omarchy";
        syncThemeSelectionRadios();
        if (isThemeDirty()) updateThemeDirtyUi();
        else setThemeStatus("", "");
        return;
      }

      const opt = e.target.closest("[data-theme-pick]");
      if (!opt) return;
      stagedThemePick = opt.dataset.themePick;
      syncThemeSelectionRadios();
      previewTheme(stagedThemePick);
      if (isThemeDirty()) updateThemeDirtyUi();
      else setThemeStatus("", "");
    });

    bindWidgetEditors();

    $("#sw-show-ticker").addEventListener("click", async () => {
      const next = !(state.settings && state.settings.show_news_ticker);
      try {
        const res = await api("/v1/settings", { method: "POST", body: JSON.stringify({ show_news_ticker: next }) });
        state.settings = res;
        renderSettingsState();
        await loadNewsTicker();
        toast("Dashboard News Ticker " + (next ? "ON" : "OFF"));
      } catch (err) {
        toast("Failed: " + err.message);
      }
    });

    $("#sw-news-policy").addEventListener("click", async () => {
      const next = !(state.settings && state.settings.news_policy_enabled);
      try {
        const res = await api("/v1/settings", { method: "POST", body: JSON.stringify({ news_policy_enabled: next }) });
        state.settings = res;
        renderSettingsState();
        if (next) await api("/v1/news/refresh", { method: "POST" }).catch(() => null);
        await Promise.all([loadNewsFeeds(), loadNews(), loadNewsTicker()]);
        toast("Policy & Access news " + (next ? "enabled" : "disabled"));
      } catch (err) {
        toast("Failed: " + err.message);
      }
    });

    $("#btn-vetting-disable-start").addEventListener("click", () => {
      $("#vetting-confirm-box").hidden = false;
      $("#vetting-confirm-input").value = "";
      $("#vetting-confirm-input").focus();
    });
    $("#btn-vetting-disable-cancel").addEventListener("click", () => {
      $("#vetting-confirm-box").hidden = true;
    });
    $("#btn-vetting-disable-confirm").addEventListener("click", async () => {
      const phrase = ($("#vetting-confirm-input").value || "").trim();
      try {
        await api("/v1/settings/vetting", {
          method: "POST",
          body: JSON.stringify({ vetting_enabled: false, confirm_disable_vetting: phrase }),
        });
        $("#vetting-confirm-box").hidden = true;
        await loadSettings();
        renderVitals();
        toast("Vetting disabled (unvetted BEP 10 tag updates on restart)");
      } catch (err) {
        toast("Vetting override rejected: " + err.message);
      }
    });
    $("#btn-vetting-enable").addEventListener("click", async () => {
      try {
        await api("/v1/settings/vetting", { method: "POST", body: JSON.stringify({ vetting_enabled: true }) });
        await loadSettings();
        renderVitals();
        toast("Vetting Gate re-enabled");
      } catch (err) {
        toast("Failed: " + err.message);
      }
    });

    async function saveGiveBack(enabled) {
      try {
        await api("/v1/seed-rules", {
          method: "POST",
          body: JSON.stringify({
            enabled: !!enabled,
            max_ratio: Number($("#gb-max-ratio").value || 3.0),
            nvme_quota_gb: Number($("#gb-disk-cap").value || 500),
            rare_seed_threshold: Number($("#gb-rare-thresh").value || 5),
          }),
        });
        await Promise.all([loadSettings(), loadSwarm()]);
        const stGb = $("#status-giveback");
        if (stGb) { stGb.textContent = "✓ Saved to config.toml"; stGb.className = "set-status ok"; }
        toast("Give-Back Seeding " + (enabled ? "ON" : "OFF"));
      } catch (err) {
        const stGb = $("#status-giveback");
        if (stGb) { stGb.textContent = "✕ Not saved: " + err.message; stGb.className = "set-status err"; }
        toast("Failed to save Give-Back: " + err.message);
      }
    }
    $("#sw-giveback").addEventListener("click", () => {
      const next = !(state.settings && state.settings.give_back_enabled);
      saveGiveBack(next);
    });
    $("#btn-save-giveback").addEventListener("click", () => {
      const on = !!(state.settings && state.settings.give_back_enabled);
      saveGiveBack(on);
    });

    $("#btn-open-wizard").addEventListener("click", () => {
      state.wizardReturnTab = "settings";
      go("onboarding");
    });
    bindSettingsForms();
    bindFolderPicker();
    bindFooterHints();
    bindThemeFilterPills();
    bindTips();
    bindFloatTips();

    /* Setup Wizard controls */
    $("#wiz-exit").addEventListener("click", (e) => {
      /* Leaving the wizard always goes through the Skip warning, first run or re-run. */
      openWizSkipModal(e.currentTarget);
    });
    $("#wiz-prev").addEventListener("click", () => setWizardStep(state.wizardStep - 1));
    $("#wiz-next").addEventListener("click", () => setWizardStep(state.wizardStep + 1));
    $("#wiz-layout").addEventListener("change", () => {
      syncWizardLayoutVisibility();
      updateWizardInfo("layout");
    });
    $("#wiz-vram").addEventListener("input", () => updateWizardInfo("vram"));
    $("#wiz-vetting").addEventListener("change", (e) => {
      $("#wiz-vetting-phrase-wrap").hidden = e.target.checked;
      if ($("#wiz-vetting-warn")) $("#wiz-vetting-warn").hidden = e.target.checked;
      updateWizardInfo("vetting");
    });
    $("#wiz-giveback").addEventListener("change", () => updateWizardInfo("giveback"));
    if ($("#btn-wiz-use-detected")) {
      $("#btn-wiz-use-detected").addEventListener("click", applyDetectedDefaultsToWizard);
    }
    if ($("#btn-wiz-scan-retry")) {
      $("#btn-wiz-scan-retry").addEventListener("click", () => loadSetupWizard());
    }
    if ($("#wiz-drives-strip")) {
      $("#wiz-drives-strip").addEventListener("click", (e) => {
        const btn = e.target && e.target.closest ? e.target.closest("[data-wiz-scan-retry]") : null;
        if (btn) loadSetupWizard();
      });
    }
    const wizScreen = $("#screen-onboarding");
    if (wizScreen) {
      /* Hover: mouseover bubbles, so hovering any child (label text, checkbox, switch,
         Browse button) inside a [data-wiz-topic] row/card updates the Info Pane. */
      wizScreen.addEventListener("mouseover", (e) => {
        const el = e.target && e.target.closest ? e.target.closest("[data-wiz-topic]") : null;
        if (el && el.dataset.wizTopic && el.dataset.wizTopic !== state.wizardFocusTopic) updateWizardInfo(el.dataset.wizTopic);
      });
      wizScreen.addEventListener("focusin", (e) => {
        const el = e.target && e.target.closest ? e.target.closest("[data-wiz-topic]") : null;
        if (el && el.dataset.wizTopic) updateWizardInfo(el.dataset.wizTopic);
      });
      wizScreen.addEventListener("click", (e) => {
        const el = e.target && e.target.closest ? e.target.closest("[data-wiz-topic]") : null;
        if (el && el.dataset.wizTopic) updateWizardInfo(el.dataset.wizTopic);
      });
    }

    /* First-Run Skip Warning Modal controls */
    const skipBd = $("#wiz-skip-backdrop");
    if (skipBd) {
      skipBd.addEventListener("mousedown", (e) => { if (e.target === e.currentTarget) closeAnyModal(); });
    }
    if ($("#wiz-skip-close")) $("#wiz-skip-close").addEventListener("click", closeAnyModal);
    if ($("#btn-wiz-skip-continue")) $("#btn-wiz-skip-continue").addEventListener("click", closeAnyModal);
    if ($("#btn-wiz-skip-anyway")) {
      $("#btn-wiz-skip-anyway").addEventListener("click", () => {
        const wasFirstRun = state.firstRunMode;
        if (wasFirstRun) state.firstRunSkipped = true;
        setFirstRunMode(false);
        closeAnyModal();
        toast("Setup skipped — configure folders and hardware anytime in Settings");
        go(wasFirstRun ? "dashboard" : (state.wizardReturnTab || "dashboard"));
      });
    }

    if ($("#btn-wiz-restart-now")) {
      $("#btn-wiz-restart-now").addEventListener("click", (e) => requestDaemonRestart(e.currentTarget));
    }
    if ($("#btn-wiz-continue-dash")) {
      $("#btn-wiz-continue-dash").addEventListener("click", () => {
        setFirstRunMode(false);
        go("dashboard");
      });
    }

    $("#wiz-save").addEventListener("click", async () => {
      try {
        const layout = $("#wiz-layout").value;
        const isSingle = layout === "single_drive";
        const weightsVal = $("#wiz-weights").value.trim();
        const toolsVal = $("#wiz-tools").value.trim();
        const datasetsVal = ($("#wiz-datasets") ? $("#wiz-datasets").value : "").trim();
        const fallbackVram = (state.setupDetected && state.setupDetected.recommended_vram_gb) || 16;
        const res = await api("/v1/setup", {
          method: "POST",
          body: JSON.stringify({
            storage_layout: layout,
            archive_enabled: !isSingle,
            staging_dir: $("#wiz-staging").value.trim(),
            weights_library_dir: isSingle ? undefined : (weightsVal || undefined),
            separate_tools_dir: !isSingle && !!toolsVal,
            tools_library_dir: isSingle ? undefined : (toolsVal || undefined),
            separate_datasets_dir: !isSingle && !!datasetsVal && datasetsVal !== weightsVal,
            datasets_library_dir: isSingle ? undefined : (datasetsVal || undefined),
            rig_vram_gb: Number($("#wiz-vram").value || fallbackVram),
            nvme_seeding_quota_gb: Number($("#wiz-nvme-quota").value || 500),
            archive_free_floor_gb: Number($("#wiz-free-floor").value || 200),
            vetting_enabled: $("#wiz-vetting").checked,
            confirm_disable_vetting: $("#wiz-vetting").checked ? null : $("#wiz-vetting-phrase").value,
            give_back_enabled: $("#wiz-giveback").checked,
          }),
        });
        state.firstRunSkipped = false;
        await Promise.all([loadHealth(), loadSettings()]);
        const restartList = (res && Array.isArray(res.restart_required)) ? res.restart_required : [];
        if (restartList.length > 0 && $("#wiz-restart-banner")) {
          setFirstRunMode(false);
          const reasonsEl = $("#wiz-restart-reasons");
          if (reasonsEl) {
            reasonsEl.textContent = restartList.map((r) => r.field + " (" + r.reason + ")").join(" · ");
          }
          $("#wiz-restart-banner").hidden = false;
          toast("Setup saved — restart daemon to apply startup changes");
        } else {
          setFirstRunMode(false);
          toast("Setup configuration saved");
          go("dashboard");
        }
      } catch (err) {
        toast("Setup save failed: " + err.message);
      }
    });

    /* News Article modal: Read More (source link) + Mark unread */
    $("#news-mark-unread").addEventListener("click", () => markNewsUnread(state.newsItem));
    const readFilter = $("#news-read-filter");
    if (readFilter) {
      readFilter.addEventListener("click", (e) => {
        const b = e.target.closest(".news-read-pill");
        if (b) setNewsReadFilter(b.dataset.readFilter, false);
      });
      readFilter.addEventListener("keydown", (e) => {
        if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key) || e.altKey || e.ctrlKey || e.metaKey) return;
        const pills = $$("#news-read-filter .news-read-pill");
        const i = pills.indexOf(document.activeElement);
        if (i < 0) return;
        e.preventDefault();
        e.stopPropagation();
        let n = e.key === "Home" ? 0 : e.key === "End" ? pills.length - 1 : (i + (e.key === "ArrowRight" ? 1 : -1) + pills.length) % pills.length;
        setNewsReadFilter(pills[n].dataset.readFilter, true);
      });
    }
    $("#news-read-more").addEventListener("click", (e) => {
      if (e.currentTarget.getAttribute("aria-disabled") === "true") { e.preventDefault(); return; }
      const msg = "Opened source article in a new tab · " + ((state.newsItem && state.newsItem.title) || "article");
      setFootStatus(msg);
    });

    /* Modal close & actions */
    ["inspect-close", "insp-close", "about-close", "news-close", "keybinds-close", "legend-close", "restart-modal-close"].forEach((id) => {
      const el = $("#" + id);
      if (el) el.addEventListener("click", closeAnyModal);
    });
    ["inspect-backdrop", "about-backdrop", "news-backdrop", "keybinds-backdrop", "legend-backdrop", "restart-backdrop"].forEach((id) => {
      const el = $("#" + id);
      if (el) el.addEventListener("mousedown", (e) => { if (e.target === e.currentTarget) closeAnyModal(); });
    });
    const restartBtn = $("#btn-restart-daemon");
    if (restartBtn) restartBtn.addEventListener("click", (e) => requestDaemonRestart(e.currentTarget));
    const bannerRestartBtn = $("#btn-banner-restart-daemon");
    if (bannerRestartBtn) bannerRestartBtn.addEventListener("click", (e) => requestDaemonRestart(e.currentTarget));
    const restartConfirmBtn = $("#btn-restart-confirm");
    if (restartConfirmBtn) restartConfirmBtn.addEventListener("click", (e) => executeDaemonRestart(e.currentTarget));
    const restartRetryBtn = $("#btn-restart-retry");
    if (restartRetryBtn) restartRetryBtn.addEventListener("click", () => pollDaemonHealthReconnect(Date.now(), true));
    const legendBtn = $("#btn-legend");
    if (legendBtn) legendBtn.addEventListener("click", () => toggleLegendModal(legendBtn));
    const kbBtn = $("#btn-keybinds");
    if (kbBtn) kbBtn.addEventListener("click", () => toggleKeybindsModal(kbBtn));
    $("#insp-files").addEventListener("change", (e) => {
      if (e.target.name === "insp-var") {
        state.selectedVariantId = e.target.value;
        const v = (state.inspectData && state.inspectData.variants || []).find((x) => x.id === e.target.value);
        $("#insp-pull").disabled = !v || !!v.terms_gated;
      }
    });
    $("#insp-copy").addEventListener("click", () => {
      const v = (state.inspectData && state.inspectData.variants || []).find((x) => x.id === state.selectedVariantId);
      const hash = (v && (v.infohash_v2 || v.infohash_v1)) || state.libraryDetailPath || (state.inspectData && state.inspectData.item && state.inspectData.item.id) || "";
      if (hash) copyText(hash, (v && (v.infohash_v2 || v.infohash_v1)) ? "infohash" : "id/path");
      else toast("No infohash available");
    });
    $("#insp-pull").addEventListener("click", async () => {
      if (!state.selectedVariantId) return;
      try {
        await api("/v1/queue", {
          method: "POST",
          body: JSON.stringify({ variant_id: state.selectedVariantId, agent_id: "web-ui", reason: "Queued from Inspect modal" }),
        });
        toast("Queued pull for " + state.selectedVariantId);
        closeAnyModal();
        loadQueue().catch(() => {});
      } catch (err) {
        toast("Pull failed: " + err.message);
      }
    });

    /* Global keyboard shortcuts (also handle Escape dispatched directly on window) */
    window.addEventListener("keydown", (e) => {
      if ((e.key === "Escape" || e.key === "Esc") && e.target === window && closeAnyModal()) {
        e.preventDefault();
      }
    });
    document.addEventListener("keydown", (e) => {
      const active = document.activeElement;
      const tag = active ? active.tagName : "";
      const itype = active && tag === "INPUT" ? String(active.type || "text").toLowerCase() : "";
      const isText = !!(active && (active.isContentEditable || tag === "TEXTAREA"
        || (tag === "INPUT" && !/^(checkbox|radio|button|submit|reset|range|file|image|color)$/.test(itype))));
      const isSelect = tag === "SELECT";
      const isCheck = tag === "INPUT" && /^(checkbox|radio)$/.test(itype);
      const plainArrow = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key) && !e.altKey && !e.ctrlKey && !e.metaKey;

      if (folderModalOpen() && e.key !== "Escape" && e.key !== "Tab" && folderModalKey(e)) return;
      if (newsModalOpen() && newsModalKey(e)) return;
      if (aboutModalOpen() && aboutModalKey(e)) return;
      if (keybindsModalOpen() && keybindsModalKey(e)) return;
      if (legendModalOpen() && legendModalKey(e)) return;

      if (settingsSaveShortcut(e)) return;
      if (themeListKey(e)) return;
      if (widgetPoolKey(e)) return;

      if (e.key === "Escape" || e.key === "Esc") {
        if (closeAnyModal()) { e.preventDefault(); return; }
        if (isSelect) selectMenuOpen = false;
        if (isText || isSelect) {
          if (active.type === "search" && active.value) {
            active.value = "";
            active.dispatchEvent(new Event("input"));
          } else {
            active.blur();
          }
          e.preventDefault();
        }
        return;
      }

      if (anyModalOpen() && (isText || isSelect || isCheck)) return;

      /* Settings 03 path inputs: → past the end of the text jumps to that field's Browse button;
         ← at the start returns to the Settings 03 side tab. Otherwise ←/→ keep caret movement. */
      if (isText && active.closest && active.closest(".path-row") && !anyModalOpen() && !e.shiftKey && plainArrow
          && (e.key === "ArrowRight" || e.key === "ArrowLeft")) {
        const atEnd = active.selectionStart === active.value.length && active.selectionEnd === active.value.length;
        const atStart = active.selectionStart === 0 && active.selectionEnd === 0;
        if (e.key === "ArrowRight" && atEnd) {
          const b = active.closest(".path-row").querySelector(".browse-btn");
          if (b) { e.preventDefault(); focusNav(b); return; }
        }
        if (e.key === "ArrowLeft" && atStart) {
          const tab = $('.set-tab[aria-selected="true"]');
          if (tab) { e.preventDefault(); focusNav(tab); return; }
        }
        return;
      }

      /* Text / search / number inputs: Left/Right keep native caret movement; Up/Down step out. */
      if (isText) {
        if ((e.key === "ArrowDown" || e.key === "ArrowUp") && !e.altKey && !e.ctrlKey && !e.metaKey && !anyModalOpen()) {
          spatialNav(e);
        }
        return;
      }

      /* <select>: arrows navigate (never change the value silently); Space/Enter open the native menu. */
      if (isSelect) {
        if (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) { selectMenuOpen = true; return; }
        if (e.key === " " || e.key === "Enter" || e.key === "Spacebar") {
          if (selectMenuOpen) selectMenuOpen = false;
          else selectMenuOpen = true;
          return;
        }
        if (selectMenuOpen) {
          if (e.key === "Tab") selectMenuOpen = false;
          return; /* native option picking while the menu is open */
        }
        if (plainArrow && !anyModalOpen()) spatialNav(e);
        return;
      }

      /* Checkbox: Space toggles natively, Enter toggles too; arrows navigate away. */
      if (isCheck && e.key === "Enter" && !anyModalOpen()) {
        e.preventDefault();
        active.click();
        return;
      }

      /* Setup Wizard open: swallow global shortcuts that switch tabs, refresh, search,
         or open other modals. Esc (handled above), Tab, Enter, arrows and typing pass through. */
      if (wizardIsOpen() && !e.ctrlKey && !e.metaKey && !e.altKey) {
        const k = e.key;
        if (k === "?" || k === "/" || /^[1-6]$/.test(k) || k === "s" || k === "S" || k === "l" || k === "L" || k === "r" || k === "R") {
          if (isText) return; /* typing in a wizard field: keep the character, skip the shortcut */
          e.preventDefault();
          return;
        }
      }

      if (e.key === "?" && !e.ctrlKey && !e.metaKey && !e.altKey) {
        e.preventDefault();
        toggleKeybindsModal(active);
        return;
      }

      if (e.key === "l" && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey && !isText && !isSelect) {
        e.preventDefault();
        toggleLegendModal(active);
        return;
      }

      if (anyModalOpen()) return;

      if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key) && !e.altKey && !e.ctrlKey && !e.metaKey) {
        spatialNav(e);
        return;
      }

      /* Closed <select> / checkbox keep their native keys; don't trigger tab/refresh shortcuts. */
      if (isSelect || isCheck) return;

      if (state.firstRunMode) return;

      if (e.key === "/") {
        e.preventDefault();
        if (state.tab === "library") { $("#library-search").focus(); return; }
        if (state.tab === "news") { $("#news-search").focus(); return; }
        if (state.tab !== "search") go("search");
        setTimeout(() => { const inp = $("#search-input"); if (inp) inp.focus(); }, 0);
        return;
      }

      if (e.key === "Enter" && active && active.hasAttribute("data-nav-card")) {
        const insp = $("[data-inspect]", active);
        if (insp) { e.preventDefault(); openInspect(insp.dataset.inspect, insp); return; }
      }

      if (!e.ctrlKey && !e.metaKey && !e.altKey) {
        if (/^[1-5]$/.test(e.key)) { e.preventDefault(); go(TABS[Number(e.key) - 1]); return; }
        if (e.key === "6" || e.key === "s" || e.key === "S") { e.preventDefault(); go("settings"); return; }
        if (e.key === "R" && e.shiftKey) { e.preventDefault(); refreshGlobal(); return; }
        if (e.key === "r" && !e.shiftKey) { e.preventDefault(); refreshActiveTab(); return; }
      }
    });

    window.addEventListener("hashchange", applyHashRoute);
    document.addEventListener("mousedown", (e) => {
      const sel = e.target && e.target.closest ? e.target.closest("select") : null;
      if (sel) selectMenuOpen = document.activeElement === sel ? !selectMenuOpen : true;
    }, true);
    document.addEventListener("focusout", (e) => { if (e.target && e.target.tagName === "SELECT") selectMenuOpen = false; }, true);
    document.addEventListener("change", (e) => { if (e.target && e.target.tagName === "SELECT") selectMenuOpen = false; }, true);
  }

  function applyHashRoute() {
    const h = parseHash();
    if (h.view === "onboarding") {
      showTab("onboarding");
      return;
    }
    if (h.sub && ["models", "tools", "datasets", "quarantine", "giveback"].includes(h.sub)) {
      state.trafficSub = h.sub;
    }
    showTab(h.tab || "dashboard");
  }


  /* ---------- Software updates ---------- */
  const updateUi = {
    status: null, applying: false, reconnecting: false, checking: false,
    saving: false, failure: "", target: "", timer: null, sequence: 0,
  };
  const updatePanels = [
    { prefix: "update", root: "update-banner", settings: false },
    { prefix: "settings-update", root: "settings-update-banner", settings: true },
  ];
  const updateProgress = {
    downloading: "Downloading…",
    verifying: "Verifying SHA-256…",
    installing: "Installing…",
    restarting: "Restarting & reconnecting…",
  };
  const updateVersion = (v) => v ? "v" + String(v).replace(/^v/, "") : "—";
  const updateKey = (v) => "omog.update.dismissed." + updateVersion(v);
  function setUpdateText(el, text) {
    if (el && el.textContent !== text) el.textContent = text;
  }
  function updateDismissed(v) {
    try { return localStorage.getItem(updateKey(v)) === "1"; }
    catch (_) { return updateUi.memoryDismissed === v; }
  }
  function safeUpdateUrl(raw) {
    try {
      const u = new URL(raw, location.href);
      return u.protocol === "https:" || u.protocol === "http:" ? u.href : null;
    } catch (_) { return null; }
  }
  function renderUpdates() {
    const s = updateUi.status;
    if (!s) return;
    const busy = updateUi.applying || updateUi.reconnecting || Object.prototype.hasOwnProperty.call(updateProgress, s.state);
    const failure = updateUi.failure || (s.state === "error" ? (s.error || "") : "");
    updatePanels.forEach((panel) => {
      const el = (name) => document.getElementById(panel.prefix + "-" + name);
      const root = document.getElementById(panel.root);
      const visible = !!s.update_available && (panel.settings || busy || !updateDismissed(s.latest_version));
      root.hidden = !visible;
      setUpdateText(el("versions"), updateVersion(s.current_version) + " → " + updateVersion(s.latest_version));
      const url = safeUpdateUrl(s.release_url);
      el("notes").hidden = !url;
      if (url) el("notes").href = url;
      const manual = s.install_mode === "manual";
      const apply = el("apply");
      apply.hidden = manual;
      apply.disabled = busy;
      setUpdateText(apply, s.install_mode === "pkexec_update" ? "Update now (OS auth)" : "Update now");
      el("copy").hidden = !manual;
      el("copy").disabled = busy;
      const dismiss = el("dismiss");
      if (dismiss) dismiss.disabled = busy;
      el("auth").hidden = s.install_mode !== "pkexec_update";
      let progress = "";
      if (updateUi.reconnecting) progress = updateProgress.restarting;
      else if (updateProgress[s.state]) progress = updateProgress[s.state];
      else if (updateUi.applying) progress = updateProgress.downloading;
      setUpdateText(el("progress"), progress);
      el("progress").hidden = !progress;
      // A failed background check is shown in Settings; installation failures appear in both places.
      const showFailure = !!updateUi.failure || (s.state === "error" && !!s.error && !!s.update_available);
      setUpdateText(el("error"), showFailure ? failure : "");
      el("error").hidden = !showFailure;
      const fallback = manual || s.install_mode === "pkexec_update" || showFailure;
      el("fallback").hidden = !fallback;
      setUpdateText(el("command"), s.update_command || "");
      el("copy-fallback").hidden = manual || !fallback;
    });

    const sw = $("#sw-check-updates");
    const enabled = !!s.enabled;
    sw.setAttribute("aria-checked", String(enabled));
    setUpdateText($(".st", sw), enabled ? "ON" : "OFF");
    sw.disabled = updateUi.saving;
    setUpdateText($("#updates-current"), updateVersion(s.current_version));
    let last = "Never";
    if (s.last_checked_at) {
      const d = new Date(s.last_checked_at);
      if (!Number.isNaN(d.getTime())) last = d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) + " " +
        (new Intl.DateTimeFormat(undefined, { timeZoneName: "short" }).formatToParts(d).find((x) => x.type === "timeZoneName") || { value: "" }).value;
    }
    setUpdateText($("#updates-last-checked"), last.trim());
    $("#btn-check-updates").disabled = busy || updateUi.checking || s.state === "checking";
    let result = "";
    if (updateUi.checking || s.state === "checking") result = "Checking for updates…";
    else if (s.error) result = s.error;
    else if (s.update_available) result = "Update available: " + updateVersion(s.latest_version);
    else if (s.last_checked_at) result = "Up to date";
    else result = enabled ? "Not checked yet" : "Automatic checks are off";
    setUpdateText($("#updates-check-result"), result);
  }

  function scheduleUpdatePoll(delay) {
    clearTimeout(updateUi.timer);
    if (updateUi.reconnecting) return;
    updateUi.timer = setTimeout(async () => {
      await refreshUpdates();
      const s = updateUi.status;
      const busy = updateUi.applying || (s && (s.state === "checking" || updateProgress[s.state]));
      const startup = Date.now() - updateUi.started < 5000;
      scheduleUpdatePoll(busy ? 300 : startup ? 700 : 30000);
    }, delay);
  }

  async function refreshUpdates() {
    if (updateUi.reconnecting) return;
    const seq = ++updateUi.sequence;
    try {
      const s = await api("/api/update/status", { cache: "no-store" });
      if (seq !== updateUi.sequence || updateUi.reconnecting) return;
      updateUi.status = s;
      renderUpdates();
      renderVitals();
      renderFooterTelemetry();
    } catch (err) {
      if (!updateUi.reconnecting) {
        setUpdateText($("#updates-check-result"), "Could not load update status: " + err.message);
      }
    }
  }

  async function copyUpdateCommand(button) {
    const text = updateUi.status && updateUi.status.update_command;
    if (!text) return;
    let copied = false;
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
        copied = true;
      }
    } catch (_) { copied = false; }
    if (!copied) {
      const previous = document.activeElement;
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.className = "update-copy-buffer";
      document.body.appendChild(ta);
      ta.select();
      try { copied = document.execCommand("copy"); } catch (_) { copied = false; }
      ta.remove();
      if (previous && previous.focus) previous.focus();
    }
    if (copied) {
      clearTimeout(button._copyTimer);
      button.textContent = "Copied!";
      button._copyTimer = setTimeout(() => { button.textContent = "Copy update command"; }, 2000);
    } else {
      toast("Could not copy automatically. Select the update command and copy it.");
      const code = button.closest(".update-controls").querySelector("code");
      if (code) {
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
      }
    }
  }

  async function reconnectAfterUpdate(target) {
    updateUi.reconnecting = true;
    updateUi.target = target;
    clearTimeout(updateUi.timer);
    renderUpdates();
    const deadline = Date.now() + 90000;
    while (Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 700));
      try {
        const res = await fetch("/api/update/status", { cache: "no-store" });
        if (!res.ok) continue;
        const s = await res.json();
        if (updateVersion(s.current_version) === updateVersion(target)) {
          location.reload();
          return;
        }
        if (s.state === "error") {
          updateUi.status = s;
          updateUi.failure = s.error || "The update could not be completed.";
          break;
        }
      } catch (_) {
        // The daemon is temporarily unavailable while it restarts.
      }
    }
    updateUi.reconnecting = false;
    updateUi.applying = false;
    if (!updateUi.failure) updateUi.failure = "Omog has not reconnected yet. Reload this page or use the update command below.";
    renderUpdates();
    scheduleUpdatePoll(30000);
  }

  async function applyUpdate() {
    if (updateUi.applying || !updateUi.status || !updateUi.status.update_available) return;
    updateUi.applying = true;
    updateUi.failure = "";
    updateUi.status = Object.assign({}, updateUi.status, { state: "downloading", error: null });
    renderUpdates();
    scheduleUpdatePoll(150);
    const target = updateUi.status.latest_version;
    try {
      const res = await fetch("/api/update/apply", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "{}",
      });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw Object.assign(new Error(data.error || ("HTTP " + res.status)), { handled: true });
      if (data.status !== "restarting") throw Object.assign(new Error("Unexpected update response"), { handled: true });
      await reconnectAfterUpdate(data.target_version || target);
    } catch (err) {
      if (!err.handled) {
        // If the connection closed as the daemon restarted, check whether the new version is up.
        try {
          const s = await api("/api/update/status", { cache: "no-store" });
          if (s.state === "restarting" || updateVersion(s.current_version) === updateVersion(target)) {
            await reconnectAfterUpdate(target);
            return;
          }
        } catch (_) {
          await reconnectAfterUpdate(target);
          return;
        }
      }
      updateUi.applying = false;
      updateUi.failure = err.message;
      await refreshUpdates();
      renderUpdates();
      scheduleUpdatePoll(30000);
    }
  }

  function initUpdates() {
    updateUi.started = Date.now();
    updatePanels.forEach((panel) => {
      const el = (name) => document.getElementById(panel.prefix + "-" + name);
      el("apply").addEventListener("click", applyUpdate);
      el("copy").addEventListener("click", (e) => copyUpdateCommand(e.currentTarget));
      el("copy-fallback").addEventListener("click", (e) => copyUpdateCommand(e.currentTarget));
      const dismiss = el("dismiss");
      if (dismiss) dismiss.addEventListener("click", () => {
        const s = updateUi.status;
        if (!s || !s.latest_version || updateUi.applying) return;
        updateUi.memoryDismissed = s.latest_version;
        try { localStorage.setItem(updateKey(s.latest_version), "1"); } catch (_) { /* Keep in-memory dismissal. */ }
        renderUpdates();
        const next = $('.tabbar [data-go="dashboard"]');
        if (next) next.focus();
      });
    });
    $("#sw-check-updates").addEventListener("click", async () => {
      if (updateUi.saving || !updateUi.status) return;
      const next = !updateUi.status.enabled;
      updateUi.saving = true;
      renderUpdates();
      try {
        const res = await api("/v1/settings", { method: "POST", body: JSON.stringify({ check_updates: next }) });
        state.settings = res;
        renderSettingsState();
        updateUi.status = Object.assign({}, updateUi.status, { enabled: !!res.check_updates });
        await refreshUpdates();
        scheduleUpdatePoll(700);
      } catch (err) {
        toast("Could not save update setting: " + err.message);
      } finally {
        updateUi.saving = false;
        renderUpdates();
      }
    });
    $("#btn-check-updates").addEventListener("click", async () => {
      if (updateUi.checking) return;
      updateUi.checking = true;
      updateUi.failure = "";
      renderUpdates();
      try {
        const s = await api("/api/update/check", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: "{}",
        });
        ++updateUi.sequence;
        updateUi.status = s;
      } catch (err) {
        if (updateUi.status) updateUi.status = Object.assign({}, updateUi.status, { error: err.message, state: "error" });
      } finally {
        updateUi.checking = false;
        renderUpdates();
      }
    });
    window.addEventListener("storage", (e) => {
      if (!e.key || e.key.startsWith("omog.update.dismissed.")) renderUpdates();
    });
    refreshUpdates().then(() => scheduleUpdatePoll(700));
  }

  async function init() {
    initKeybindsTables();
    bindEvents();
    initUpdates();
    applyHashRoute();
    ensureSse();
    startTicker();
    try {
      await Promise.all([
        loadHealth(),
        loadSettings(),
        loadThemes(),
        loadSwarm(),
        loadQueue(),
        loadDrops({ live: false }),
        loadLibrary(),
        loadNews(),
        loadNewsTicker(),
        loadNewsFeeds(),
      ]);
      setFootStatus("ready");
      const cfg = state.settings && state.settings.config;
      if (cfg && cfg.setup_completed === false && !state.firstRunSkipped) {
        setFirstRunMode(true);
        go("onboarding");
      }
    } catch (err) {
      setFootStatus("init warning");
      toast("Initial sync warning: " + err.message);
    }
  }

  document.addEventListener("DOMContentLoaded", init);
})();

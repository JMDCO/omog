/// Embedded plain semantic HTML + custom CSS Web UI (ZERO Tailwind CSS).
/// Dynamically consumes `/v1/theme.css` (Omarchy `colors.toml` + Dark/Light/High-Contrast) and SSE `/v1/events`.
pub const INDEX_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Omog — Open AI Weights &amp; Tools P2P Hub</title>
  <link id="omog-theme-link" rel="stylesheet" href="/v1/theme.css?mode=omarchy">
  <style>
    *, *::before, *::after { box-sizing: border-box; }
    body {
      margin: 0;
      font-family: ui-sans-serif, system-ui, -apple-system, sans-serif;
      background: var(--omog-bg, #0f1419);
      color: var(--omog-fg, #e6edf3);
      line-height: 1.5;
    }
    header {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      justify-content: space-between;
      gap: 1rem;
      padding: 0.85rem 1.25rem;
      background: var(--omog-surface, #171d24);
      border-bottom: 1px solid var(--omog-border, #30363d);
    }
    .brand { font-size: 1.15rem; font-weight: 700; letter-spacing: 0.03em; color: var(--omog-accent, #58a6ff); }
    nav, .controls { display: flex; flex-wrap: wrap; gap: 0.5rem; align-items: center; }
    button, select {
      font: inherit;
      padding: 0.4rem 0.75rem;
      border-radius: 6px;
      border: 1px solid var(--omog-border, #30363d);
      background: var(--omog-elevated, #1f2731);
      color: var(--omog-fg, #e6edf3);
      cursor: pointer;
    }
    button.active { background: var(--omog-accent, #58a6ff); color: var(--omog-bg, #0f1419); border-color: transparent; font-weight: 600; }
    main { max-width: 1200px; margin: 1.25rem auto; padding: 0 1.25rem 2.5rem; }
    .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(320px, 1fr)); gap: 1rem; }
    article.card {
      background: var(--omog-surface, #171d24);
      border: 1px solid var(--omog-border, #30363d);
      border-radius: 8px;
      padding: 1rem;
    }
    .meta { color: var(--omog-muted, #8b949e); font-size: 0.875rem; }
    .badges { display: flex; flex-wrap: wrap; gap: 0.4rem; margin: 0.5rem 0; }
    .badge { font-size: 0.78rem; padding: 0.15rem 0.5rem; border-radius: 4px; border: 1px solid var(--omog-border, #30363d); font-weight: 600; }
    .badge.ok { color: var(--omog-ok, #3fb950); border-color: var(--omog-ok, #3fb950); }
    .badge.warn { color: var(--omog-warn, #d29922); border-color: var(--omog-warn, #d29922); }
    .badge.err { color: var(--omog-err, #f85149); border-color: var(--omog-err, #f85149); }
    .badge.info { color: var(--omog-info, #39c5cf); border-color: var(--omog-info, #39c5cf); }
    table { width: 100%; border-collapse: collapse; margin-top: 0.75rem; background: var(--omog-surface, #171d24); }
    th, td { text-align: left; padding: 0.6rem 0.75rem; border-bottom: 1px solid var(--omog-border, #30363d); }
    th { color: var(--omog-muted, #8b949e); font-size: 0.82rem; text-transform: uppercase; letter-spacing: 0.04em; }
    .hidden { display: none; }
  </style>
</head>
<body>
  <header>
    <div class="brand">OMOG</div>
    <nav aria-label="Primary">
      <button data-tab="drops" class="active">1 Drops</button>
      <button data-tab="inspect">2 Inspect</button>
      <button data-tab="swarm">3 Swarm</button>
      <button data-tab="library">4 Library &amp; Queue</button>
    </nav>
    <div class="controls">
      <select id="asset-filter" aria-label="Asset filter">
        <option value="all">All Assets</option>
        <option value="weight">Weights</option>
        <option value="tool">Tools</option>
      </select>
      <select id="theme-mode" aria-label="Theme mode">
        <option value="omarchy">Omarchy Auto</option>
        <option value="dark">Dark</option>
        <option value="light">Light</option>
        <option value="high-contrast">High-Contrast</option>
      </select>
    </div>
  </header>
  <main>
    <section id="tab-drops"><div id="drops-list" class="grid"></div></section>
    <section id="tab-inspect" class="hidden"><div id="inspect-view">Select a drop to inspect its Quant Matrix.</div></section>
    <section id="tab-swarm" class="hidden"><div id="swarm-view"></div></section>
    <section id="tab-library" class="hidden">
      <h2>Agent Approval Queue</h2>
      <div id="queue-view"></div>
      <h2>Verified Local Library</h2>
      <div id="library-view"></div>
    </section>
  </main>
  <script>
    const state = { tab: "drops", filter: "all", selectedId: null };
    const tabs = ["drops", "inspect", "swarm", "library"];
    function switchTab(t) {
      state.tab = t;
      tabs.forEach(name => {
        document.getElementById("tab-" + name).classList.toggle("hidden", name !== t);
        document.querySelector('button[data-tab="' + name + '"]').classList.toggle("active", name === t);
      });
    }
    document.querySelectorAll("nav button").forEach(b => b.addEventListener("click", () => switchTab(b.dataset.tab)));
    document.getElementById("asset-filter").addEventListener("change", e => { state.filter = e.target.value; refreshAll(); });
    document.getElementById("theme-mode").addEventListener("change", e => {
      document.getElementById("omog-theme-link").href = "/v1/theme.css?mode=" + encodeURIComponent(e.target.value) + "&t=" + Date.now();
    });
    async function loadDrops() {
      const res = await fetch("/v1/drops?asset_type=" + encodeURIComponent(state.filter));
      const data = await res.json();
      const el = document.getElementById("drops-list");
      el.innerHTML = "";
      for (const item of data.items || []) {
        const card = document.createElement("article");
        card.className = "card";
        card.innerHTML = `<h3>${item.org}/${item.name}</h3><p class="meta">${item.summary}</p>` +
          `<div class="badges"><span class="badge info">${item.asset_type}</span><span class="badge ok">${item.license}</span><span class="badge">${item.min_vram_gb} GB VRAM</span></div>` +
          `<button type="button">Inspect Quant Matrix</button>`;
        card.querySelector("button").addEventListener("click", () => inspectItem(item.id));
        el.appendChild(card);
      }
    }
    async function inspectItem(id) {
      state.selectedId = id;
      switchTab("inspect");
      const res = await fetch("/v1/inspect/" + encodeURIComponent(id));
      const data = await res.json();
      const rows = (data.variants || []).map(v => {
        const flags = [];
        if (v.has_pickle) flags.push('<span class="badge err">has_pickle</span>');
        if (v.terms_gated) flags.push('<span class="badge warn">terms_gated</span>');
        return `<tr><td>${v.quant_label || "default"}</td><td>${(v.size_bytes/1e9).toFixed(2)} GB</td><td>${v.est_vram_gb} GB (+${v.est_kv_gb_per_8k} KV)</td><td>${v.seeds}S / ${v.leechers}L</td><td>${flags.join(" ") || "clean"}</td></tr>`;
      }).join("");
      document.getElementById("inspect-view").innerHTML = `<h2>${data.item.org}/${data.item.name}</h2><p class="meta">${data.item.summary}</p><table><thead><tr><th>Quant</th><th>Size</th><th>Est. VRAM</th><th>Swarm</th><th>Safety</th></tr></thead><tbody>${rows}</tbody></table>`;
    }
    async function loadSwarm() {
      const res = await fetch("/v1/swarm");
      const data = await res.json();
      const rows = (data.transfers || []).map(t => `<tr><td>${t.id}</td><td>${t.stage}</td><td>${t.target_tier}</td><td>${t.ratio.toFixed(2)}</td></tr>`).join("");
      document.getElementById("swarm-view").innerHTML = rows ? `<table><thead><tr><th>ID</th><th>Stage</th><th>Tier</th><th>Ratio</th></tr></thead><tbody>${rows}</tbody></table>` : '<p class="meta">No active transfers.</p>';
    }
    async function loadLibraryAndQueue() {
      const [qRes, lRes] = await Promise.all([fetch("/v1/queue"), fetch("/v1/library?asset_type=" + encodeURIComponent(state.filter))]);
      const qData = await qRes.json();
      const lData = await lRes.json();
      const qRows = (qData.queue || []).map(q => {
        const badges = `${q.fits_rig ? '<span class="badge ok">Fits Rig</span>' : '<span class="badge err">VRAM Over</span>'} ${q.terms_gated ? '<span class="badge warn">terms_gated</span>' : ""} ${q.has_pickle ? '<span class="badge err">has_pickle</span>' : ""}`;
        const actions = q.status === "pending" ? `<button onclick="decideQueue('${q.req_id}','approve')">Approve</button> <button onclick="decideQueue('${q.req_id}','reject')">Reject</button>` : q.status;
        return `<tr><td>${q.req_id}</td><td>${q.agent_id}</td><td>${q.variant_id}</td><td>${badges}</td><td>${actions}</td></tr>`;
      }).join("");
      document.getElementById("queue-view").innerHTML = qRows ? `<table><thead><tr><th>Req</th><th>Agent</th><th>Variant</th><th>Checks</th><th>Action</th></tr></thead><tbody>${qRows}</tbody></table>` : '<p class="meta">Agent queue is empty.</p>';
      const lRows = (lData.library || []).map(l => `<tr><td>${l.asset_type}</td><td>${l.category}</td><td>${l.dest_path}</td><td>${l.header_check}</td></tr>`).join("");
      document.getElementById("library-view").innerHTML = lRows ? `<table><thead><tr><th>Type</th><th>Category</th><th>Path</th><th>Check</th></tr></thead><tbody>${lRows}</tbody></table>` : '<p class="meta">No promoted library entries yet.</p>';
    }
    async function decideQueue(id, action) {
      await fetch("/v1/queue/" + encodeURIComponent(id) + "/" + action, { method: "POST" });
      loadLibraryAndQueue();
    }
    function refreshAll() { loadDrops(); loadSwarm(); loadLibraryAndQueue(); }
    refreshAll();
    try { const es = new EventSource("/v1/events"); es.onmessage = () => refreshAll(); } catch (_) {}
  </script>
</body>
</html>
"#;

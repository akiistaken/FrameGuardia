let currentState = null;
let sliderDragging = false;
let latestHistory = [];

const ARC_LEN = 164.93; // 270 deg sweep for r=35

const TAB_META = {
  overview: { title: "Overview", sub: "RUST · UNIVERSAL" },
  games: { title: "Game Profiles", sub: "PROFILES · AUTO-DETECT" },
  hogs: { title: "Background CPU Hogs", sub: "PRIORITY GUARD" },
  settings: { title: "Thermal Guard & Automation", sub: "THERMAL GUARD" },
};

function send(payload) {
  if (window.ipc && typeof window.ipc.postMessage === "function") {
    window.ipc.postMessage(JSON.stringify(payload));
  }
}

// Frameless window drag & window controls
function bindDragRegion(el) {
  if (!el) return;
  el.addEventListener("mousedown", (e) => {
    if (e.target.closest("button, input, select, a, label")) return;
    send({ cmd: "window_start_drag" });
  });
}
bindDragRegion(document.getElementById("titlebar"));
bindDragRegion(document.getElementById("sidebarDrag"));

document.getElementById("btnMin").onclick = () => send({ cmd: "window_minimize" });
document.getElementById("btnTray").onclick = () => send({ cmd: "window_close_to_tray" });
document.getElementById("btnExit").onclick = () => send({ cmd: "exit_app" });

// Tab switching
function switchTab(tabId) {
  document.querySelectorAll(".nav-item").forEach((b) => {
    b.classList.toggle("active", b.dataset.tab === tabId);
  });
  document.querySelectorAll(".tab-panel").forEach((p) => {
    p.classList.toggle("active", p.id === "tab-" + tabId);
  });
  const meta = TAB_META[tabId] || TAB_META.overview;
  document.getElementById("pageTitle").textContent = meta.title;
  document.getElementById("pageSub").textContent = meta.sub;
  if (tabId === "overview") {
    requestAnimationFrame(() => drawChart(latestHistory));
  }
}

document.querySelectorAll(".nav-item").forEach((btn) => {
  btn.addEventListener("click", () => switchTab(btn.dataset.tab));
});
document.getElementById("btnQuickProfiles").onclick = () => switchTab("games");

// Primary actions
document.getElementById("btnToggleMode").onclick = () => send({ cmd: "toggle_gaming_mode" });
document.getElementById("btnPurgeRam").onclick = () => send({ cmd: "purge_ram" });
document.getElementById("btnQuickPurge").onclick = () => send({ cmd: "purge_ram" });

// MHz Slider & Presets
const slider = document.getElementById("mhzSlider");
const readout = document.getElementById("sliderReadout");

function fmtMhz(v) {
  return v >= 3800 || v === 0 ? "Uncapped" : `${v} MHz`;
}

function syncSliderTrack() {
  const min = Number(slider.min);
  const max = Number(slider.max);
  const val = Number(slider.value);
  const pct = ((val - min) / (max - min)) * 100;
  slider.style.setProperty("--pct", `${Math.max(0, Math.min(100, pct))}%`);
}

slider.addEventListener("input", () => {
  sliderDragging = true;
  readout.textContent = fmtMhz(Number(slider.value));
  syncSliderTrack();
});

slider.addEventListener("change", () => {
  sliderDragging = false;
  syncSliderTrack();
  send({ cmd: "set_target_mhz", mhz: Number(slider.value) });
});

document.querySelectorAll(".preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    const mhz = Number(btn.dataset.mhz);
    slider.value = mhz;
    readout.textContent = fmtMhz(mhz);
    syncSliderTrack();
    send({ cmd: "set_target_mhz", mhz });
  });
});

syncSliderTrack();

// Settings checkboxes & numeric thresholds
function bindToggle(id, field) {
  document.getElementById(id).addEventListener("change", (e) => {
    send({ cmd: "update_settings", [field]: e.target.checked });
  });
}
bindToggle("chkAutoPower", "auto_switch_power_plan");
bindToggle("chkAutoTame", "auto_tame_background");
bindToggle("chkAutoCool", "auto_cool_step_down");
bindToggle("chkAutoRam", "auto_purge_standby_ram");
bindToggle("chkAutoDetectLib", "auto_detect_library_games");

document.getElementById("chkAutoStart").addEventListener("change", (e) => {
  send({ cmd: "set_auto_start", enabled: e.target.checked });
});
document.getElementById("numGpuHot").addEventListener("change", (e) => {
  send({ cmd: "update_settings", gpu_hot_threshold_c: Number(e.target.value) });
});
document.getElementById("numCpuFloor").addEventListener("change", (e) => {
  send({ cmd: "update_settings", cpu_throttle_mhz_threshold: Number(e.target.value) });
});

// Background Hogs
function submitAddHog() {
  const inp = document.getElementById("inputHogExe");
  if (inp.value.trim()) {
    send({ cmd: "add_background_hog", exe: inp.value.trim() });
    inp.value = "";
  }
}
document.getElementById("btnAddHog").onclick = submitAddHog;
document.getElementById("inputHogExe").addEventListener("keydown", (e) => {
  if (e.key === "Enter") submitAddHog();
});

// Games Search & Unified Tabbed Modal
document.getElementById("gameSearch").addEventListener("input", () => {
  if (currentState) renderGames(currentState.config.games, currentState.telemetry.active_game);
});

const modalBackdrop = document.getElementById("modalBackdrop");
const modalCustomForm = document.getElementById("modalCustomForm");
const modalPickerList = document.getElementById("modalPickerList");
const modalTitle = document.getElementById("modalTitle");
const tabModalCustom = document.getElementById("tabModalCustom");
const tabModalPicker = document.getElementById("tabModalPicker");

function closeModal() {
  modalBackdrop.classList.add("hidden");
}

function setModalMode(mode) {
  const isCustom = mode === "custom";
  modalTitle.textContent = isCustom ? "Add Custom Game Profile" : "Pick From Running Applications";
  tabModalCustom.classList.toggle("active", isCustom);
  tabModalCustom.setAttribute("aria-selected", String(isCustom));
  tabModalPicker.classList.toggle("active", !isCustom);
  tabModalPicker.setAttribute("aria-selected", String(!isCustom));
  modalCustomForm.classList.toggle("hidden", !isCustom);
  modalPickerList.classList.toggle("hidden", isCustom);

  if (!isCustom) {
    modalPickerList.innerHTML = `<div class="empty-state">Scanning running processes...</div>`;
    send({ cmd: "list_running_processes" });
  }
}

document.getElementById("btnCloseModal").onclick = closeModal;
document.getElementById("btnCancelAdd").onclick = closeModal;
modalBackdrop.addEventListener("click", (e) => {
  if (e.target === modalBackdrop) closeModal();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !modalBackdrop.classList.contains("hidden")) closeModal();
});

tabModalCustom.onclick = () => setModalMode("custom");
tabModalPicker.onclick = () => setModalMode("picker");

document.getElementById("btnShowAddModal").onclick = () => {
  setModalMode("custom");
  modalBackdrop.classList.remove("hidden");
  document.getElementById("addGameName").focus();
};

document.getElementById("btnPickRunning").onclick = () => {
  setModalMode("picker");
  modalBackdrop.classList.remove("hidden");
};

document.getElementById("btnConfirmAdd").onclick = () => {
  const name = document.getElementById("addGameName").value.trim();
  const exe = document.getElementById("addGameExe").value.trim();
  const mhzRaw = document.getElementById("addGameMhz").value.trim();
  if (!exe) {
    document.getElementById("addGameExe").focus();
    return;
  }
  send({
    cmd: "add_game",
    name: name || exe.replace(/\.exe$/i, ""),
    exe,
    target_cpu_mhz: mhzRaw ? Number(mhzRaw) : null,
  });
  document.getElementById("addGameName").value = "";
  document.getElementById("addGameExe").value = "";
  document.getElementById("addGameMhz").value = "";
  closeModal();
};

window.__frameguardProcs = function (procs) {
  if (!procs || procs.length === 0) {
    modalPickerList.innerHTML = `<div class="empty-state">No user processes found.</div>`;
    return;
  }
  modalPickerList.innerHTML = "";
  procs.forEach((p) => {
    const row = document.createElement("div");
    row.className = "picker-item";
    row.innerHTML = `
      <div>
        <div class="picker-exe">
          <span>${escapeHtml(p.exe)}</span>
          ${p.is_library_game ? '<span class="tag-pill active">GAME</span>' : ""}
        </div>
        <div class="picker-path">${escapeHtml(p.path)} · ${p.ram_mb.toFixed(0)} MB</div>
      </div>
      <button class="btn-dark">Add</button>
    `;
    row.querySelector("button").onclick = () => {
      const nice = p.exe.replace(/\.exe$/i, "");
      send({ cmd: "add_game", name: nice, exe: p.exe, target_cpu_mhz: null });
      closeModal();
    };
    modalPickerList.appendChild(row);
  });
};

// Arc gauge helper
function setArcGauge(el, fraction, tone) {
  const clamped = Math.max(0, Math.min(1, fraction));
  el.style.strokeDashoffset = (ARC_LEN * (1 - clamped)).toFixed(2);
  el.setAttribute("class", `arc-fill ${tone}`);
}

function cleanCpuName(raw) {
  return (raw || "Unknown CPU")
    .replace(/\(R\)/gi, "")
    .replace(/\(TM\)/gi, "")
    .replace(/CPU\s*@.*/i, "")
    .replace(/\s+/g, " ")
    .trim();
}

// Render full state pushed from Rust daemon
window.__frameguardPush = function (state) {
  currentState = state;
  const t = state.telemetry;
  const hw = state.hardware;
  const cfg = state.config;
  latestHistory = state.history || [];

  // Status badge, brand dot, & mode card
  const pill = document.getElementById("statusPill");
  const pillDot = document.getElementById("statusPillDot");
  const pillText = document.getElementById("statusPillText");
  const dot = document.getElementById("brandDot");
  const modeCard = document.getElementById("modeCard");
  const modeCardSub = document.getElementById("modeCardSub");

  if (t.is_throttling) {
    pill.className = "status-pill hot";
    pillDot.className = "sdot amber";
    pillText.textContent = "THROTTLE GUARD";
    dot.className = "brand-dot hot";
    modeCard.className = "mode-card is-hot";
    modeCardSub.textContent = t.throttle_reason || "Thermal step-down active";
  } else if (state.gaming_mode_active) {
    pill.className = "status-pill active";
    pillDot.className = "sdot emerald";
    pillText.textContent = "GAMING COOL";
    dot.className = "brand-dot active";
    modeCard.className = "mode-card";
    modeCardSub.textContent = `Cool & Steady · ${state.tamed_count} Hogs Tamed`;
  } else {
    pill.className = "status-pill standby";
    pillDot.className = "sdot cyan";
    pillText.textContent = "STANDBY";
    dot.className = "brand-dot";
    modeCard.className = "mode-card";
    modeCardSub.textContent = "Standby · Watching library";
  }

  // Hardware chip & model subtitles
  const shortCpu = cleanCpuName(hw.cpu_name).replace(/^Intel Core\s+/i, "");
  document.getElementById("hwCpu").textContent = shortCpu;
  document.getElementById("hwGpu").textContent = hw.gpu_name;
  document.getElementById("hwPrivLabel").textContent = hw.is_elevated ? "Admin" : "Standard";
  document.getElementById("hwPrivDot").className = `sdot ${hw.is_elevated ? "emerald" : "amber"}`;
  document.getElementById("cpuModelSub").textContent = cleanCpuName(hw.cpu_name);
  document.getElementById("gpuModelSub").textContent = hw.gpu_name;

  // Hero Active Session card
  const elGame = document.getElementById("valGame");
  const subGame = document.getElementById("subGame");
  const heroCaption = document.getElementById("heroCaption");
  if (t.active_game) {
    heroCaption.textContent = t.active_game.auto_discovered ? "Active Session · Auto-Detected" : "Active Session";
    elGame.textContent = t.active_game.name;
    elGame.className = `hero-title ${t.is_throttling ? "is-hot" : "is-active"}`;
    subGame.textContent = `${t.active_game.cpu_pct.toFixed(0)}% CPU · ${(t.active_game.ram_mb / 1024).toFixed(2)} GB · ${fmtDuration(t.active_game.session_secs)}`;
  } else {
    heroCaption.textContent = state.gaming_mode_active ? "Manual Gaming Session" : "Standby Monitor";
    elGame.textContent = state.gaming_mode_active ? "GAMING MODE" : "STANDBY";
    elGame.className = "hero-title";
    subGame.textContent = state.gaming_mode_active
      ? `Manual active · ${state.tamed_count} background hogs tamed`
      : `Watching ${cfg.games.filter((g) => g.enabled).length} profiles + library auto-detect`;
  }

  // Hero 4 status rows
  document.getElementById("statThermalDot").className = `sdot ${t.is_throttling ? "amber" : "emerald"}`;
  document.getElementById("statThermalVal").textContent = t.is_throttling ? "Step-Down" : "Optimal";
  document.getElementById("statPlanDot").className = `sdot ${state.gaming_mode_active ? "emerald" : "cyan"}`;
  document.getElementById("statPlanVal").textContent = t.active_power_plan || "--";
  document.getElementById("statHogsDot").className = `sdot ${state.tamed_count > 0 ? "emerald" : "muted"}`;
  document.getElementById("statHogsVal").textContent = `${state.tamed_count} Tamed`;
  document.getElementById("statRamDot").className = `sdot ${cfg.auto_purge_standby_ram ? "emerald" : "muted"}`;
  document.getElementById("statRamVal").textContent = cfg.auto_purge_standby_ram ? "Auto-Purge On" : "Manual";

  // CPU Clock card + Circular Arc Gauge
  document.getElementById("valCpuMhz").textContent = `${t.effective_cpu_mhz}`;
  const cpuCeilingRef = Math.max(3800, (hw.cpu_base_mhz || 2800) + 1200);
  const cpuArcFrac = (t.effective_cpu_mhz - 1000) / (cpuCeilingRef - 1000);
  const cpuTone = t.is_throttling ? "amber" : "cyan";
  setArcGauge(document.getElementById("cpuArcFill"), Math.max(0.06, cpuArcFrac), cpuTone);
  document.getElementById("cpuStatusDot").className = `sdot ${t.is_throttling ? "amber" : "emerald"}`;
  document.getElementById("cpuStatusText").textContent = t.is_throttling ? "Throttling" : "Optimal";
  const cpuPct = Math.round(t.total_cpu_pct);
  document.getElementById("subCpu").textContent = `Cap: ${fmtMhz(t.active_cap_mhz)}`;
  document.getElementById("cpuPctVal").textContent = `${cpuPct}%`;
  document.getElementById("cpuLoadBar").style.width = `${Math.max(0, Math.min(100, cpuPct))}%`;

  // GPU Thermal card + Circular Arc Gauge
  const gpuArc = document.getElementById("gpuArcFill");
  if (t.gpu_available) {
    document.getElementById("valGpuTemp").textContent = `${t.gpu_temp_c}°`;
    const gpuFrac = (t.gpu_temp_c - 20) / (95 - 20);
    const gpuHot = t.gpu_temp_c >= cfg.gpu_hot_threshold_c;
    const gpuWarm = t.gpu_temp_c >= 75;
    const gpuTone = gpuHot ? "red" : gpuWarm ? "amber" : "cyan";
    setArcGauge(gpuArc, Math.max(0.06, gpuFrac), gpuTone);
    document.getElementById("gpuStatusDot").className = `sdot ${gpuHot ? "red" : gpuWarm ? "amber" : "emerald"}`;
    document.getElementById("gpuStatusText").textContent = gpuHot ? "Hot" : gpuWarm ? "Warm" : "Optimal";
    document.getElementById("subGpu").textContent = `${t.gpu_clock_mhz} MHz · ${t.gpu_power_w.toFixed(0)}W`;
    document.getElementById("gpuUtilVal").textContent = `${t.gpu_util_pct}%`;
    document.getElementById("gpuUtilBar").style.width = `${Math.max(0, Math.min(100, t.gpu_util_pct))}%`;
  } else {
    document.getElementById("valGpuTemp").textContent = "N/A";
    setArcGauge(gpuArc, 0, "cyan");
    document.getElementById("gpuStatusDot").className = "sdot muted";
    document.getElementById("gpuStatusText").textContent = "Unavailable";
    document.getElementById("subGpu").textContent = "NVML unavailable";
    document.getElementById("gpuUtilVal").textContent = "--%";
    document.getElementById("gpuUtilBar").style.width = "0%";
  }

  // Free RAM card
  const totalRam = t.total_ram_gb || hw.total_ram_gb || 16;
  const usedPct = Math.round(Math.max(0, Math.min(100, ((totalRam - t.free_ram_gb) / totalRam) * 100)));
  document.getElementById("ramTotalSub").textContent = `${totalRam.toFixed(1)} GB Total Memory`;
  document.getElementById("valRam").textContent = `${t.free_ram_gb.toFixed(1)} GB`;
  document.getElementById("subRam").textContent = `of ${totalRam.toFixed(1)} GB available`;
  document.getElementById("ramUsedPct").textContent = `${usedPct}%`;
  document.getElementById("ramUsedBar").style.width = `${usedPct}%`;
  const lowRam = t.free_ram_gb < 2.5;
  document.getElementById("ramStatusDot").className = `sdot ${lowRam ? "amber" : "emerald"}`;
  document.getElementById("ramStatusText").textContent = lowRam ? "Tight" : "Optimal";

  document.getElementById("planStatus").textContent = `Plan: ${t.active_power_plan}`;

  // Mode toggle button
  const btnMode = document.getElementById("btnToggleMode");
  if (state.gaming_mode_active) {
    btnMode.textContent = "Restore Normal Mode";
    btnMode.classList.add("active-mode");
  } else {
    btnMode.textContent = "Activate Gaming Mode";
    btnMode.classList.remove("active-mode");
  }

  // Slider & presets sync
  if (!sliderDragging) {
    slider.value = Math.min(3800, Math.max(2400, cfg.target_cpu_mhz || 3800));
    readout.textContent = fmtMhz(cfg.target_cpu_mhz);
    syncSliderTrack();
  }
  document.querySelectorAll(".preset-btn").forEach((b) => {
    b.classList.toggle("selected", Number(b.dataset.mhz) === cfg.target_cpu_mhz);
  });

  // Checkboxes & thresholds
  document.getElementById("chkAutoPower").checked = cfg.auto_switch_power_plan;
  document.getElementById("chkAutoTame").checked = cfg.auto_tame_background;
  document.getElementById("chkAutoCool").checked = cfg.auto_cool_step_down;
  document.getElementById("chkAutoRam").checked = cfg.auto_purge_standby_ram;
  document.getElementById("chkAutoDetectLib").checked = cfg.auto_detect_library_games;
  document.getElementById("chkAutoStart").checked = state.autostart_enabled;
  if (document.activeElement.id !== "numGpuHot") document.getElementById("numGpuHot").value = cfg.gpu_hot_threshold_c;
  if (document.activeElement.id !== "numCpuFloor") document.getElementById("numCpuFloor").value = cfg.cpu_throttle_mhz_threshold;

  // Sidebar & Hogs badges
  document.getElementById("gameCountBadge").textContent = cfg.games.length;
  document.getElementById("hogCountBadge").textContent = cfg.background_hogs.length;
  document.getElementById("hogListCount").textContent = cfg.background_hogs.length;
  document.getElementById("hogTotalStat").textContent = cfg.background_hogs.length;
  document.getElementById("hogTamedStat").textContent = state.tamed_count;
  document.getElementById("hogActiveDot").className = `sdot ${state.tamed_count > 0 ? "emerald" : "muted"}`;

  drawChart(latestHistory);
  renderLogs(state.logs);
  renderGames(cfg.games, t.active_game);
  renderHogs(cfg.background_hogs, state.gaming_mode_active);
};

// HiDPI Smooth Spline Dual-Area Chart (IQON style)
function drawChart(history) {
  const canvas = document.getElementById("telemetryChart");
  if (!canvas) return;
  const rect = canvas.parentElement.getBoundingClientRect();
  if (rect.width < 10 || rect.height < 10) return;

  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.floor(rect.width);
  const h = Math.floor(rect.height);
  if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
    canvas.width = Math.floor(w * dpr);
    canvas.height = Math.floor(h * dpr);
  }

  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  // Subtle dashed reference lines
  ctx.save();
  ctx.strokeStyle = "rgba(255, 255, 255, 0.055)";
  ctx.lineWidth = 1;
  ctx.setLineDash([3, 4]);
  for (let i = 1; i <= 3; i++) {
    const y = Math.round((h / 4) * i) + 0.5;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(w, y);
    ctx.stroke();
  }
  ctx.restore();

  if (!history || history.length < 2) return;
  const maxPts = 60;
  const step = w / (maxPts - 1);
  const offset = maxPts - history.length;

  const drawSpline = (vals, min, max, stroke, gradTop, gradBottom) => {
    const pts = vals.map((v, i) => {
      const x = (offset + i) * step;
      const norm = Math.max(0, Math.min(1, (v - min) / (max - min)));
      const y = h - 8 - norm * (h - 18);
      return { x, y };
    });

    const tracePath = () => {
      ctx.beginPath();
      ctx.moveTo(pts[0].x, pts[0].y);
      for (let i = 0; i < pts.length - 1; i++) {
        const xc = (pts[i].x + pts[i + 1].x) * 0.5;
        const yc = (pts[i].y + pts[i + 1].y) * 0.5;
        ctx.quadraticCurveTo(pts[i].x, pts[i].y, xc, yc);
      }
      const last = pts[pts.length - 1];
      ctx.lineTo(last.x, last.y);
    };

    // Area fill gradient
    tracePath();
    ctx.lineTo(pts[pts.length - 1].x, h);
    ctx.lineTo(pts[0].x, h);
    ctx.closePath();
    const grad = ctx.createLinearGradient(0, 0, 0, h);
    grad.addColorStop(0, gradTop);
    grad.addColorStop(1, gradBottom);
    ctx.fillStyle = grad;
    ctx.fill();

    // Glowing crisp stroke
    tracePath();
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1.9;
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    ctx.stroke();
  };

  // Purple GPU Temp area behind emerald CPU Clock curve
  drawSpline(
    history.map((p) => p.gpu_temp),
    35,
    95,
    "#a855f7",
    "rgba(168, 85, 247, 0.28)",
    "rgba(168, 85, 247, 0.01)"
  );
  drawSpline(
    history.map((p) => p.cpu_mhz),
    1500,
    3800,
    "#16c784",
    "rgba(22, 199, 132, 0.24)",
    "rgba(22, 199, 132, 0.01)"
  );
}

const chartWrap = document.querySelector(".chart-wrap");
if (chartWrap && typeof ResizeObserver !== "undefined") {
  let chartRaf = 0;
  new ResizeObserver(() => {
    if (chartRaf) cancelAnimationFrame(chartRaf);
    chartRaf = requestAnimationFrame(() => drawChart(latestHistory));
  }).observe(chartWrap);
}

function renderLogs(logs) {
  const box = document.getElementById("logList");
  const atBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 30;
  document.getElementById("logCount").textContent = `${logs.length} event${logs.length === 1 ? "" : "s"}`;
  box.innerHTML = logs
    .map(
      (l) =>
        `<div class="log-line"><span class="log-time">[${escapeHtml(l.time)}]</span><span class="log-msg ${escapeHtml(l.level)}">${escapeHtml(l.message)}</span></div>`
    )
    .join("");
  if (atBottom) box.scrollTop = box.scrollHeight;
}

function renderGames(games, activeGame) {
  const q = document.getElementById("gameSearch").value.trim().toLowerCase();
  const list = document.getElementById("gamesList");
  const filtered = games.filter(
    (g) =>
      !q ||
      g.name.toLowerCase().includes(q) ||
      g.executables.some((e) => e.toLowerCase().includes(q))
  );

  if (filtered.length === 0) {
    list.innerHTML = `<div class="empty-state">No game profiles match "${escapeHtml(q)}". Try another keyword or click <strong>Add Custom Game</strong>.</div>`;
    return;
  }

  list.innerHTML = "";
  const activeId = activeGame ? activeGame.id : null;
  filtered.forEach((g) => {
    const isRunning = activeId === g.id;
    const row = document.createElement("div");
    row.className = `game-row${isRunning ? " is-running" : ""}`;
    const capVal = g.target_cpu_mhz == null ? "inherit" : String(g.target_cpu_mhz);
    row.innerHTML = `
      <div class="game-left">
        <input type="checkbox" class="iq-check" ${g.enabled ? "checked" : ""} aria-label="Enable ${escapeHtml(g.name)}" />
        <div class="game-info">
          <div class="game-name">
            <span>${escapeHtml(g.name)}</span>
            ${isRunning ? '<span class="tag-pill active">ACTIVE</span>' : ""}
            ${!g.builtin ? '<span class="tag-pill custom">CUSTOM</span>' : ""}
          </div>
          <div class="game-exe">${escapeHtml(g.executables.join(", "))}</div>
        </div>
      </div>
      <div class="game-controls">
        <select class="cap-select" aria-label="CPU cap for ${escapeHtml(g.name)}">
          <option value="inherit" ${capVal === "inherit" ? "selected" : ""}>Global Cap</option>
          <option value="2700" ${capVal === "2700" ? "selected" : ""}>2700 MHz</option>
          <option value="2900" ${capVal === "2900" ? "selected" : ""}>2900 MHz</option>
          <option value="3100" ${capVal === "3100" ? "selected" : ""}>3100 MHz</option>
          <option value="3400" ${capVal === "3400" ? "selected" : ""}>3400 MHz</option>
          <option value="3800" ${capVal === "3800" ? "selected" : ""}>Uncapped</option>
        </select>
        ${!g.builtin ? '<button class="btn-del">Del</button>' : ""}
      </div>
    `;
    row.querySelector('input[type="checkbox"]').onchange = (e) => {
      send({ cmd: "update_game", id: g.id, enabled: e.target.checked });
    };
    row.querySelector("select").onchange = (e) => {
      if (e.target.value === "inherit") {
        send({ cmd: "update_game", id: g.id, clear_target_cpu_mhz: true });
      } else {
        send({ cmd: "update_game", id: g.id, set_target_cpu_mhz: Number(e.target.value) });
      }
    };
    const del = row.querySelector(".btn-del");
    if (del) del.onclick = () => send({ cmd: "delete_game", id: g.id });
    list.appendChild(row);
  });
}

function renderHogs(hogs, gamingActive) {
  const wrap = document.getElementById("hogChips");
  if (!hogs || hogs.length === 0) {
    wrap.innerHTML = `<div class="empty-state">No background hogs configured yet. Add an executable above (e.g. <code>Discord.exe</code>).</div>`;
    return;
  }
  wrap.innerHTML = "";
  hogs.forEach((exe) => {
    const chip = document.createElement("div");
    chip.className = `hog-chip${gamingActive ? " is-taming" : ""}`;
    chip.innerHTML = `
      <i class="sdot ${gamingActive ? "emerald" : "muted"}"></i>
      <span>${escapeHtml(exe)}</span>
      <button title="Remove ${escapeHtml(exe)}" aria-label="Remove ${escapeHtml(exe)}">
        <svg viewBox="0 0 12 12" fill="none" aria-hidden="true">
          <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
        </svg>
      </button>
    `;
    chip.querySelector("button").onclick = () => send({ cmd: "remove_background_hog", exe });
    wrap.appendChild(chip);
  });
}

function fmtDuration(secs) {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  return [h, m, s].map((v) => String(v).padStart(2, "0")).join(":");
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// Request immediate state on load
send({ cmd: "get_state" });

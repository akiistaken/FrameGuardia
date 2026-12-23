/* ==========================================================================
   FrameGuardia Website — Interactive Telemetry Workbench, Release Resolver & UI
   Zero dependencies, progressive enhancement only.
   ========================================================================== */

(function () {
  "use strict";

  /* ------------------------------------------------------------------------
     1. Mobile Navigation Drawer
     ------------------------------------------------------------------------ */
  const menuBtn = document.querySelector("[data-mobile-menu-btn]");
  const mobileNav = document.querySelector("[data-mobile-nav]");
  if (menuBtn && mobileNav) {
    menuBtn.addEventListener("click", () => {
      const open = mobileNav.classList.toggle("is-open");
      menuBtn.setAttribute("aria-expanded", String(open));
    });
  }

  /* ------------------------------------------------------------------------
     2. GitHub Latest Release Resolver (Enhances static fallback download CTA)
     ------------------------------------------------------------------------ */
  const REPO_API = "https://api.github.com/repos/akiistaken/FrameGuardia/releases/latest";
  const downloadLinks = document.querySelectorAll("[data-release-download]");
  const versionBadges = document.querySelectorAll("[data-release-version]");

  if (downloadLinks.length > 0 || versionBadges.length > 0) {
    fetch(REPO_API, { headers: { Accept: "application/vnd.github+json" } })
      .then((res) => (res.ok ? res.json() : null))
      .then((data) => {
        if (!data || !data.tag_name) return;
        const tag = data.tag_name;
        const setupAsset = Array.isArray(data.assets)
          ? data.assets.find((a) => /setup.*\.exe$/i.test(a.name)) ||
            data.assets.find((a) => /\.exe$/i.test(a.name))
          : null;

        versionBadges.forEach((el) => {
          el.textContent = tag;
        });

        if (setupAsset && setupAsset.browser_download_url) {
          downloadLinks.forEach((a) => {
            a.setAttribute("href", setupAsset.browser_download_url);
            a.setAttribute("title", `Download ${setupAsset.name} (${tag})`);
          });
        }
      })
      .catch(() => {
        // Keep static GitHub Releases fallback URL silently.
      });
  }

  /* ------------------------------------------------------------------------
     3. Interactive HUD & Thermal Ceiling Workbench (Homepage)
     ------------------------------------------------------------------------ */
  const workbench = document.querySelector("[data-workbench]");
  if (workbench) {
    const hud = workbench.querySelector("[data-hud]");
    const stateBadge = workbench.querySelector("[data-state-badge]");
    const stateLabel = workbench.querySelector("[data-state-label]");
    const barsWrap = workbench.querySelector("[data-frametime-bars]");
    const pacingNote = workbench.querySelector("[data-pacing-note]");
    const crosshair = workbench.querySelector("[data-crosshair]");

    const valFps = workbench.querySelector("[data-val='fps']");
    const valLow = workbench.querySelector("[data-val='low']");
    const valFt = workbench.querySelector("[data-val='ft']");
    const valGpu = workbench.querySelector("[data-val='gpu']");
    const valCpu = workbench.querySelector("[data-val='cpu']");
    const valLat = workbench.querySelector("[data-val='lat']");

    const THERMAL_PROFILES = {
      uncapped: {
        state: "hot",
        badge: "THERMAL GUARD · SPIKE",
        fps: "218",
        low: "114",
        ft: "4.6 ms",
        gpu: "87°C",
        gpuWarn: true,
        cpu: "4.65 GHz",
        lat: "9.8 ms",
        note: "Frametime spikes · GPU throttling",
        bars: [34, 42, 86, 40, 38, 94, 48, 36, 78, 44, 90, 41, 37, 82, 46, 39, 96, 43, 38, 84, 45, 36, 88, 42],
      },
      "3100": {
        state: "cool",
        badge: "ACTIVE COOL · 3100 MHz",
        fps: "242",
        low: "208",
        ft: "4.1 ms",
        gpu: "74°C",
        gpuWarn: false,
        cpu: "3.10 GHz",
        lat: "5.4 ms",
        note: "Locked pacing · 0% thermal throttle",
        bars: [42, 44, 43, 45, 42, 43, 44, 41, 43, 44, 42, 45, 43, 42, 44, 43, 42, 44, 43, 41, 44, 43, 42, 43],
      },
      "2700": {
        state: "cool",
        badge: "SILENT COOL · 2700 MHz",
        fps: "226",
        low: "204",
        ft: "4.4 ms",
        gpu: "68°C",
        gpuWarn: false,
        cpu: "2.70 GHz",
        lat: "5.8 ms",
        note: "Ultra-cool laptop profile · steady 1% lows",
        bars: [45, 46, 45, 47, 45, 46, 45, 46, 45, 47, 46, 45, 46, 45, 45, 46, 45, 46, 45, 46, 45, 46, 45, 46],
      },
    };

    // Create 24 frametime bars once
    if (barsWrap && barsWrap.children.length === 0) {
      for (let i = 0; i < 24; i++) {
        barsWrap.appendChild(document.createElement("span"));
      }
    }

    let currentCap = "3100";
    let currentAccent = "#16c784";

    function applyThermalProfile(capKey) {
      const p = THERMAL_PROFILES[capKey] || THERMAL_PROFILES["3100"];
      currentCap = capKey;

      if (stateBadge) stateBadge.setAttribute("data-state", p.state);
      if (stateLabel) stateLabel.textContent = p.badge;
      if (valFps) valFps.textContent = p.fps;
      if (valLow) valLow.textContent = p.low;
      if (valFt) valFt.textContent = p.ft;
      if (valGpu) {
        valGpu.textContent = p.gpu;
        valGpu.classList.toggle("hud-v--warn", p.gpuWarn);
      }
      if (valCpu) valCpu.textContent = p.cpu;
      if (valLat) valLat.textContent = p.lat;
      if (pacingNote) pacingNote.textContent = p.note;

      if (barsWrap) {
        const spans = barsWrap.querySelectorAll("span");
        spans.forEach((bar, idx) => {
          const pct = p.bars[idx] || 42;
          bar.style.height = `${pct}%`;
          bar.style.backgroundColor =
            p.gpuWarn && pct > 70 ? "#f59e0b" : currentAccent;
        });
      }
    }

    // Ceiling preset buttons
    const capButtons = workbench.querySelectorAll("[data-cap]");
    capButtons.forEach((btn) => {
      btn.addEventListener("click", () => {
        capButtons.forEach((b) => b.setAttribute("aria-pressed", "false"));
        btn.setAttribute("aria-pressed", "true");
        applyThermalProfile(btn.getAttribute("data-cap"));
      });
    });

    // Layout buttons
    const layoutButtons = workbench.querySelectorAll("[data-hud-layout]");
    layoutButtons.forEach((btn) => {
      btn.addEventListener("click", () => {
        layoutButtons.forEach((b) => b.setAttribute("aria-pressed", "false"));
        btn.setAttribute("aria-pressed", "true");
        if (hud) hud.setAttribute("data-layout", btn.getAttribute("data-hud-layout"));
      });
    });

    // Accent swatches
    const swatchButtons = workbench.querySelectorAll("[data-accent]");
    swatchButtons.forEach((btn) => {
      btn.addEventListener("click", () => {
        swatchButtons.forEach((b) => b.setAttribute("aria-pressed", "false"));
        btn.setAttribute("aria-pressed", "true");
        currentAccent = btn.getAttribute("data-accent") || "#16c784";
        workbench.style.setProperty("--hud-accent", currentAccent);
        applyThermalProfile(currentCap);
      });
    });

    // Crosshair toggle
    const xhairBtn = workbench.querySelector("[data-crosshair-toggle]");
    if (xhairBtn && crosshair) {
      xhairBtn.addEventListener("click", () => {
        const next = xhairBtn.getAttribute("aria-pressed") !== "true";
        xhairBtn.setAttribute("aria-pressed", String(next));
        crosshair.classList.toggle("is-visible", next);
      });
    }

    applyThermalProfile("3100");
  }

  /* ------------------------------------------------------------------------
     4. Copy Command Buttons
     ------------------------------------------------------------------------ */
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const targetId = btn.getAttribute("data-copy-target");
      const codeEl = targetId ? document.getElementById(targetId) : null;
      if (!codeEl || !navigator.clipboard) return;
      navigator.clipboard.writeText(codeEl.textContent.trim()).then(() => {
        const prev = btn.textContent;
        btn.textContent = "Copied";
        setTimeout(() => {
          btn.textContent = prev;
        }, 1600);
      });
    });
  });

  /* ------------------------------------------------------------------------
     5. Supported Games Search & Category Filter (/supported-games/)
     ------------------------------------------------------------------------ */
  const gameSearch = document.querySelector("[data-game-search]");
  const gameCards = Array.from(document.querySelectorAll("[data-game-card]"));
  const filterBtns = Array.from(document.querySelectorAll("[data-game-filter]"));
  const gameCountEl = document.querySelector("[data-game-count]");
  const gameEmptyEl = document.querySelector("[data-game-empty]");

  if (gameCards.length > 0) {
    let activeCategory = "all";

    function updateGameFilter() {
      const query = (gameSearch ? gameSearch.value : "").trim().toLowerCase();
      let visible = 0;

      gameCards.forEach((card) => {
        const cat = (card.getAttribute("data-category") || "").toLowerCase();
        const hay = (card.getAttribute("data-search") || "").toLowerCase();
        const matchesCat = activeCategory === "all" || cat === activeCategory;
        const matchesQuery = !query || hay.includes(query);
        const show = matchesCat && matchesQuery;
        card.hidden = !show;
        if (show) visible++;
      });

      if (gameCountEl) {
        gameCountEl.textContent = `${visible} of ${gameCards.length} built-in profiles`;
      }
      if (gameEmptyEl) {
        gameEmptyEl.hidden = visible > 0;
      }
    }

    if (gameSearch) {
      gameSearch.addEventListener("input", updateGameFilter);
    }

    filterBtns.forEach((btn) => {
      btn.addEventListener("click", () => {
        filterBtns.forEach((b) => b.setAttribute("aria-pressed", "false"));
        btn.setAttribute("aria-pressed", "true");
        activeCategory = btn.getAttribute("data-game-filter") || "all";
        updateGameFilter();
      });
    });

    updateGameFilter();
  }
})();

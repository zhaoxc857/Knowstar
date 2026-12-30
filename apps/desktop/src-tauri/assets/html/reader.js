(function () {
  "use strict";

  const isZh = (document.documentElement.lang || "").toLowerCase().startsWith("zh");
  const T = isZh
    ? {
        copiedLatex: "已复制 LaTeX 公式",
        copiedCode: "已复制代码",
        copiedMermaid: "已复制 Mermaid 源码",
        copyLatexHint: "点击复制 LaTeX",
        copy: "复制",
        copied: "已复制",
        wrap: "换行",
        source: "源码",
        diagram: "图表",
        fit: "重置",
        fullscreen: "全屏",
        downloadSvg: "下载 SVG",
        filterRows: "筛选表格内容…",
        rowsShown: (a, b) => `显示 ${a} / ${b} 行`,
        jumpRef: "跳至参考来源",
        backPos: "返回阅读位置",
        showAnswer: "查看参考答案与解析",
        draft: "我的作答",
        draftHint: "先写下思路，再对照解析。仅本次查看，不保存或评分。",
        hideAnswer: "收起答案与解析",
        foldedCount: (n) => `已折叠 ${n} 项`,
        readingStats: (w, m) => `${w.toLocaleString()} 字 · 约 ${m} 分钟`,
        checklistStats: (done, total) => `清单 ${done}/${total}`,
        noToc: "本文暂无多级标题",
        mermaidError: "Mermaid 图表渲染失败，已保留源码：",
        close: "关闭",
        lightboxTitle: "图表预览",
      }
    : {
        copiedLatex: "Copied LaTeX source",
        copiedCode: "Code copied",
        copiedMermaid: "Mermaid source copied",
        copyLatexHint: "Click to copy LaTeX",
        copy: "Copy",
        copied: "Copied",
        wrap: "Wrap",
        source: "Source",
        diagram: "Diagram",
        fit: "Reset",
        fullscreen: "Fullscreen",
        downloadSvg: "Download SVG",
        filterRows: "Filter table rows…",
        rowsShown: (a, b) => `${a} / ${b} rows`,
        jumpRef: "Jump to source",
        backPos: "Back to reading",
        showAnswer: "Show Answer & Explanation",
        draft: "My answer",
        draftHint: "Try it first and compare. Your answer is temporary and ungraded.",
        hideAnswer: "Hide Answer & Explanation",
        foldedCount: (n) => `${n} collapsed`,
        readingStats: (w, m) => `${w.toLocaleString()} words · ~${m} min`,
        checklistStats: (done, total) => `Tasks ${done}/${total}`,
        noToc: "No section headings",
        mermaidError: "Failed to render Mermaid diagram; showing source:",
        close: "Close",
        lightboxTitle: "Preview",
      };

  const article = document.getElementById("ks-article");
  if (!article) return;

  // Lightweight document key for localStorage persistence
  function hashKey(str) {
    let h = 2166136261;
    for (let i = 0; i < str.length; i++) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    return "ks_reader_" + (h >>> 0).toString(36);
  }
  const DOC_KEY = hashKey((document.title || "doc") + "|" + article.textContent.slice(0, 120));

  function storageGet(key, fallback) {
    try {
      const v = window.localStorage.getItem(key);
      return v === null ? fallback : v;
    } catch {
      return fallback;
    }
  }

  function storageSet(key, value) {
    try {
      window.localStorage.setItem(key, value);
    } catch {
      // Ignore storage restrictions on file:// or private browsing
    }
  }

  // Toast helper
  const toastEl = document.getElementById("ks-toast");
  let toastTimer = null;
  function showToast(msg) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.classList.add("is-visible");
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toastEl.classList.remove("is-visible"), 1900);
  }

  // Clipboard helper (works on file:// without HTTPS)
  function copyText(text, successMsg) {
    const fallback = () => {
      try {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        document.execCommand("copy");
        ta.remove();
        if (successMsg) showToast(successMsg);
      } catch {
        // No-op
      }
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(
        () => {
          if (successMsg) showToast(successMsg);
        },
        fallback,
      );
    } else {
      fallback();
    }
  }

  // ---------------------------------------------------------------------------
  // 1. Theme, Font, Width & Focus Preferences
  // ---------------------------------------------------------------------------
  const root = document.documentElement;
  let currentTheme = storageGet("ks_reader_theme", "");
  if (!currentTheme) {
    currentTheme =
      window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light";
  }
  let currentFontSize = parseInt(storageGet("ks_reader_fontsize", "16"), 10) || 16;
  let currentFont = storageGet("ks_reader_font", "sans");
  let currentWidth = storageGet("ks_reader_width", "standard");

  const mermaidRenderers = [];

  function applyTheme(theme, rerenderDiagrams) {
    currentTheme = theme;
    root.setAttribute("data-theme", theme);
    storageSet("ks_reader_theme", theme);
    document.querySelectorAll("[data-set-theme]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.getAttribute("data-set-theme") === theme);
    });
    if (rerenderDiagrams) {
      mermaidRenderers.forEach((fn) => fn());
    }
  }

  function applyFontSize(px) {
    currentFontSize = Math.max(13, Math.min(22, px));
    root.style.setProperty("--ks-font-size", currentFontSize + "px");
    storageSet("ks_reader_fontsize", String(currentFontSize));
    const lbl = document.getElementById("ks-fontsize-val");
    if (lbl) lbl.textContent = currentFontSize + "px";
  }

  function applyFont(font) {
    currentFont = font;
    root.setAttribute("data-font", font);
    storageSet("ks_reader_font", font);
    document.querySelectorAll("[data-set-font]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.getAttribute("data-set-font") === font);
    });
  }

  function applyWidth(width) {
    currentWidth = width;
    root.setAttribute("data-width", width);
    storageSet("ks_reader_width", width);
    document.querySelectorAll("[data-set-width]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.getAttribute("data-set-width") === width);
    });
  }

  applyTheme(currentTheme, false);
  applyFontSize(currentFontSize);
  applyFont(currentFont);
  applyWidth(currentWidth);

  document.querySelectorAll("[data-set-theme]").forEach((btn) => {
    btn.addEventListener("click", () => applyTheme(btn.getAttribute("data-set-theme"), true));
  });
  document.querySelectorAll("[data-set-font]").forEach((btn) => {
    btn.addEventListener("click", () => applyFont(btn.getAttribute("data-set-font")));
  });
  document.querySelectorAll("[data-set-width]").forEach((btn) => {
    btn.addEventListener("click", () => applyWidth(btn.getAttribute("data-set-width")));
  });

  const btnFontDec = document.getElementById("ks-font-dec");
  const btnFontReset = document.getElementById("ks-font-reset");
  const btnFontInc = document.getElementById("ks-font-inc");
  if (btnFontDec) btnFontDec.addEventListener("click", () => applyFontSize(currentFontSize - 1));
  if (btnFontReset) btnFontReset.addEventListener("click", () => applyFontSize(16));
  if (btnFontInc) btnFontInc.addEventListener("click", () => applyFontSize(currentFontSize + 1));

  // Settings popover toggle
  const settingsBtn = document.getElementById("ks-settings-btn");
  const settingsPop = document.getElementById("ks-settings-popover");
  if (settingsBtn && settingsPop) {
    settingsBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const open = settingsPop.classList.toggle("is-open");
      settingsBtn.setAttribute("aria-expanded", String(open));
    });
    document.addEventListener("click", (e) => {
      if (!settingsPop.contains(e.target) && e.target !== settingsBtn) {
        settingsPop.classList.remove("is-open");
        settingsBtn.setAttribute("aria-expanded", "false");
      }
    });
  }

  // Theme quick-cycle button on topbar
  const quickThemeBtn = document.getElementById("ks-theme-cycle-btn");
  if (quickThemeBtn) {
    quickThemeBtn.addEventListener("click", () => {
      const order = ["light", "sepia", "dark"];
      const next = order[(order.indexOf(currentTheme) + 1) % order.length];
      applyTheme(next, true);
    });
  }

  // Sidebar & Focus mode
  const sidebarToggle = document.getElementById("ks-sidebar-toggle");
  const sidebarBackdrop = document.getElementById("ks-sidebar-backdrop");
  const focusBtn = document.getElementById("ks-focus-btn");
  const printBtn = document.getElementById("ks-print-btn");

  function toggleSidebar() {
    if (window.innerWidth <= 980) {
      document.body.classList.toggle("ks-sidebar-open-mobile");
    } else {
      document.body.classList.toggle("ks-sidebar-collapsed");
    }
  }

  if (sidebarToggle) sidebarToggle.addEventListener("click", toggleSidebar);
  if (sidebarBackdrop) {
    sidebarBackdrop.addEventListener("click", () => {
      document.body.classList.remove("ks-sidebar-open-mobile");
    });
  }

  if (focusBtn) {
    focusBtn.addEventListener("click", () => {
      const on = document.body.classList.toggle("ks-focus-mode");
      focusBtn.setAttribute("aria-pressed", String(on));
    });
  }

  if (printBtn) {
    printBtn.addEventListener("click", () => window.print());
  }

  // ---------------------------------------------------------------------------
  // 2. Interactive Citations & Source Preview Popover
  // ---------------------------------------------------------------------------
  const studyRefMap = new Map();
  const refTables = new Set();

  // Locate KnowStar reference table ("参考来源" / "References")
  const allHeadingsInitial = Array.from(article.querySelectorAll("h1, h2, h3"));
  allHeadingsInitial.forEach((h) => {
    const txt = (h.textContent || "").trim();
    if (txt === "参考来源" || txt === "References") {
      let sib = h.nextElementSibling;
      while (sib && !/^H[1-3]$/.test(sib.tagName)) {
        const tbl = sib.matches("table") ? sib : sib.querySelector("table");
        if (tbl) {
          refTables.add(tbl);
          const rows = Array.from(tbl.querySelectorAll("tbody tr"));
          rows.forEach((tr) => {
            const cells = tr.querySelectorAll("td");
            if (cells.length >= 4) {
              const rawIdx = (cells[0].textContent || "").trim();
              const m = rawIdx.match(/^\[(\d+)\]$/);
              if (m) {
                const idx = m[1];
                tr.id = "ks-ref-" + idx;
                studyRefMap.set(idx, {
                  index: idx,
                  material: (cells[1].textContent || "").trim(),
                  section: (cells[2].textContent || "").trim(),
                  pages: (cells[3].textContent || "").trim(),
                  excerpt: cells[4] ? (cells[4].textContent || "").trim() : "",
                  sectionCell: cells[2],
                  excerptCell: cells[4],
                  targetEl: tr,
                });
              }
            }
          });
          break;
        }
        sib = sib.nextElementSibling;
      }
    }
  });

  // Enhance inline `[label][N]` citations when a matching reference row exists
  if (studyRefMap.size > 0) {
    const citeRe = /\[([^\[\]\n]{1,40})\]\[(\d{1,4})\]/g;
    const walker = document.createTreeWalker(article, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (!node.nodeValue || !node.nodeValue.includes("][")) return NodeFilter.FILTER_REJECT;
        const p = node.parentElement;
        if (!p) return NodeFilter.FILTER_REJECT;
        if (p.closest("code, pre, script, style, .math-inline, .math-block, a, button")) {
          return NodeFilter.FILTER_REJECT;
        }
        for (const rt of refTables) {
          if (rt.contains(p)) return NodeFilter.FILTER_REJECT;
        }
        return NodeFilter.FILTER_ACCEPT;
      },
    });
    const textNodes = [];
    let cur;
    while ((cur = walker.nextNode())) textNodes.push(cur);

    textNodes.forEach((node) => {
      const val = node.nodeValue;
      citeRe.lastIndex = 0;
      let match;
      let lastIdx = 0;
      let replaced = false;
      const frag = document.createDocumentFragment();
      while ((match = citeRe.exec(val)) !== null) {
        const label = match[1];
        const refIdx = match[2];
        if (!studyRefMap.has(refIdx)) continue;
        replaced = true;
        if (match.index > lastIdx) {
          frag.appendChild(document.createTextNode(val.slice(lastIdx, match.index)));
        }
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "ks-cite-pill";
        btn.setAttribute("data-study-ref", refIdx);
        btn.textContent = label + " [" + refIdx + "]";
        frag.appendChild(btn);
        lastIdx = match.index + match[0].length;
      }
      if (replaced) {
        if (lastIdx < val.length) {
          frag.appendChild(document.createTextNode(val.slice(lastIdx)));
        }
        node.parentNode.replaceChild(frag, node);
      }
    });
  }

  // Citation Popover controller
  const citePop = document.getElementById("ks-cite-popover");
  const jumpBackFab = document.getElementById("ks-jump-back-fab");
  let lastScrollBeforeJump = null;
  let citeHideTimer = null;

  // Source cells have already been typeset. Copy only the rendered formula
  // nodes; keep all other source content inert, including embedded links.
  function sourcePreview(target, cell, fallback) {
    if (!cell || !cell.querySelector(".katex")) {
      target.textContent = fallback;
      return;
    }
    for (const node of cell.childNodes) {
      const math = node.nodeType === Node.ELEMENT_NODE && node.matches(".math-inline")
        ? node.querySelector(":scope > .katex")
        : null;
      target.append(math ? math.cloneNode(true) : node.textContent || "");
    }
  }

  function showCitePopover(anchorEl, info) {
    if (!citePop || !info) return;
    if (citeHideTimer) clearTimeout(citeHideTimer);
    citePop.textContent = "";

    const head = document.createElement("div");
    head.className = "ks-cite-pop-head";
    const titleSpan = document.createElement("span");
    titleSpan.className = "ks-cite-pop-title";
    titleSpan.textContent = info.material || "Reference";
    head.appendChild(titleSpan);
    if (info.pages) {
      const pg = document.createElement("span");
      pg.className = "ks-cite-pop-page";
      pg.textContent = info.pages;
      head.appendChild(pg);
    }
    citePop.appendChild(head);

    if (info.section) {
      const sec = document.createElement("div");
      sec.className = "ks-cite-pop-sec";
      sourcePreview(sec, info.sectionCell, info.section);
      citePop.appendChild(sec);
    }

    if (info.excerpt) {
      const ex = document.createElement("p");
      ex.className = "ks-cite-pop-excerpt";
      sourcePreview(ex, info.excerptCell, info.excerpt);
      citePop.appendChild(ex);
    }

    if (info.targetEl) {
      const foot = document.createElement("div");
      foot.className = "ks-cite-pop-foot";
      const jumpBtn = document.createElement("button");
      jumpBtn.type = "button";
      jumpBtn.className = "ks-tool-chip is-active";
      jumpBtn.textContent = T.jumpRef;
      jumpBtn.addEventListener("click", () => {
        lastScrollBeforeJump = window.scrollY;
        if (jumpBackFab) jumpBackFab.classList.add("is-visible");
        citePop.classList.remove("is-open");
        unfoldAncestors(info.targetEl);
        info.targetEl.scrollIntoView({ behavior: "smooth", block: "center" });
        info.targetEl.classList.remove("ks-flash-highlight");
        void info.targetEl.offsetWidth;
        info.targetEl.classList.add("ks-flash-highlight");
      });
      foot.appendChild(jumpBtn);
      citePop.appendChild(foot);
    }

    citePop.classList.add("is-open");
    const rect = anchorEl.getBoundingClientRect();
    const popW = citePop.offsetWidth || 350;
    const popH = citePop.offsetHeight || 160;
    let left = rect.left;
    if (left + popW > window.innerWidth - 12) left = window.innerWidth - popW - 12;
    if (left < 12) left = 12;
    let top = rect.bottom + 8;
    if (top + popH > window.innerHeight - 12) {
      top = Math.max(12, rect.top - popH - 8);
    }
    citePop.style.left = left + "px";
    citePop.style.top = top + "px";
  }

  function scheduleCiteHide() {
    if (citeHideTimer) clearTimeout(citeHideTimer);
    citeHideTimer = setTimeout(() => {
      if (citePop) citePop.classList.remove("is-open");
    }, 220);
  }

  if (citePop) {
    citePop.addEventListener("mouseenter", () => {
      if (citeHideTimer) clearTimeout(citeHideTimer);
    });
    citePop.addEventListener("mouseleave", scheduleCiteHide);
  }

  if (jumpBackFab) {
    jumpBackFab.addEventListener("click", () => {
      if (lastScrollBeforeJump !== null) {
        window.scrollTo({ top: lastScrollBeforeJump, behavior: "smooth" });
        lastScrollBeforeJump = null;
      }
      jumpBackFab.classList.remove("is-visible");
    });
  }

  article.querySelectorAll(".ks-cite-pill[data-study-ref]").forEach((pill) => {
    const info = studyRefMap.get(pill.getAttribute("data-study-ref"));
    if (!info) return;
    pill.addEventListener("mouseenter", () => showCitePopover(pill, info));
    pill.addEventListener("mouseleave", scheduleCiteHide);
    pill.addEventListener("click", (e) => {
      e.stopPropagation();
      showCitePopover(pill, info);
    });
  });

  // Also preview academic bibliography links <a href="#ref-...">
  article.querySelectorAll('a[href^="#ref-"]').forEach((link) => {
    const targetId = (link.getAttribute("href") || "").slice(1);
    const targetLi = document.getElementById(targetId);
    if (!targetLi) return;
    const info = {
      material: link.textContent || targetId,
      section: "",
      pages: "",
      excerpt: (targetLi.textContent || "").trim(),
      targetEl: targetLi,
    };
    link.addEventListener("mouseenter", () => showCitePopover(link, info));
    link.addEventListener("mouseleave", scheduleCiteHide);
  });

  document.addEventListener("click", (e) => {
    if (citePop && !citePop.contains(e.target) && !e.target.closest(".ks-cite-pill")) {
      citePop.classList.remove("is-open");
    }
  });

  // ---------------------------------------------------------------------------
  // 3. KaTeX Math Rendering + Click-to-Copy LaTeX
  // ---------------------------------------------------------------------------
  function renderAllMath() {
    if (typeof window.katex === "undefined") return;
    const nodes = article.querySelectorAll(".math-block, .math-inline");
    nodes.forEach((el) => {
      const raw = (el.textContent || "").trim();
      const isDisplay =
        el.classList.contains("math-block") || el.classList.contains("math-display");
      let tex = raw;
      if (tex.startsWith("$$") && tex.endsWith("$$") && tex.length >= 4) {
        tex = tex.slice(2, -2).trim();
      } else if (tex.startsWith("$") && tex.endsWith("$") && tex.length >= 2) {
        tex = tex.slice(1, -1).trim();
      }
      if (!tex) return;
      el.dataset.latex = tex;
      el.title = T.copyLatexHint;
      if (el.classList.contains("math-block")) {
        el.setAttribute("data-copy-hint", T.copyLatexHint);
      }
      try {
        // Match the desktop reader's display-only compatibility rules.
        // Retain the complete source in data-latex for copy and export.
        let display = tex.replace(/\\\\|\\color(\{[a-zA-Z]+\})(?=\{)/g,
          (token, name) => name ? "\\textcolor" + name : token);
        if (display.includes("\\begin{array}")) {
          display = display
            .replace(/\\begin\{array\}\{((?:[clr| ]|@\{(?:\\q?quad)?\}){1,64})\}/g,
              (_, spec) => "\\begin{array}{" + spec.replace(/@\{(?:\\q?quad)?\}/g, "") + "}")
            .replace(/\\cline\{[1-9]\d?-[1-9]\d?\}/g, " ");
        }
        window.katex.render(display, el, {
          maxSize: 20,
          displayMode: isDisplay,
          throwOnError: false,
          strict: false,
          trust: false,
        });
      } catch {
        // Keep raw TeX fallback
      }
      el.addEventListener("click", (e) => {
        if (window.getSelection && String(window.getSelection()).length > 0) return;
        e.stopPropagation();
        copyText(el.dataset.latex || tex, T.copiedLatex);
      });
    });
  }
  renderAllMath();

  // ---------------------------------------------------------------------------
  // 4. Fullscreen Lightbox (Images + Mermaid Diagrams)
  // ---------------------------------------------------------------------------
  const lightbox = document.getElementById("ks-lightbox");
  const lightboxTitle = document.getElementById("ks-lightbox-title");
  const lightboxCanvas = document.getElementById("ks-lightbox-canvas");
  const lightboxStage = document.getElementById("ks-lightbox-stage");
  const lightboxZoomVal = document.getElementById("ks-lightbox-zoom");
  let lbScale = 1;
  let lbTx = 0;
  let lbTy = 0;

  function applyLightboxTransform() {
    if (lightboxStage) {
      lightboxStage.style.transform = `translate(${lbTx}px, ${lbTy}px) scale(${lbScale})`;
    }
    if (lightboxZoomVal) {
      lightboxZoomVal.textContent = Math.round(lbScale * 100) + "%";
    }
  }

  function openLightbox(title, contentEl) {
    if (!lightbox || !lightboxStage) return;
    lbScale = 1;
    lbTx = 0;
    lbTy = 0;
    if (lightboxTitle) lightboxTitle.textContent = title || T.lightboxTitle;
    lightboxStage.textContent = "";
    lightboxStage.appendChild(contentEl);
    applyLightboxTransform();
    lightbox.classList.add("is-open");
  }

  function closeLightbox() {
    if (lightbox) lightbox.classList.remove("is-open");
  }

  if (lightbox && lightboxCanvas) {
    document.getElementById("ks-lb-zoom-in")?.addEventListener("click", () => {
      lbScale = Math.min(5, lbScale * 1.25);
      applyLightboxTransform();
    });
    document.getElementById("ks-lb-zoom-out")?.addEventListener("click", () => {
      lbScale = Math.max(0.25, lbScale / 1.25);
      applyLightboxTransform();
    });
    document.getElementById("ks-lb-reset")?.addEventListener("click", () => {
      lbScale = 1;
      lbTx = 0;
      lbTy = 0;
      applyLightboxTransform();
    });
    document.getElementById("ks-lb-close")?.addEventListener("click", closeLightbox);
    lightboxCanvas.addEventListener("click", (e) => {
      if (e.target === lightboxCanvas) closeLightbox();
    });
    lightboxCanvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const factor = e.deltaY < 0 ? 1.15 : 1 / 1.15;
        lbScale = Math.max(0.25, Math.min(5, lbScale * factor));
        applyLightboxTransform();
      },
      { passive: false },
    );
    let dragging = false;
    let sx = 0;
    let sy = 0;
    lightboxCanvas.addEventListener("pointerdown", (e) => {
      if (e.target === lightboxCanvas) return;
      dragging = true;
      sx = e.clientX - lbTx;
      sy = e.clientY - lbTy;
      lightboxCanvas.classList.add("is-dragging");
      lightboxCanvas.setPointerCapture?.(e.pointerId);
    });
    lightboxCanvas.addEventListener("pointermove", (e) => {
      if (!dragging) return;
      lbTx = e.clientX - sx;
      lbTy = e.clientY - sy;
      applyLightboxTransform();
    });
    const endDrag = () => {
      dragging = false;
      lightboxCanvas.classList.remove("is-dragging");
    };
    lightboxCanvas.addEventListener("pointerup", endDrag);
    lightboxCanvas.addEventListener("pointercancel", endDrag);
  }

  // Click any figure image to inspect in lightbox
  article.querySelectorAll("figure img").forEach((img) => {
    img.addEventListener("click", () => {
      const clone = document.createElement("img");
      clone.src = img.src;
      clone.alt = img.alt || "";
      openLightbox(img.alt || T.lightboxTitle, clone);
    });
  });

  // ---------------------------------------------------------------------------
  // 5. Interactive Mermaid Diagrams (Pan / Zoom / Fullscreen / Source / Download)
  // ---------------------------------------------------------------------------
  let mermaidCounter = 0;
  let mermaidChain = Promise.resolve();

  function setupMermaidDiagrams() {
    const codeNodes = Array.from(article.querySelectorAll("pre > code.language-mermaid"));
    if (codeNodes.length === 0) return;

    codeNodes.forEach((codeEl) => {
      const pre = codeEl.parentElement;
      if (!pre) return;
      const src = codeEl.textContent || "";

      const card = document.createElement("div");
      card.className = "ks-mermaid-card";

      const bar = document.createElement("div");
      bar.className = "ks-mermaid-bar";
      const badge = document.createElement("span");
      badge.className = "ks-mermaid-badge";
      badge.textContent = "Mermaid";
      bar.appendChild(badge);

      const tools = document.createElement("div");
      tools.className = "ks-mermaid-tools";
      const btnOut = document.createElement("button");
      btnOut.type = "button";
      btnOut.className = "ks-tool-chip";
      btnOut.textContent = "−";
      const zoomSpan = document.createElement("span");
      zoomSpan.className = "ks-zoom-readout";
      zoomSpan.textContent = "100%";
      const btnIn = document.createElement("button");
      btnIn.type = "button";
      btnIn.className = "ks-tool-chip";
      btnIn.textContent = "+";
      const btnFit = document.createElement("button");
      btnFit.type = "button";
      btnFit.className = "ks-tool-chip";
      btnFit.textContent = T.fit;
      const btnFull = document.createElement("button");
      btnFull.type = "button";
      btnFull.className = "ks-tool-chip";
      btnFull.textContent = T.fullscreen;
      const btnSrc = document.createElement("button");
      btnSrc.type = "button";
      btnSrc.className = "ks-tool-chip";
      btnSrc.textContent = T.source;
      const btnCopy = document.createElement("button");
      btnCopy.type = "button";
      btnCopy.className = "ks-tool-chip";
      btnCopy.textContent = T.copy;
      const btnDl = document.createElement("button");
      btnDl.type = "button";
      btnDl.className = "ks-tool-chip";
      btnDl.textContent = T.downloadSvg;

      tools.append(btnOut, zoomSpan, btnIn, btnFit, btnFull, btnSrc, btnCopy, btnDl);
      bar.appendChild(tools);
      card.appendChild(bar);

      const viewport = document.createElement("div");
      viewport.className = "ks-mermaid-viewport";
      const stage = document.createElement("div");
      stage.className = "ks-mermaid-stage";
      viewport.appendChild(stage);
      card.appendChild(viewport);

      const srcPre = document.createElement("pre");
      srcPre.className = "ks-mermaid-source";
      const srcCode = document.createElement("code");
      srcCode.textContent = src;
      srcPre.appendChild(srcCode);
      card.appendChild(srcPre);

      pre.replaceWith(card);

      let scale = 1;
      let tx = 0;
      let ty = 0;
      let renderedSvg = "";

      function applyTransform() {
        stage.style.transform = `translate(${tx}px, ${ty}px) scale(${scale})`;
        zoomSpan.textContent = Math.round(scale * 100) + "%";
      }

      btnIn.addEventListener("click", () => {
        scale = Math.min(4, scale * 1.25);
        applyTransform();
      });
      btnOut.addEventListener("click", () => {
        scale = Math.max(0.3, scale / 1.25);
        applyTransform();
      });
      btnFit.addEventListener("click", () => {
        scale = 1;
        tx = 0;
        ty = 0;
        applyTransform();
      });
      btnSrc.addEventListener("click", () => {
        const open = srcPre.classList.toggle("is-open");
        btnSrc.classList.toggle("is-active", open);
      });
      btnCopy.addEventListener("click", () => copyText(src, T.copiedMermaid));
      btnDl.addEventListener("click", () => {
        if (!renderedSvg) return;
        const a = document.createElement("a");
        a.href = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(renderedSvg);
        a.download = "diagram.svg";
        document.body.appendChild(a);
        a.click();
        a.remove();
      });
      btnFull.addEventListener("click", () => {
        const svgEl = stage.querySelector("svg");
        if (!svgEl) return;
        const clone = svgEl.cloneNode(true);
        openLightbox("Mermaid " + T.diagram, clone);
      });

      // Pan & Ctrl+wheel zoom inside card viewport
      let dragging = false;
      let sx = 0;
      let sy = 0;
      viewport.addEventListener("pointerdown", (e) => {
        dragging = true;
        sx = e.clientX - tx;
        sy = e.clientY - ty;
        viewport.classList.add("is-dragging");
        viewport.setPointerCapture?.(e.pointerId);
      });
      viewport.addEventListener("pointermove", (e) => {
        if (!dragging) return;
        tx = e.clientX - sx;
        ty = e.clientY - sy;
        applyTransform();
      });
      const stopDrag = () => {
        dragging = false;
        viewport.classList.remove("is-dragging");
      };
      viewport.addEventListener("pointerup", stopDrag);
      viewport.addEventListener("pointercancel", stopDrag);
      viewport.addEventListener(
        "wheel",
        (e) => {
          if (!e.ctrlKey && !e.metaKey) return;
          e.preventDefault();
          const factor = e.deltaY < 0 ? 1.15 : 1 / 1.15;
          scale = Math.max(0.3, Math.min(4, scale * factor));
          applyTransform();
        },
        { passive: false },
      );

      const renderDiagram = () => {
        if (typeof window.mermaid === "undefined") {
          srcPre.classList.add("is-open");
          return;
        }
        mermaidChain = mermaidChain.then(async () => {
          mermaidCounter += 1;
          const rid = "ks_html_mmd_" + mermaidCounter;
          try {
            window.mermaid.initialize({
              startOnLoad: false,
              securityLevel: "strict",
              theme: currentTheme === "dark" ? "dark" : "default",
              flowchart: { useMaxWidth: true, curve: "basis" },
            });
            const res = await window.mermaid.render(rid, src);
            renderedSvg = res.svg;
            stage.innerHTML = res.svg;
            const orphan = document.getElementById("d" + rid);
            if (orphan) orphan.remove();
          } catch (err) {
            const orphan1 = document.getElementById(rid);
            const orphan2 = document.getElementById("d" + rid);
            if (orphan1) orphan1.remove();
            if (orphan2) orphan2.remove();
            stage.textContent = "";
            const errBox = document.createElement("div");
            errBox.className = "ks-mermaid-error";
            errBox.textContent = T.mermaidError + " " + (err && err.message ? err.message : "");
            stage.appendChild(errBox);
            srcPre.classList.add("is-open");
          }
        });
      };

      mermaidRenderers.push(renderDiagram);
      renderDiagram();
    });
  }
  setupMermaidDiagrams();

  // ---------------------------------------------------------------------------
  // 6. Interactive Code Blocks (Language Tag + Wrap + Copy)
  // ---------------------------------------------------------------------------
  Array.from(article.querySelectorAll("pre")).forEach((pre) => {
    if (pre.closest(".ks-mermaid-card")) return;
    const code = pre.querySelector("code");
    if (!code) return;
    const cls = code.className || "";
    const langMatch = cls.match(/\blanguage-([^\s]+)/);
    const lang = langMatch ? langMatch[1] : "text";

    const wrap = document.createElement("div");
    wrap.className = "ks-code-wrap";
    const header = document.createElement("div");
    header.className = "ks-code-header";

    const langSpan = document.createElement("span");
    langSpan.className = "ks-code-lang";
    langSpan.textContent = lang;

    const actions = document.createElement("div");
    actions.className = "ks-code-actions";
    const wrapBtn = document.createElement("button");
    wrapBtn.type = "button";
    wrapBtn.className = "ks-tool-chip";
    wrapBtn.textContent = T.wrap;
    wrapBtn.addEventListener("click", () => {
      const on = wrap.classList.toggle("is-wrapped");
      wrapBtn.classList.toggle("is-active", on);
    });

    const copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "ks-tool-chip";
    copyBtn.textContent = T.copy;
    copyBtn.addEventListener("click", () => {
      copyText(code.textContent || "", T.copiedCode);
      copyBtn.textContent = T.copied;
      copyBtn.classList.add("is-active");
      setTimeout(() => {
        copyBtn.textContent = T.copy;
        copyBtn.classList.remove("is-active");
      }, 1400);
    });

    actions.append(wrapBtn, copyBtn);
    header.append(langSpan, actions);
    pre.parentNode.insertBefore(wrap, pre);
    wrap.append(header, pre);
  });

  // ---------------------------------------------------------------------------
  // 7. Interactive Callouts & Self-Test Quiz Cards
  // ---------------------------------------------------------------------------
  article.querySelectorAll("blockquote.callout").forEach((bq) => {
    const titleEl = bq.querySelector(":scope > .callout-title");
    if (!titleEl) return;
    const chev = document.createElement("span");
    chev.className = "ks-callout-chevron";
    chev.textContent = "▾";
    titleEl.appendChild(chev);

    const body = document.createElement("div");
    body.className = "ks-callout-body";
    while (titleEl.nextSibling) {
      body.appendChild(titleEl.nextSibling);
    }
    bq.appendChild(body);
    if (bq.getAttribute("data-fold") === "closed") {
      bq.classList.add("is-collapsed");
    }
    titleEl.addEventListener("click", () => {
      bq.classList.toggle("is-collapsed");
    });
  });

  // Upgrade KnowStar practice question blockquotes into interactive self-test cards
  Array.from(article.querySelectorAll("blockquote:not(.callout)")).forEach((bq, index) => {
    const firstP = bq.querySelector(":scope > p");
    const firstStrong = firstP && firstP.firstElementChild;
    if (!firstStrong || firstStrong.tagName !== "STRONG") return;
    const badgeTxt = (firstStrong.textContent || "").trim();
    if (!/^\[(练习题|Question)/.test(badgeTxt)) return;

    const card = document.createElement("div");
    card.className = "ks-quiz-card";
    const header = document.createElement("div");
    header.className = "ks-quiz-header";
    header.textContent = badgeTxt.replace(/^\[|\]$/g, "");
    card.appendChild(header);

    const body = document.createElement("div");
    body.className = "ks-quiz-body";
    firstStrong.remove();
    if (firstP.firstChild && firstP.firstChild.nodeType === 3) {
      firstP.firstChild.nodeValue = firstP.firstChild.nodeValue.replace(/^\s+/, "");
    }

    const solutionNodes = [];
    const children = Array.from(bq.children);
    children.forEach((child) => {
      const strong = child.tagName === "P" && child.querySelector(":scope > strong");
      const sTxt = strong ? (strong.textContent || "").trim() : "";
      // Once a solution starts, its later paragraphs, lists and display
      // equations must stay hidden together.
      if (solutionNodes.length || ["参考答案", "Answer", "解析", "Explanation"].includes(sTxt)) {
        solutionNodes.push(child);
      } else if (child.tagName === "UL" || child.tagName === "OL") {
        const optList = document.createElement("ul");
        optList.className = "ks-quiz-options";
        Array.from(child.children).forEach((li) => {
          const optLi = document.createElement("li");
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "ks-quiz-option-btn";
          btn.innerHTML = li.innerHTML;
          btn.addEventListener("click", () => {
            optList.querySelectorAll(".ks-quiz-option-btn").forEach((b) => {
              if (b !== btn) b.classList.remove("is-selected");
            });
            btn.classList.toggle("is-selected");
          });
          optLi.appendChild(btn);
          optList.appendChild(optLi);
        });
        body.appendChild(optList);
      } else {
        body.appendChild(child);
      }
    });

    if (solutionNodes.length > 0) {
      if (!body.querySelector(".ks-quiz-options")) {
        const draft = document.createElement("textarea");
        draft.className = "ks-quiz-draft";
        draft.rows = 2;
        draft.autocomplete = "off";
        draft.setAttribute("aria-label", T.draft);
        draft.placeholder = T.draftHint;
        body.appendChild(draft);
      }
      const actions = document.createElement("div");
      actions.className = "ks-quiz-actions";
      const toggleBtn = document.createElement("button");
      toggleBtn.type = "button";
      toggleBtn.className = "ks-quiz-toggle-btn";
      toggleBtn.textContent = T.showAnswer;
      actions.appendChild(toggleBtn);
      body.appendChild(actions);

      const solBox = document.createElement("div");
      solBox.className = "ks-quiz-solution";
      solBox.id = "ks-quiz-solution-" + index;
      toggleBtn.setAttribute("aria-controls", solBox.id);
      toggleBtn.setAttribute("aria-expanded", "false");
      solutionNodes.forEach((n) => solBox.appendChild(n));
      body.appendChild(solBox);

      toggleBtn.addEventListener("click", () => {
        const revealed = solBox.classList.toggle("is-revealed");
        toggleBtn.setAttribute("aria-expanded", String(revealed));
        toggleBtn.textContent = revealed ? T.hideAnswer : T.showAnswer;
      });
    }

    card.appendChild(body);
    bq.replaceWith(card);
  });

  // ---------------------------------------------------------------------------
  // 8. Interactive Tables (Column Sorting + Live Row Filter for large tables)
  // ---------------------------------------------------------------------------
  Array.from(article.querySelectorAll(".table-wrap")).forEach((wrap) => {
    const table = wrap.querySelector("table");
    if (!table) return;
    const thead = table.querySelector("thead");
    const tbody = table.querySelector("tbody");
    if (!thead || !tbody) return;

    const origRows = Array.from(tbody.querySelectorAll("tr"));
    const ths = Array.from(thead.querySelectorAll("th"));

    const card = document.createElement("div");
    card.className = "ks-table-card";
    wrap.parentNode.insertBefore(card, wrap);

    // Add live filter toolbar for tables with >= 5 rows
    let filterInput = null;
    let statusEl = null;
    if (origRows.length >= 5) {
      const bar = document.createElement("div");
      bar.className = "ks-table-toolbar";
      filterInput = document.createElement("input");
      filterInput.type = "search";
      filterInput.className = "ks-table-filter";
      filterInput.placeholder = T.filterRows;
      statusEl = document.createElement("span");
      statusEl.className = "ks-table-status";
      statusEl.textContent = T.rowsShown(origRows.length, origRows.length);
      bar.append(filterInput, statusEl);
      card.appendChild(bar);

      filterInput.addEventListener("input", () => {
        const q = filterInput.value.trim().toLowerCase();
        let shown = 0;
        Array.from(tbody.querySelectorAll("tr")).forEach((tr) => {
          const match = !q || (tr.textContent || "").toLowerCase().includes(q);
          tr.classList.toggle("ks-row-hidden", !match);
          if (match) shown += 1;
        });
        statusEl.textContent = T.rowsShown(shown, origRows.length);
      });
    }
    card.appendChild(wrap);

    // Clickable column sorting
    let sortCol = -1;
    let sortDir = 0; // 0: orig, 1: asc, -1: desc
    ths.forEach((th, colIdx) => {
      th.classList.add("ks-sortable");
      const ind = document.createElement("span");
      ind.className = "ks-sort-ind";
      ind.textContent = "⇅";
      th.appendChild(ind);

      th.addEventListener("click", () => {
        if (sortCol !== colIdx) {
          sortCol = colIdx;
          sortDir = 1;
        } else if (sortDir === 1) {
          sortDir = -1;
        } else {
          sortCol = -1;
          sortDir = 0;
        }

        ths.forEach((h, i) => {
          h.classList.remove("ks-sort-asc", "ks-sort-desc");
          const s = h.querySelector(".ks-sort-ind");
          if (s) s.textContent = "⇅";
          if (i === sortCol && sortDir !== 0) {
            h.classList.add(sortDir === 1 ? "ks-sort-asc" : "ks-sort-desc");
            if (s) s.textContent = sortDir === 1 ? "↑" : "↓";
          }
        });

        let nextRows;
        if (sortDir === 0) {
          nextRows = origRows.slice();
        } else {
          nextRows = origRows.slice().sort((a, b) => {
            const ta = (a.cells[colIdx]?.textContent || "").trim();
            const tb = (b.cells[colIdx]?.textContent || "").trim();
            const na = parseFloat(ta.replace(/[^0-9.-]/g, ""));
            const nb = parseFloat(tb.replace(/[^0-9.-]/g, ""));
            if (!Number.isNaN(na) && !Number.isNaN(nb) && /^[\[\(p.\s\d.-]+\]?$/i.test(ta) && /^[\[\(p.\s\d.-]+\]?$/i.test(tb)) {
              return (na - nb) * sortDir;
            }
            return ta.localeCompare(tb, isZh ? "zh-CN" : "en", { numeric: true }) * sortDir;
          });
        }
        nextRows.forEach((r) => tbody.appendChild(r));
      });
    });
  });

  // ---------------------------------------------------------------------------
  // 9. Interactive Study Checklists (Persisted in localStorage)
  // ---------------------------------------------------------------------------
  const checklistPill = document.getElementById("ks-checklist-pill");
  const taskBoxes = Array.from(article.querySelectorAll("input.ks-task-cb"));
  const savedTasksKey = DOC_KEY + "_tasks";
  let savedTasks = {};
  try {
    savedTasks = JSON.parse(storageGet(savedTasksKey, "{}"));
  } catch {
    savedTasks = {};
  }

  function updateChecklistProgress() {
    if (!checklistPill || taskBoxes.length === 0) return;
    const done = taskBoxes.filter((cb) => cb.checked).length;
    checklistPill.textContent = T.checklistStats(done, taskBoxes.length);
    checklistPill.classList.remove("is-hidden");
  }

  taskBoxes.forEach((cb, idx) => {
    const li = cb.closest("li");
    if (li) {
      li.classList.add("ks-task-item");
      const labelSpan = document.createElement("span");
      labelSpan.className = "ks-task-label";
      while (cb.nextSibling) {
        if (cb.nextSibling.nodeType === 1 && /^(UL|OL)$/.test(cb.nextSibling.tagName)) break;
        labelSpan.appendChild(cb.nextSibling);
      }
      cb.insertAdjacentElement("afterend", labelSpan);
    }
    if (typeof savedTasks[idx] === "boolean") {
      cb.checked = savedTasks[idx];
    }
    if (li) li.classList.toggle("is-checked", cb.checked);
    cb.addEventListener("change", () => {
      savedTasks[idx] = cb.checked;
      storageSet(savedTasksKey, JSON.stringify(savedTasks));
      if (li) li.classList.toggle("is-checked", cb.checked);
      updateChecklistProgress();
    });
  });
  updateChecklistProgress();

  // ---------------------------------------------------------------------------
  // 10. Dynamic TOC Sidebar, Collapsible Sections, ScrollSpy & Reading Stats
  // ---------------------------------------------------------------------------
  const tocList = document.getElementById("ks-toc-list");
  const headings = Array.from(article.querySelectorAll(":scope > h1, :scope > h2, :scope > h3, :scope > h4"));
  const sectionControllers = [];

  function setSectionCollapsed(heading, collapsed) {
    const level = parseInt(heading.tagName.slice(1), 10);
    const affected = [];
    let sib = heading.nextElementSibling;
    while (sib) {
      if (/^H[1-6]$/.test(sib.tagName) && parseInt(sib.tagName.slice(1), 10) <= level) {
        break;
      }
      affected.push(sib);
      sib = sib.nextElementSibling;
    }
    heading.classList.toggle("is-collapsed", collapsed);
    affected.forEach((el) => {
      if (collapsed) {
        const count = parseInt(el.dataset.ksFoldDepth || "0", 10);
        if (!el.dataset.ksFoldedBy || !el.dataset.ksFoldedBy.split(",").includes(heading.id)) {
          el.dataset.ksFoldedBy = el.dataset.ksFoldedBy
            ? el.dataset.ksFoldedBy + "," + heading.id
            : heading.id;
          el.dataset.ksFoldDepth = String(count + 1);
        }
        el.classList.add("ks-section-hidden");
      } else {
        if (el.dataset.ksFoldedBy) {
          const list = el.dataset.ksFoldedBy.split(",").filter((x) => x && x !== heading.id);
          el.dataset.ksFoldedBy = list.join(",");
          el.dataset.ksFoldDepth = String(list.length);
          if (list.length === 0) el.classList.remove("ks-section-hidden");
        }
      }
    });
    let pill = heading.querySelector(".ks-folded-pill");
    if (collapsed && affected.length > 0) {
      if (!pill) {
        pill = document.createElement("span");
        pill.className = "ks-folded-pill";
        pill.addEventListener("click", (e) => {
          e.stopPropagation();
          setSectionCollapsed(heading, false);
        });
        heading.appendChild(pill);
      }
      pill.textContent = T.foldedCount(affected.length);
    } else if (pill) {
      pill.remove();
    }
  }

  function unfoldAncestors(el) {
    if (!el) return;
    const callout = el.closest("blockquote.callout.is-collapsed");
    if (callout) callout.classList.remove("is-collapsed");
    const quizSol = el.closest(".ks-quiz-solution");
    if (quizSol) quizSol.classList.add("is-revealed");
    let topEl = el;
    while (topEl && topEl.parentElement !== article) {
      topEl = topEl.parentElement;
    }
    if (topEl && topEl.dataset.ksFoldedBy) {
      topEl.dataset.ksFoldedBy
        .split(",")
        .filter(Boolean)
        .forEach((hid) => {
          const h = document.getElementById(hid);
          if (h) setSectionCollapsed(h, false);
        });
    }
  }

  const tocLinks = [];
  if (tocList) {
    if (headings.length === 0) {
      const empty = document.createElement("div");
      empty.className = "ks-toc-empty";
      empty.textContent = T.noToc;
      tocList.appendChild(empty);
    } else {
      headings.forEach((h, idx) => {
        if (!h.id) h.id = "sec-" + (idx + 1);
        const level = parseInt(h.tagName.slice(1), 10);

        const li = document.createElement("li");
        li.className = "ks-toc-item";
        li.setAttribute("data-level", String(level));
        const a = document.createElement("a");
        a.className = "ks-toc-link";
        a.href = "#" + h.id;
        a.innerHTML = h.innerHTML;
        // Strip click handlers or hints from cloned KaTeX inside TOC
        a.querySelectorAll("[title]").forEach((n) => n.removeAttribute("title"));
        a.addEventListener("click", (e) => {
          e.preventDefault();
          unfoldAncestors(h);
          if (h.classList.contains("is-collapsed")) setSectionCollapsed(h, false);
          h.scrollIntoView({ behavior: "smooth", block: "start" });
          document.body.classList.remove("ks-sidebar-open-mobile");
        });
        li.appendChild(a);
        tocList.appendChild(li);
        tocLinks.push({ heading: h, link: a });

        // Make H2 & H3 sections collapsible
        if (level === 2 || level === 3) {
          h.classList.add("ks-heading-collapsible");
          const foldBtn = document.createElement("button");
          foldBtn.type = "button";
          foldBtn.className = "ks-fold-btn";
          foldBtn.setAttribute("aria-label", "Toggle section");
          foldBtn.textContent = "▾";
          h.insertBefore(foldBtn, h.firstChild);
          foldBtn.addEventListener("click", (e) => {
            e.stopPropagation();
            setSectionCollapsed(h, !h.classList.contains("is-collapsed"));
          });
          sectionControllers.push(h);
        }
      });
    }
  }

  document.getElementById("ks-expand-all")?.addEventListener("click", () => {
    sectionControllers.forEach((h) => setSectionCollapsed(h, false));
    article.querySelectorAll("blockquote.callout.is-collapsed").forEach((c) => {
      c.classList.remove("is-collapsed");
    });
  });

  document.getElementById("ks-collapse-all")?.addEventListener("click", () => {
    sectionControllers.forEach((h) => {
      if (h.tagName === "H2") setSectionCollapsed(h, true);
    });
  });

  // Reading word count & time estimate
  const statsPill = document.getElementById("ks-stats-pill");
  if (statsPill) {
    const rawText = (article.textContent || "").trim();
    const cjkCount = (rawText.match(/[\u4e00-\u9fff]/g) || []).length;
    const latinWords = (rawText.replace(/[\u4e00-\u9fff]/g, " ").match(/[A-Za-z0-9_]+/g) || []).length;
    const totalUnits = cjkCount + latinWords;
    const mins = Math.max(1, Math.round(cjkCount / 320 + latinWords / 220));
    if (totalUnits > 0) {
      statsPill.textContent = T.readingStats(totalUnits, mins);
      statsPill.classList.remove("is-hidden");
    }
  }

  // ScrollSpy + Progress Bar + Back-to-Top
  const progressBar = document.getElementById("ks-progress-bar");
  const topFab = document.getElementById("ks-top-fab");
  let activeTocId = "";

  function onScroll() {
    const docH = document.documentElement.scrollHeight - window.innerHeight;
    const pct = docH > 0 ? Math.min(100, Math.max(0, (window.scrollY / docH) * 100)) : 0;
    if (progressBar) progressBar.style.width = pct.toFixed(1) + "%";
    if (topFab) topFab.classList.toggle("is-visible", window.scrollY > 360);

    if (tocLinks.length > 0) {
      const offset = 96;
      let current = tocLinks[0];
      for (let i = 0; i < tocLinks.length; i++) {
        const rect = tocLinks[i].heading.getBoundingClientRect();
        if (rect.top <= offset) {
          current = tocLinks[i];
        } else {
          break;
        }
      }
      if (current && current.heading.id !== activeTocId) {
        activeTocId = current.heading.id;
        tocLinks.forEach((item) => {
          const match = item.heading.id === activeTocId;
          item.link.classList.toggle("is-active", match);
          if (match) {
            item.link.scrollIntoView({ block: "nearest" });
          }
        });
      }
    }
  }

  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  if (topFab) {
    topFab.addEventListener("click", () => window.scrollTo({ top: 0, behavior: "smooth" }));
  }

  // ---------------------------------------------------------------------------
  // 11. Full-Text Instant Search (Ctrl+K or /)
  // ---------------------------------------------------------------------------
  const searchInput = document.getElementById("ks-search-input");
  const searchCount = document.getElementById("ks-search-count");
  const searchPrev = document.getElementById("ks-search-prev");
  const searchNext = document.getElementById("ks-search-next");
  let searchHits = [];
  let searchCursor = -1;

  function clearSearchHighlights() {
    const marks = article.querySelectorAll("mark.ks-search-hit");
    marks.forEach((m) => {
      const parent = m.parentNode;
      if (!parent) return;
      parent.replaceChild(document.createTextNode(m.textContent || ""), m);
      parent.normalize();
    });
    searchHits = [];
    searchCursor = -1;
    if (searchCount) searchCount.textContent = "";
    if (searchPrev) searchPrev.disabled = true;
    if (searchNext) searchNext.disabled = true;
  }

  function focusSearchHit(idx) {
    if (searchHits.length === 0) return;
    searchHits.forEach((m) => m.classList.remove("is-current"));
    searchCursor = ((idx % searchHits.length) + searchHits.length) % searchHits.length;
    const hit = searchHits[searchCursor];
    hit.classList.add("is-current");
    unfoldAncestors(hit);
    hit.scrollIntoView({ behavior: "smooth", block: "center" });
    if (searchCount) searchCount.textContent = `${searchCursor + 1}/${searchHits.length}`;
  }

  function runSearch(query) {
    clearSearchHighlights();
    const q = query.trim();
    if (!q) return;
    const qLower = q.toLowerCase();

    const walker = document.createTreeWalker(article, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        if (!node.nodeValue || !node.nodeValue.toLowerCase().includes(qLower)) {
          return NodeFilter.FILTER_REJECT;
        }
        const p = node.parentElement;
        if (!p) return NodeFilter.FILTER_REJECT;
        if (
          p.closest(
            "script, style, .katex, .ks-mermaid-stage, .ks-mermaid-bar, .ks-code-header, .ks-table-toolbar, button",
          )
        ) {
          return NodeFilter.FILTER_REJECT;
        }
        return NodeFilter.FILTER_ACCEPT;
      },
    });

    const matchedNodes = [];
    let n;
    while ((n = walker.nextNode())) matchedNodes.push(n);

    matchedNodes.forEach((node) => {
      const text = node.nodeValue;
      const lower = text.toLowerCase();
      let pos = 0;
      let idx = lower.indexOf(qLower, pos);
      if (idx === -1) return;
      const frag = document.createDocumentFragment();
      while (idx !== -1) {
        if (idx > pos) frag.appendChild(document.createTextNode(text.slice(pos, idx)));
        const mark = document.createElement("mark");
        mark.className = "ks-search-hit";
        mark.textContent = text.slice(idx, idx + q.length);
        frag.appendChild(mark);
        searchHits.push(mark);
        pos = idx + q.length;
        idx = lower.indexOf(qLower, pos);
      }
      if (pos < text.length) frag.appendChild(document.createTextNode(text.slice(pos)));
      node.parentNode.replaceChild(frag, node);
    });

    if (searchHits.length > 0) {
      if (searchPrev) searchPrev.disabled = false;
      if (searchNext) searchNext.disabled = false;
      focusSearchHit(0);
    } else if (searchCount) {
      searchCount.textContent = "0/0";
    }
  }

  let searchDebounce = null;
  if (searchInput) {
    searchInput.addEventListener("input", () => {
      if (searchDebounce) clearTimeout(searchDebounce);
      searchDebounce = setTimeout(() => runSearch(searchInput.value), 140);
    });
    searchInput.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        if (searchHits.length > 0) {
          focusSearchHit(e.shiftKey ? searchCursor - 1 : searchCursor + 1);
        }
      } else if (e.key === "Escape") {
        searchInput.value = "";
        clearSearchHighlights();
        searchInput.blur();
      }
    });
  }
  if (searchPrev) searchPrev.addEventListener("click", () => focusSearchHit(searchCursor - 1));
  if (searchNext) searchNext.addEventListener("click", () => focusSearchHit(searchCursor + 1));

  // Global keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    const tag = (e.target && e.target.tagName) || "";
    const inInput = tag === "INPUT" || tag === "TEXTAREA" || (e.target && e.target.isContentEditable);

    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      if (searchInput) {
        searchInput.focus();
        searchInput.select();
      }
      return;
    }
    if (e.key === "Escape") {
      if (lightbox && lightbox.classList.contains("is-open")) {
        closeLightbox();
      } else if (settingsPop && settingsPop.classList.contains("is-open")) {
        settingsPop.classList.remove("is-open");
      } else if (citePop && citePop.classList.contains("is-open")) {
        citePop.classList.remove("is-open");
      }
      return;
    }
    if (inInput) return;
    if (e.key === "/") {
      e.preventDefault();
      if (searchInput) {
        searchInput.focus();
        searchInput.select();
      }
    } else if (e.key === "[") {
      e.preventDefault();
      toggleSidebar();
    } else if (e.key.toLowerCase() === "f" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      if (focusBtn) focusBtn.click();
    }
  });
})();

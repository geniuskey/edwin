// Edwin guided tour overlay. Runs in Edwin's isolated world: page scripts
// cannot reach it, the DOM is shared. Rust calls load() once per document and
// tick() a few times a second; tick() renders the current step, checks its
// conditions and hands back the buttons the user pressed.
(() => {
  if (globalThis.__edwinGuide) return;

  const stored = (key) => {
    try {
      return JSON.parse(sessionStorage.getItem(key) || "null");
    } catch {
      return null;
    }
  };

  const S = {
    key: null,
    guide: null,
    logo: "",
    idx: -1,
    vars: {},
    view: null, // last rendered signature
    events: [],
    scrolled: -1, // step whose target was scrolled into view
    minimized: stored("edwin-guide-min") === 1,
    host: null,
    root: null,
    els: {},
    raf: 0,
    target: null,
    confettiUntil: 0,
    // Where the user dragged the bubble: { idx, x, y }, kept for that step only.
    moved: stored("edwin-guide-pos"),
    dragging: null,
  };

  const norm = (s) => String(s ?? "").replace(/\s+/g, " ").trim().toLowerCase();
  const fill = (s) => String(s ?? "").replace(/\{(\w+)\}/g, (m, k) => (S.vars[k] ? S.vars[k] : m));
  const esc = (s) =>
    String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

  // **bold**, `code`, "- " lists and line breaks.
  const markup = (text) => {
    const inline = (s) =>
      esc(s)
        .replace(/`([^`]+)`/g, "<code>$1</code>")
        .replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
    const out = [];
    let list = [];
    const flush = () => {
      if (list.length) out.push(`<ul>${list.map((l) => `<li>${inline(l)}</li>`).join("")}</ul>`);
      list = [];
    };
    for (const line of fill(text).split("\n")) {
      if (/^\s*- /.test(line)) list.push(line.replace(/^\s*- /, ""));
      else {
        flush();
        out.push(line.trim() ? `<p>${inline(line)}</p>` : "");
      }
    }
    flush();
    return out.join("");
  };

  const visible = (el) => {
    if (!el.isConnected || !el.getClientRects().length) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) return false;
    const st = getComputedStyle(el);
    return st.visibility !== "hidden" && st.display !== "none" && Number(st.opacity) > 0.05;
  };
  const label = (el) =>
    norm(
      [el.getAttribute("aria-label"), el.getAttribute("title"), el.getAttribute("placeholder"), el.value, el.innerText || el.textContent]
        .filter((x) => typeof x === "string")
        .join(" | "),
    );
  const CLICKABLE = "a,button,summary,label,input,select,textarea,[role=button],[role=tab],[role=link],[role=menuitem],[role=option],[role=radio],[role=checkbox],[role=switch],h1,h2,h3";

  const findOne = (t) => {
    if (!t) return null;
    let list;
    try {
      list = [...document.querySelectorAll(t.selector || CLICKABLE)];
    } catch {
      return null;
    }
    const want = t.text ? norm(fill(t.text)) : null;
    let best = null;
    let bestLen = Infinity;
    for (const el of list) {
      if (S.host && S.host.contains(el)) continue;
      if (want) {
        const l = label(el);
        if (!l.includes(want)) continue;
        // Prefer the element whose own text is closest to the wanted words.
        if (!visible(el)) continue;
        if (l.length < bestLen) {
          best = el;
          bestLen = l.length;
        }
      } else if (visible(el)) return el;
    }
    return best;
  };
  const findAny = (ts) => {
    for (const t of [].concat(ts || [])) {
      const el = findOne(t);
      if (el) return el;
    }
    return null;
  };
  // Inputs hidden behind custom controls count too. `only`, when given,
  // is the kind of element that may match.
  const findAnyIncludingHidden = (ts, only) => {
    for (const t of [].concat(ts || [])) {
      let list;
      try {
        list = [...document.querySelectorAll(t.selector || only || CLICKABLE)];
      } catch {
        continue;
      }
      const want = t.text ? norm(fill(t.text)) : null;
      const el = list.find(
        (e) => !(S.host && S.host.contains(e)) && (!only || e.matches(only) || e.isContentEditable) && (!want || label(e).includes(want)),
      );
      if (el) return el;
    }
    return null;
  };
  const EDITABLE = "input,textarea,[contenteditable]:not([contenteditable=false])";

  const urlMatch = (re) => {
    try {
      return new RegExp(re).test(location.href);
    } catch {
      return false;
    }
  };

  const holds = (c) => {
    if (!c) return false;
    if (c.url && !urlMatch(c.url)) return false;
    if (c.exists && !findAny(c.exists)) return false;
    if (c.filled) {
      const el = findAnyIncludingHidden(c.filled, EDITABLE);
      const v = el && (el.isContentEditable ? el.textContent : el.value);
      if (!v || !String(v).trim()) return false;
    }
    if (c.checked) {
      const el = findAnyIncludingHidden(c.checked);
      if (!el || !(el.checked || el.getAttribute("aria-checked") === "true" || el.getAttribute("aria-pressed") === "true")) return false;
    }
    if (c.present) {
      try {
        if (!document.querySelector(c.present)) return false;
      } catch {
        return false;
      }
    }
    if (c.any && c.any.length && !c.any.some(holds)) return false;
    if (c.text && !norm(document.body?.innerText).includes(norm(fill(c.text)))) return false;
    if (c.not && holds(c.not)) return false;
    return true;
  };

  const capture = () => {
    for (const c of S.guide.capture || []) {
      try {
        if (c.url) {
          const m = location.href.match(new RegExp(c.url));
          if (m && m.groups) for (const [k, v] of Object.entries(m.groups)) if (v) S.vars[k] = decodeURIComponent(v);
        } else if (c.name && c.selector) {
          const el = document.querySelector(c.selector);
          if (!el) continue;
          const v = c.attr ? el.getAttribute(c.attr) : (el.value ?? el.textContent);
          if (v && String(v).trim()) S.vars[c.name] = String(v).trim();
        }
      } catch {}
    }
  };

  // ---- view ----------------------------------------------------------------

  const CSS = `
    :host { all: initial; }
    * { box-sizing: border-box; }
    [hidden] { display: none !important; }
    .layer { word-break: keep-all; overflow-wrap: anywhere; position: fixed; inset: 0; pointer-events: none; z-index: 2147483647;
      font: 14px/1.55 "Pretendard", "Malgun Gothic", "Apple SD Gothic Neo", "Segoe UI", system-ui, sans-serif; color: #1b1e2b; }
    .dim { position: fixed; inset: 0; background: rgba(12, 14, 24, .55); opacity: 0; transition: opacity .25s; }
    .dim.on { opacity: 1; }
    .ring { position: fixed; border-radius: 10px; opacity: 0; transition: opacity .2s;
      box-shadow: 0 0 0 4px #ffd84d, 0 0 0 9999px rgba(12, 14, 24, .5); }
    .ring.on { opacity: 1; }
    .ring.on::after { content: ""; position: absolute; inset: -4px; border-radius: 12px; border: 3px solid #ffd84d;
      animation: pulse 1.4s ease-out infinite; }
    @keyframes pulse { from { transform: scale(1); opacity: .9 } to { transform: scale(1.18); opacity: 0 } }
    .pointer { position: fixed; font-size: 28px; opacity: 0; filter: drop-shadow(0 2px 3px rgba(0,0,0,.4));
      animation: bob .9s ease-in-out infinite alternate; }
    .pointer.on { opacity: 1; }
    @keyframes bob { from { translate: 0 0 } to { translate: 0 -8px } }
    .bubble { position: fixed; width: 380px; max-width: calc(100vw - 24px); pointer-events: auto;
      background: #fff; border-radius: 16px; border: 3px solid #2b2d6e;
      box-shadow: 0 6px 0 #2b2d6e, 0 18px 40px rgba(0,0,0,.35); overflow: hidden;
      transition: left .25s ease, top .25s ease; }
    .bubble.dragging { transition: none; user-select: none; }
    .head { cursor: move; touch-action: none; }
    .bubble.enter { animation: pop .32s cubic-bezier(.2,1.5,.4,1); }
    @keyframes pop { from { transform: scale(.85); opacity: 0 } to { transform: scale(1); opacity: 1 } }
    .head { display: flex; align-items: center; gap: 8px; padding: 8px 10px; background: #2b2d6e; color: #fff; }
    .avatar { width: 30px; height: 30px; border-radius: 50%; background: #fff; padding: 2px; flex: none; }
    .quest { flex: 1; min-width: 0; font-size: 12px; line-height: 1.3; }
    .quest b { display: block; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .quest span { opacity: .75; }
    .hbtn { all: unset; cursor: pointer; width: 24px; height: 24px; border-radius: 6px; text-align: center; line-height: 24px;
      color: #fff; opacity: .8; font-size: 15px; }
    .hbtn:hover { background: rgba(255,255,255,.15); opacity: 1; }
    .bar { display: flex; gap: 3px; padding: 8px 14px 0; }
    .bar i { flex: 1; height: 6px; border-radius: 3px; background: #e3e5f1; }
    .bar i.done { background: #3fb97f; }
    .bar i.now { background: #ffb020; }
    .body { padding: 8px 16px 12px; max-height: 52vh; overflow: auto; }
    .step { font-size: 11px; font-weight: 700; letter-spacing: .06em; color: #6d6ff5; }
    h3 { margin: 2px 0 6px; font-size: 17px; line-height: 1.35; color: #15172e; }
    p { margin: 0 0 6px; }
    ul { margin: 0 0 6px; padding-left: 18px; }
    li { margin: 2px 0; }
    code { font: 12.5px "Cascadia Mono", Consolas, ui-monospace, monospace; background: #eef0fa; padding: 1px 5px; border-radius: 4px; }
    pre { margin: 6px 0; padding: 10px; background: #15172e; color: #e8eaf2; border-radius: 8px;
      font: 12px/1.45 "Cascadia Mono", Consolas, ui-monospace, monospace; white-space: pre; overflow: auto; max-height: 200px; }
    .tip { margin: 6px 0 2px; padding: 7px 10px; background: #fff7df; border-left: 4px solid #ffb020; border-radius: 6px; font-size: 13px; }
    .status { display: flex; align-items: center; gap: 8px; margin-top: 8px; padding: 7px 10px; border-radius: 8px;
      background: #eef0fa; font-size: 13px; color: #3a3d63; }
    .status.warn { background: #fff1e6; color: #8a4b0f; }
    .status.ok { background: #e3f7ec; color: #176b41; font-weight: 700; }
    .dot { width: 9px; height: 9px; border-radius: 50%; background: #6d6ff5; flex: none; animation: blink 1s infinite alternate; }
    @keyframes blink { from { opacity: 1 } to { opacity: .25 } }
    .actions { display: flex; gap: 8px; align-items: center; padding: 10px 14px 12px; border-top: 1px solid #eceef6; }
    .actions .grow { flex: 1; }
    button.b { all: unset; cursor: pointer; padding: 7px 14px; border-radius: 9px; font-weight: 700; font-size: 13px;
      background: #eef0fa; color: #2b2d6e; box-shadow: 0 3px 0 #cfd3ea; }
    button.b:active { translate: 0 2px; box-shadow: 0 1px 0 #cfd3ea; }
    button.b.primary { background: #ffb020; color: #2b1a00; box-shadow: 0 3px 0 #c07d00; }
    button.b.primary:active { box-shadow: 0 1px 0 #c07d00; }
    button.b.go { background: #6d6ff5; color: #fff; box-shadow: 0 3px 0 #3e40c9; }
    button.link { all: unset; cursor: pointer; font-size: 12px; color: #7a7f9a; text-decoration: underline; }
    .celebrate { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center;
      background: rgba(255,255,255,.94); font-size: 20px; font-weight: 800; color: #176b41; animation: pop .3s ease-out; }
    .celebrate .big { font-size: 46px; line-height: 1; margin-bottom: 6px; }
    .pill { position: fixed; right: 18px; bottom: 18px; pointer-events: auto; cursor: pointer; display: flex; align-items: center; gap: 8px;
      padding: 6px 14px 6px 6px; border-radius: 999px; background: #2b2d6e; color: #fff; font-weight: 700; font-size: 13px;
      box-shadow: 0 4px 0 #15172e, 0 10px 24px rgba(0,0,0,.3); }
    .pill .avatar { width: 26px; height: 26px; }
    canvas { position: fixed; inset: 0; width: 100vw; height: 100vh; }
  `;

  const build = () => {
    // Also any overlay left behind by an Edwin that has since exited.
    document.querySelectorAll("edwin-guide").forEach((e) => e.remove());
    const host = document.createElement("edwin-guide");
    const root = host.attachShadow({ mode: "closed" });
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(CSS);
    root.adoptedStyleSheets = [sheet];
    root.innerHTML = `
      <div class="layer">
        <div class="dim"></div>
        <div class="ring"></div>
        <div class="pointer">👇</div>
        <canvas></canvas>
        <div class="bubble"></div>
        <div class="pill" hidden></div>
      </div>`;
    document.documentElement.appendChild(host);
    S.host = host;
    S.root = root;
    const $ = (s) => root.querySelector(s);
    S.els = { dim: $(".dim"), ring: $(".ring"), pointer: $(".pointer"), bubble: $(".bubble"), pill: $(".pill"), canvas: $("canvas") };
    S.view = null;
    root.addEventListener("click", (e) => {
      const b = e.target.closest("[data-ev]");
      if (!b) return;
      const ev = b.dataset.ev;
      if (ev === "min" || ev === "restore") {
        S.minimized = ev === "min";
        try {
          sessionStorage.setItem("edwin-guide-min", S.minimized ? "1" : "0");
        } catch {}
        S.view = null;
        render(S.last);
      } else if (ev === "copy") {
        const step = S.guide.steps[S.idx];
        navigator.clipboard.writeText(fill(step.code || "")).then(
          () => (b.textContent = "복사했어요 ✓"),
          () => (b.textContent = "복사 실패: 직접 선택해 복사하세요"),
        );
      } else S.events.push(ev);
    });
    const bubble = S.els.bubble;
    bubble.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || !e.target.closest(".head") || e.target.closest("button")) return;
      const r = bubble.getBoundingClientRect();
      S.dragging = { dx: e.clientX - r.left, dy: e.clientY - r.top };
      bubble.setPointerCapture(e.pointerId);
      bubble.classList.add("dragging");
      e.preventDefault();
    });
    bubble.addEventListener("pointermove", (e) => {
      if (!S.dragging) return;
      S.moved = { idx: S.idx, x: e.clientX - S.dragging.dx, y: e.clientY - S.dragging.dy };
      place();
    });
    const drop = () => {
      if (!S.dragging) return;
      S.dragging = null;
      bubble.classList.remove("dragging");
      sessionStorage.setItem("edwin-guide-pos", JSON.stringify(S.moved));
    };
    bubble.addEventListener("pointerup", drop);
    bubble.addEventListener("pointercancel", drop);
    bubble.addEventListener("dblclick", (e) => {
      if (!e.target.closest(".head") || e.target.closest("button")) return;
      S.moved = null;
      sessionStorage.removeItem("edwin-guide-pos");
      place();
    });
    if (!S.raf) loop();
  };

  const avatar = () => (S.logo ? `<img class="avatar" src="${S.logo}" alt="">` : "");

  const render = (st) => {
    S.last = st;
    if (!S.host || !S.host.isConnected) build();
    const step = S.guide.steps[S.idx];
    const total = S.guide.steps.length;
    const sig = JSON.stringify([S.idx, st.onPage, !!S.target, st.celebrate, st.waiting, S.minimized, S.vars]);
    if (sig === S.view) return;
    const fresh = !S.view || JSON.parse(S.view)[0] !== S.idx;
    S.view = sig;
    const { bubble, pill } = S.els;
    bubble.hidden = S.minimized;
    pill.hidden = !S.minimized;
    pill.innerHTML = `${avatar()}<span data-ev="restore">Edwin 가이드 ${S.idx + 1}/${total} ▲</span>`;
    pill.dataset.ev = "restore";
    if (S.minimized) return;

    const last = S.idx === total - 1;
    const bar = Array.from({ length: total }, (_, i) => `<i class="${i < S.idx ? "done" : i === S.idx ? "now" : ""}"></i>`).join("");
    let status = "";
    if (st.celebrate) status = "";
    else if (!st.onPage && step.goto)
      status = `<div class="status warn">이 단계는 다른 페이지에서 진행해요.</div>`;
    else if (!st.onPage)
      status = `<div class="status warn">이 단계를 진행할 페이지가 아니에요. 앞 단계로 돌아가 보세요.</div>`;
    else if (step.target && !S.target)
      status = `<div class="status warn">강조할 곳을 아직 찾지 못했어요. 페이지가 다 열릴 때까지 기다리거나 스크롤해 보세요.</div>`;
    else if (st.waiting) status = `<div class="status"><span class="dot"></span>직접 해 보세요. 끝나면 자동으로 다음 단계로 넘어가요.</div>`;

    const buttons = [];
    if (S.idx > 0 && !last) buttons.push(`<button class="b" data-ev="prev">◀ 이전</button>`);
    buttons.push(`<span class="grow"></span>`);
    if (!st.onPage && step.goto && !/\{\w+\}/.test(fill(step.goto)))
      buttons.push(`<button class="b go" data-ev="goto">그 페이지로 이동</button>`);
    if (last) buttons.push(`<button class="b primary" data-ev="finish">퀘스트 완료!</button>`);
    else if (st.waiting) buttons.push(`<button class="link" data-ev="next">건너뛰기</button>`);
    else buttons.push(`<button class="b primary" data-ev="next">다음 ▶</button>`);

    bubble.innerHTML = `
      <div class="head" title="끌어서 옮기기 · 두 번 눌러 제자리로">${avatar()}
        <div class="quest"><b>${esc(S.guide.title)}</b><span>${esc(S.guide.site || "")}</span></div>
        <button class="hbtn" data-ev="min" title="접기">▁</button>
        <button class="hbtn" data-ev="close" title="가이드 끝내기">✕</button>
      </div>
      <div class="bar">${bar}</div>
      <div class="body">
        <div class="step">STEP ${S.idx + 1} / ${total}</div>
        <h3>${esc(fill(step.title))}</h3>
        ${markup(step.body)}
        ${step.code ? `<pre>${esc(fill(step.code))}</pre><button class="b" data-ev="copy">📋 복사하기</button>` : ""}
        ${step.tip ? `<div class="tip">💡 ${markup(step.tip).replace(/<\/?p>/g, "")}</div>` : ""}
        ${status}
      </div>
      <div class="actions">${buttons.join("")}</div>
      ${st.celebrate ? `<div class="celebrate"><div class="big">${last ? "🏆" : "✅"}</div>${last ? "퀘스트 완료!" : "잘했어요!"}</div>` : ""}`;
    if (fresh) {
      bubble.classList.remove("enter");
      void bubble.offsetWidth;
      bubble.classList.add("enter");
    }
    place();
  };

  // Spotlight and bubble follow the target every frame (scrolling, layout).
  const place = () => {
    const { dim, ring, pointer, bubble } = S.els;
    if (!bubble) return;
    const vw = innerWidth;
    const vh = innerHeight;
    const t = S.target && S.target.isConnected ? S.target.getBoundingClientRect() : null;
    const step = S.guide?.steps[S.idx];
    ring.classList.toggle("on", !!t && !S.minimized);
    pointer.classList.toggle("on", !!t && !S.minimized && !S.last?.celebrate);
    dim.classList.toggle("on", !t && !S.minimized && !!step && !step.target && !!S.last?.onPage);
    if (S.minimized) return;
    const bw = bubble.offsetWidth;
    const bh = bubble.offsetHeight;
    let x;
    let y;
    if (t) {
      const pad = 6;
      Object.assign(ring.style, { left: `${t.left - pad}px`, top: `${t.top - pad}px`, width: `${t.width + pad * 2}px`, height: `${t.height + pad * 2}px` });
      const below = vh - t.bottom;
      const above = t.top;
      if (below >= bh + 30) y = t.bottom + 22;
      else if (above >= bh + 30) y = t.top - bh - 22;
      else y = Math.max(12, vh - bh - 12);
      x = t.left + t.width / 2 - bw / 2;
      // Beside the target when above/below would cover it.
      if (y < t.bottom && y + bh > t.top) {
        x = t.right + 24 + bw < vw ? t.right + 24 : Math.max(12, t.left - bw - 24);
      }
      const above_ = t.top > 44;
      Object.assign(pointer.style, {
        left: `${t.left + t.width / 2 - 14}px`,
        top: above_ ? `${t.top - 40}px` : `${t.bottom + 4}px`,
        transform: above_ ? "none" : "rotate(180deg)",
      });
    } else if (step && !step.target && S.last?.onPage) {
      x = vw / 2 - bw / 2;
      y = vh / 2 - bh / 2;
    } else {
      x = vw - bw - 18;
      y = vh - bh - 18;
    }
    if (S.moved?.idx === S.idx) ({ x, y } = S.moved);
    x = Math.min(Math.max(12, x), vw - bw - 12);
    y = Math.min(Math.max(12, y), vh - bh - 12);
    bubble.style.left = `${x}px`;
    bubble.style.top = `${y}px`;
  };

  // ---- confetti ------------------------------------------------------------

  let parts = [];
  const confetti = (big) => {
    const c = S.els.canvas;
    if (!c) return;
    c.width = innerWidth;
    c.height = innerHeight;
    const r = S.target?.isConnected ? S.target.getBoundingClientRect() : null;
    const ox = r ? r.left + r.width / 2 : innerWidth / 2;
    const oy = r ? r.top + r.height / 2 : innerHeight / 3;
    const colors = ["#ffb020", "#6d6ff5", "#3fb97f", "#ef5d5d", "#58a6ff", "#ffd84d"];
    const n = big ? 220 : 70;
    for (let i = 0; i < n; i++) {
      const a = Math.random() * Math.PI * 2;
      const v = (big ? 6 : 4) + Math.random() * (big ? 9 : 5);
      parts.push({ x: big ? Math.random() * innerWidth : ox, y: big ? -20 - Math.random() * 200 : oy,
        vx: big ? (Math.random() - 0.5) * 4 : Math.cos(a) * v, vy: big ? 2 + Math.random() * 4 : Math.sin(a) * v - 3,
        s: 5 + Math.random() * 6, rot: Math.random() * 6, c: colors[i % colors.length] });
    }
    S.confettiUntil = performance.now() + (big ? 4500 : 1600);
  };

  const drawConfetti = () => {
    const c = S.els.canvas;
    if (!c || !parts.length) return;
    const g = c.getContext("2d");
    g.clearRect(0, 0, c.width, c.height);
    if (performance.now() > S.confettiUntil) {
      parts = [];
      return;
    }
    for (const p of parts) {
      p.vy += 0.22;
      p.x += p.vx;
      p.y += p.vy;
      p.rot += 0.15;
      g.save();
      g.translate(p.x, p.y);
      g.rotate(p.rot);
      g.fillStyle = p.c;
      g.fillRect(-p.s / 2, -p.s / 4, p.s, p.s / 2);
      g.restore();
    }
  };

  const loop = () => {
    S.raf = requestAnimationFrame(loop);
    if (!S.host?.isConnected) return;
    place();
    drawConfetti();
  };

  // ---- API -----------------------------------------------------------------

  globalThis.__edwinGuide = {
    load({ key, guide, logo }) {
      S.key = key;
      S.guide = guide;
      S.logo = logo || "";
      S.idx = -1;
      S.view = null;
    },

    // { key, idx, vars, celebrate } -> what the page shows and what happened.
    tick({ key, idx, vars, celebrate }) {
      if (key !== S.key || !S.guide) return { needLoad: true };
      Object.assign(S.vars, vars || {});
      if (idx !== S.idx) {
        S.idx = idx;
        S.target = null;
      }
      capture();
      const step = S.guide.steps[S.idx];
      const onPage = !step.page || urlMatch(step.page);
      const target = onPage && step.target ? findAny(step.target) : null;
      if (target !== S.target) S.target = target;
      if (target && S.scrolled !== S.idx) {
        S.scrolled = S.idx;
        const r = target.getBoundingClientRect();
        if (r.top < 60 || r.bottom > innerHeight - 60) target.scrollIntoView({ block: "center", behavior: "smooth" });
      }
      const done = !!step.done && onPage && holds(step.done);
      const skip = !!step.skip && onPage && holds(step.skip);
      if (celebrate && !(S.view && JSON.parse(S.view)[3])) confetti(S.idx === S.guide.steps.length - 1);
      render({ onPage, celebrate: !!celebrate, waiting: !!step.done });
      const events = S.events;
      S.events = [];
      return { url: location.href, vars: S.vars, onPage, found: !!target, done, skip, events };
    },

    remove() {
      cancelAnimationFrame(S.raf);
      S.raf = 0;
      S.host?.remove();
      S.host = null;
      S.key = null;
      delete globalThis.__edwinGuide;
    },
  };
})();

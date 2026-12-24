// Edwin page helpers. Evaluated in an isolated world: page scripts cannot see
// or replace these functions, but share the DOM. Refs live until the document
// is replaced (navigation creates a new world).
(() => {
  if (globalThis.__edwin) return;
  const LIMIT = 50000;
  const refs = new Map(); // "ref_N" -> WeakRef(Element)
  const ids = new WeakMap(); // Element -> "ref_N"
  let counter = Number(globalThis.__edwinSeed) || 0;

  const refOf = (el) => {
    let r = ids.get(el);
    if (!r) {
      r = `ref_${++counter}`;
      ids.set(el, r);
      refs.set(r, new WeakRef(el));
    }
    return r;
  };
  const resolve = (r) => {
    const el = refs.get(r)?.deref();
    return el && el.isConnected ? el : null;
  };

  const clean = (s, max = 120) => {
    s = String(s ?? "").replace(/\s+/g, " ").trim();
    return s.length > max ? s.slice(0, max - 1) + "…" : s;
  };
  const q = (s) => `"${clean(s).replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;

  // Position of an element relative to the top-level viewport, adding the
  // offsets of same-origin frames it sits in.
  const absRect = (el) => {
    const r = el.getBoundingClientRect();
    let x = r.left, y = r.top;
    let win = el.ownerDocument.defaultView;
    while (win && win !== window && win.frameElement) {
      const fr = win.frameElement.getBoundingClientRect();
      x += fr.left;
      y += fr.top;
      win = win.parent;
    }
    return { x, y, w: r.width, h: r.height };
  };

  const INPUT_ROLES = {
    button: "button", submit: "button", reset: "button", image: "button",
    checkbox: "checkbox", radio: "radio", range: "slider", search: "searchbox",
    email: "textbox", tel: "textbox", url: "textbox", text: "textbox", password: "textbox",
    number: "spinbutton", file: "button", date: "textbox", "datetime-local": "textbox", time: "textbox", month: "textbox", week: "textbox", color: "button",
  };
  const TAG_ROLES = {
    A: "link", BUTTON: "button", SELECT: "combobox", TEXTAREA: "textbox", IMG: "img", NAV: "navigation", MAIN: "main",
    HEADER: "banner", FOOTER: "contentinfo", ASIDE: "complementary", FORM: "form", DIALOG: "dialog", TABLE: "table",
    UL: "list", OL: "list", LI: "listitem", P: "paragraph", LABEL: "label", SUMMARY: "button", OPTION: "option",
    H1: "heading", H2: "heading", H3: "heading", H4: "heading", H5: "heading", H6: "heading", IFRAME: "iframe",
    TD: "cell", TH: "columnheader", VIDEO: "video", SECTION: "region", ARTICLE: "article",
  };

  const role = (el) => {
    const explicit = el.getAttribute("role");
    if (explicit) return explicit.split(" ")[0];
    if (el.tagName === "INPUT") return INPUT_ROLES[(el.type || "text").toLowerCase()] || "textbox";
    if (el.tagName === "A" && !el.hasAttribute("href")) return "generic";
    if (el.isContentEditable && el.getAttribute("contenteditable") !== null) return "textbox";
    return TAG_ROLES[el.tagName] || "generic";
  };

  const INTERACTIVE_ROLES = new Set([
    "button", "link", "checkbox", "radio", "textbox", "searchbox", "combobox", "slider", "spinbutton", "switch",
    "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option", "treeitem", "listbox",
  ]);
  const interactive = (el) => {
    if (el.disabled && el.tagName !== "A") return INTERACTIVE_ROLES.has(role(el)); // still listed, marked disabled
    if (el.tagName === "INPUT" && el.type === "hidden") return false;
    if (INTERACTIVE_ROLES.has(role(el))) return true;
    if (el.hasAttribute("onclick")) return true;
    const ti = el.getAttribute("tabindex");
    return ti !== null && Number(ti) >= 0 && el.tagName !== "BODY";
  };

  const labelText = (el) => {
    if (el.labels && el.labels.length) return [...el.labels].map((l) => l.innerText).join(" ");
    const id = el.id && el.ownerDocument.querySelector(`label[for="${CSS.escape(el.id)}"]`);
    return id ? id.innerText : "";
  };
  const name = (el) => {
    const aria = el.getAttribute("aria-label");
    if (aria) return aria;
    const by = el.getAttribute("aria-labelledby");
    if (by) {
      const t = by.split(/\s+/).map((i) => el.ownerDocument.getElementById(i)?.innerText || "").join(" ");
      if (t.trim()) return t;
    }
    const tag = el.tagName;
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
      const t = (el.type || "").toLowerCase();
      if (["button", "submit", "reset"].includes(t)) return el.value || t;
      if (t === "image") return el.alt || el.value || "image";
      return labelText(el) || el.placeholder || el.title || el.name || "";
    }
    if (tag === "IMG") return el.alt || el.title || "";
    if (tag === "IFRAME") return el.title || el.name || "";
    const text = el.innerText ?? el.textContent ?? "";
    return text.trim() ? text : el.title || el.querySelector?.("img[alt]")?.alt || "";
  };

  const ownText = (el) => [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join(" ");

  const visible = (el, all) => {
    const style = el.ownerDocument.defaultView.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) return false;
    const r = absRect(el);
    if (r.w <= 0 && r.h <= 0) return false;
    if (all) return true;
    return r.x < innerWidth && r.y < innerHeight && r.x + r.w > 0 && r.y + r.h > 0;
  };

  const extras = (el, rl) => {
    let s = "";
    if (el.tagName === "INPUT" || el.tagName === "TEXTAREA") {
      const t = (el.type || "").toLowerCase();
      if (t === "checkbox" || t === "radio") s += el.checked ? " checked" : " unchecked";
      else if (secret(el)) s += el.value ? ' value="••••"' : "";
      else if (!["button", "submit", "reset", "image"].includes(t) && el.value) s += ` value=${q(el.value)}`;
    } else if (el.tagName === "SELECT") {
      const o = el.selectedOptions?.[0];
      if (o) s += ` value=${q(o.text)}`;
    } else if (rl === "textbox" && el.isContentEditable) {
      const t = el.innerText;
      if (t && t.trim()) s += ` value=${q(t)}`;
    }
    if (rl === "heading") s = ` level=${el.tagName.match(/\d/)?.[0] || el.getAttribute("aria-level") || "2"}` + s;
    if (el.disabled || el.getAttribute("aria-disabled") === "true") s += " disabled";
    const exp = el.getAttribute("aria-expanded");
    if (exp) s += exp === "true" ? " expanded" : " collapsed";
    if (el.getAttribute("aria-selected") === "true" || el.getAttribute("aria-current")) s += " selected";
    if (el.tagName === "A" && el.getAttribute("href")) {
      const href = el.getAttribute("href");
      if (!href.startsWith("javascript:")) s += ` href=${q(href.length > 120 ? href.slice(0, 119) + "…" : href)}`;
    }
    return s;
  };

  const LANDMARKS = new Set(["navigation", "main", "banner", "contentinfo", "complementary", "form", "dialog", "search", "region", "table", "list", "article", "alertdialog", "tablist", "menu", "menubar", "toolbar", "grid"]);
  const TEXTY = new Set(["paragraph", "listitem", "cell", "columnheader", "label", "generic", "article"]);

  function snapshot(filter, depth, scopeRef) {
    const all = filter === "all";
    const onlyInteractive = filter === "interactive";
    const maxDepth = Math.max(1, Number(depth) || 15);
    const root = scopeRef ? resolve(scopeRef) : document.body;
    if (!root) return { error: `Error: ${scopeRef} is stale or not found on the current page. Re-read the page to get fresh references.` };
    const out = [];
    let size = 0, truncated = false;
    const emit = (line) => {
      if (truncated) return;
      if (size + line.length + 1 > LIMIT) { truncated = true; return; }
      out.push(line);
      size += line.length + 1;
    };
    const walk = (el, level) => {
      if (truncated || !el || el.nodeType !== 1) return;
      if (["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "SVG", "HEAD", "META", "LINK"].includes(el.tagName.toUpperCase())) return;
      if (el.getAttribute("aria-hidden") === "true") return;
      const rl = role(el);
      const isInteractive = interactive(el);
      let include = false;
      let label = "";
      if (isInteractive) {
        include = visible(el, all);
        label = name(el);
      } else if (!onlyInteractive) {
        if (rl === "heading" || (rl === "img" && name(el))) {
          include = visible(el, all);
          label = name(el);
        } else if (LANDMARKS.has(rl) && el !== document.body) {
          include = visible(el, all);
          label = el.getAttribute("aria-label") || "";
        } else if (TEXTY.has(rl)) {
          const t = ownText(el);
          if (t.trim().length >= 2 && visible(el, all)) {
            include = true;
            label = t;
          }
        }
      }
      let next = level;
      if (include && el !== root) {
        if (level >= maxDepth) return;
        emit(`${"  ".repeat(level)}${rl === "generic" ? "text" : rl} ${q(label)}${extras(el, rl)} [${refOf(el)}]`);
        next = level + 1;
      }
      // Leaf-like controls: their text is already the name.
      if (isInteractive && include && !["list", "listbox", "tablist", "menu", "dialog", "form"].includes(rl) && rl !== "generic") {
        if (el.querySelector("input, select, textarea, button, a[href]") === null) return;
      }
      if (el.shadowRoot) for (const c of el.shadowRoot.children) walk(c, next);
      if (el.tagName === "IFRAME") {
        try {
          const doc = el.contentDocument;
          if (doc?.body) walk(doc.body, next);
        } catch (_) { /* cross-origin: use coordinates */ }
        return;
      }
      for (const c of el.children) walk(c, next);
    };
    walk(root, 0);
    let text = out.join("\n");
    if (!text) text = onlyInteractive ? "(No interactive elements in view. Scroll or use filter \"all\".)" : "(No content in view.)";
    if (truncated) text += `\n(Output truncated at ${LIMIT} characters. Narrow it with a smaller depth or a ref.)`;
    return { text };
  }

  // Parent in the composed tree: out of a shadow root to its host.
  const up = (n) => n.parentElement || (n.parentNode?.nodeType === 11 ? n.parentNode.host : null);
  const closest = (el, sel) => {
    for (let n = el; n; n = up(n)) if (n.matches(sel)) return n;
    return null;
  };
  const pointerAncestor = (el) => {
    for (let n = el, i = 0; n && n.nodeType === 1 && i < 6; n = up(n), i++) {
      if (n.tagName === "BODY" || n.tagName === "HTML") return null;
      if (n.ownerDocument.defaultView.getComputedStyle(n).cursor === "pointer") return n;
    }
    return null;
  };
  // Labels of the shadow hosts around an element: a component's name is often
  // on its host, not on the button inside it.
  const hostLabels = (el) => {
    const out = [];
    for (let n = el; n; n = up(n)) {
      if (n.parentNode?.nodeType !== 11) continue;
      const h = n.parentNode.host;
      const l = h.getAttribute("aria-label") || h.getAttribute("title");
      if (l) out.push(l);
    }
    return out.join(" ");
  };
  const SECRET = /\b(current-password|new-password|one-time-code|cc-number|cc-csc|cc-exp)/i;
  const SECRET_NAME = /(?<![a-z])(pass(word|wd|code|phrase)?|pwd|pw|otp|cvc|cvv|csc|pin)(?![a-z])|card.?num|one.?time|비밀번호|인증\s*번호|보안\s*코드|카드\s*번호/;
  const TEXT_LIKE = (t) => !["button", "submit", "reset", "checkbox", "radio", "image", "file", "hidden", "range", "color"].includes(t);
  // Fields once seen as password fields stay secret after a "show password" toggle.
  const wasSecret = new WeakSet();
  const secret = (el) => {
    if (el.tagName !== "INPUT") return false;
    const t = (el.type || "").toLowerCase();
    if (t === "password") {
      wasSecret.add(el);
      return true;
    }
    if (wasSecret.has(el) || SECRET.test(el.getAttribute("autocomplete") || "")) return true;
    if (!TEXT_LIKE(t)) return false;
    const words = ["name", "id", "placeholder", "aria-label", "autocomplete"].map((a) => el.getAttribute(a) || "").join(" ");
    return SECRET_NAME.test(words.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase());
  };
  for (const el of document.querySelectorAll("input[type=password]")) wasSecret.add(el);
  new MutationObserver((ms) => {
    for (const m of ms) if (m.oldValue?.toLowerCase() === "password") wasSecret.add(m.target);
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ["type"], attributeOldValue: true });
  // A frame Edwin cannot look into (cross-origin): what happens inside is unknown.
  const opaque = (el) => {
    if (!el || !["IFRAME", "FRAME", "OBJECT", "EMBED"].includes(el.tagName)) return false;
    try { return !el.contentDocument; } catch (_) { return true; }
  };
  // Focus inside a closed shadow root leaves its host focused, though the
  // host itself cannot take focus.
  const shadowFocus = (el) => !!el && !el.shadowRoot && el.tabIndex < 0 && !el.hasAttribute("tabindex") && !el.isContentEditable && el.tagName !== "DIALOG";
  const submits = (n) => (n.tagName === "BUTTON" && (n.getAttribute("type") || "submit").toLowerCase() === "submit") || (n.tagName === "INPUT" && ["submit", "image"].includes((n.type || "").toLowerCase()));
  const describe = (el) => {
    if (!el || el.nodeType !== 1) return null;
    const form = el.form?.nodeType === 1 ? el.form : closest(el, "form");
    const t = (el.type || "").toLowerCase();
    const rl = role(el);
    const editable = el.tagName === "TEXTAREA" || el.isContentEditable || (el.tagName === "INPUT" && !["button", "submit", "reset", "checkbox", "radio", "image", "file"].includes(t));
    let clickable = closest(el, "a[href], button, input, select, textarea, summary, label, [role=button], [role=link], [role=menuitem], [role=tab], [role=option], [role=checkbox], [role=switch], [onclick]");
    if (!clickable && !editable) clickable = pointerAncestor(el);
    const target = clickable || el;
    const crl = clickable ? role(clickable) : "generic";
    const hosts = hostLabels(target);
    // A plain element's text is not a control's name: only its own words count.
    const label = (clickable || editable ? name(target) : ownText(el)).trim() || hosts;
    // A submit button's formmethod overrides the form's; Enter submits with the default button.
    const submitter = submits(target) ? target : editable && form?.elements ? [...form.elements].find(submits) : null;
    const method = form ? (submitter?.getAttribute("formmethod") || form.getAttribute("method") || "").toLowerCase() : null;
    let action = null;
    if (form) try { action = new URL(submitter?.getAttribute("formaction") || form.getAttribute("action") || "", form.ownerDocument.baseURI).href; } catch (_) { /* unparsable: unknown */ }
    const searchy = (n) => (n.type || "").toLowerCase() === "search" || role(n) === "searchbox" || /search|검색|query|keyword|^q$/i.test(`${n.name || ""} ${n.id || ""} ${n.getAttribute("aria-label") || ""} ${n.placeholder || ""}`);
    return {
      role: crl,
      name: clean(label, 80),
      hosts: clean(hosts, 200),
      clickable: !!clickable,
      tag: target.tagName,
      type: (target.type || "").toLowerCase(),
      href: target.tagName === "A" ? target.getAttribute("href") : null,
      dataMethod: (target.getAttribute("data-method") || target.getAttribute("data-turbo-method") || "").toLowerCase(),
      opaque: opaque(el),
      editable,
      // What a label may hide: the words on the control, and that it only unfolds.
      shown: clean(target.innerText || "", 80),
      expands: target.hasAttribute("aria-expanded") || target.tagName === "SUMMARY",
      multiline: el.tagName === "TEXTAREA" || (el.isContentEditable && rl !== "searchbox"),
      password: secret(el),
      inForm: !!form,
      // "" when the form names no method: scripts often send it as a POST.
      formMethod: method,
      // Where submitting sends the browser.
      formAction: action,
      // A POST form is never "just a search", whatever fields it holds.
      formSearch: form && method !== "post" ? !!closest(form, "[role=search]") || !!form.querySelector("input[type=search]") || (!form.querySelector("input[type=password], textarea") && [...form.querySelectorAll("input")].some((i) => TEXT_LIKE((i.type || "").toLowerCase()) && searchy(i))) : false,
      isSubmit: submits(target) && (target.tagName !== "BUTTON" || !!(target.form || closest(target, "form"))),
      searchy: searchy(el),
    };
  };

  // Descend into open shadow roots and same-origin frames.
  const elementAt = (x, y) => {
    let el = document.elementFromPoint(x, y);
    while (el) {
      const inner = el.shadowRoot?.elementFromPoint(x, y);
      if (inner && inner !== el) {
        el = inner;
        continue;
      }
      if (el.tagName !== "IFRAME" || opaque(el)) break;
      const r = el.getBoundingClientRect();
      x -= r.left;
      y -= r.top;
      el = el.contentDocument.elementFromPoint(x, y);
    }
    return el;
  };
  const within = (el, n) => {
    for (; n; n = n.nodeType === 11 ? n.host : n.nodeType === 9 ? n.defaultView?.frameElement : n.parentNode) if (n === el) return true;
    return false;
  };
  // `n`: the node the browser hit-tested at (x, y), which can lie in a closed
  // shadow root; trusted only where it sits inside what elementAt finds.
  const hitAt = (x, y, n) => {
    const at = elementAt(x, y);
    const el = n?.nodeType === 1 ? n : n?.parentElement;
    return el && at && within(at, el) ? el : at;
  };

  // Deepest focused element, through shadow roots and same-origin frames.
  const focused = () => {
    let el = document.activeElement;
    while (el) {
      if (el.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
      else if (el.tagName === "IFRAME" && !opaque(el)) el = el.contentDocument.activeElement || null;
      else break;
    }
    return el && el.tagName !== "BODY" && el.tagName !== "HTML" ? el : null;
  };

  globalThis.__edwin = {
    viewport: () => ({ w: innerWidth, h: innerHeight, dpr: devicePixelRatio }),
    snapshot,
    // Scroll a ref into view if needed and return its center in viewport pixels.
    point(r) {
      const el = resolve(r);
      if (!el) return { error: "stale" };
      // Elements without a box (display: contents, visually hidden inputs)
      // are clicked through a child or their label.
      const big = (n) => { const b = absRect(n); return b.w >= 2 && b.h >= 2; };
      const box = big(el) ? el : [...el.querySelectorAll("*")].slice(0, 200).find(big) || [...(el.labels || [])].find(big) || el;
      let b = absRect(box);
      if (b.y < 0 || b.y + b.h > innerHeight || b.x < 0 || b.x + b.w > innerWidth) {
        box.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
        b = absRect(box);
      }
      const hits = (x, y) => {
        const at = elementAt(x, y);
        return { at, ok: within(el, at) || within(box, at) || at?.closest?.("label")?.control === el };
      };
      let x = b.x + b.w / 2, y = b.y + b.h / 2;
      let h = hits(x, y);
      // A link wrapped over two lines: its bounding box center may miss it.
      const first = box.getClientRects()[0];
      if (!h.ok && first) {
        const own = box.getBoundingClientRect();
        const fx = first.left + b.x - own.left + first.width / 2, fy = first.top + b.y - own.top + first.height / 2;
        const h2 = hits(fx, fy);
        if (h2.ok) [x, y, h] = [fx, fy, h2];
      }
      let why = "";
      if (!h.ok) {
        const d = h.at && describe(h.at);
        why = !h.at ? "nothing is at its position (it may be off-screen or have no size)"
          : opaque(h.at) ? "its position is inside a cross-origin frame Edwin cannot inspect"
          : `another element is on top of it there (${d?.role || "element"} "${d?.name || h.at.tagName.toLowerCase()}"), such as an overlay or dialog`;
      }
      return { x, y, hit: h.ok, why, desc: describe(el) };
    },
    describeRef: (r) => describe(resolve(r)),
    describeAt: (x, y, n) => describe(hitAt(x, y, n)),
    describeFocused: () => {
      const f = focused();
      const d = describe(f);
      if (d && shadowFocus(f)) d.opaque = true;
      return d;
    },
    secret,
    secretAt: (x, y, n) => { const el = hitAt(x, y, n); return !!el && (secret(el) || opaque(el)); },
    focusedSecret: () => { const f = focused(); return !f ? "" : opaque(f) ? "frame" : shadowFocus(f) ? "shadow" : secret(f) ? "password" : ""; },
    scrollAt(x, y, dx, dy) {
      let el = elementAt(x, y);
      while (el && el.nodeType === 1) {
        const st = el.ownerDocument.defaultView.getComputedStyle(el);
        const canY = dy && /(auto|scroll|overlay)/.test(st.overflowY) && el.scrollHeight > el.clientHeight;
        const canX = dx && /(auto|scroll|overlay)/.test(st.overflowX) && el.scrollWidth > el.clientWidth;
        if (canY || canX) break;
        el = el.parentElement;
      }
      const target = el && el.nodeType === 1 && el.tagName !== "BODY" && el.tagName !== "HTML" ? el : document.scrollingElement;
      target.scrollBy({ left: dx, top: dy, behavior: "instant" });
      return { ok: true };
    },
    scrollTo(r) {
      const el = resolve(r);
      if (!el) return { error: "stale" };
      el.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      return { ok: true };
    },
    formInput(r, value) {
      const el = resolve(r);
      if (!el) return { error: "stale" };
      const t = (el.type || "").toLowerCase();
      const fire = () => {
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
      };
      if (opaque(el)) return { error: "frame" };
      if (secret(el)) return { error: "password" };
      if (el.tagName === "SELECT") {
        const want = String(value).trim().toLowerCase();
        const opt = [...el.options].find((o) => o.value.toLowerCase() === want) || [...el.options].find((o) => o.text.trim().toLowerCase() === want);
        if (!opt) return { error: `No option matching ${JSON.stringify(String(value))}. Options: ${[...el.options].map((o) => JSON.stringify(o.text.trim())).join(", ")}` };
        el.value = opt.value;
        fire();
        return { ok: `Selected ${JSON.stringify(opt.text.trim())}.` };
      }
      if (el.tagName === "INPUT" && (t === "checkbox" || t === "radio")) {
        const want = value === true || value === "true" || value === 1 || value === "on";
        if (el.checked !== want) el.click();
        return { ok: `${want ? "Checked" : "Unchecked"} ${r}.` };
      }
      if (el.tagName === "INPUT" || el.tagName === "TEXTAREA") {
        const proto = el.tagName === "INPUT" ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
        el.focus();
        Object.getOwnPropertyDescriptor(proto, "value").set.call(el, String(value));
        fire();
        return { ok: `Set ${r} to ${JSON.stringify(String(value))}.` };
      }
      if (el.isContentEditable) {
        el.focus();
        el.textContent = String(value);
        el.dispatchEvent(new InputEvent("input", { bubbles: true }));
        return { ok: `Set ${r} to ${JSON.stringify(String(value))}.` };
      }
      return { error: `${r} is not a form field.` };
    },
    pageText() {
      const main = document.querySelector("main, [role=main], article");
      let text = main ? main.innerText : "";
      if (text.trim().length < 200) text = document.body?.innerText || "";
      text = text.replace(/\n{3,}/g, "\n\n").trim();
      if (text.length > LIMIT) text = text.slice(0, LIMIT) + `\n(Text truncated at ${LIMIT} characters.)`;
      return text || "(The page has no visible text.)";
    },
    find(query) {
      const words = String(query).toLowerCase().split(/\s+/).filter(Boolean);
      const SYN = { 검색: "search", 버튼: "button", 링크: "link", 입력: "textbox", 메뉴: "menu", 로그인: "login", 확인: "ok", 닫기: "close" };
      const terms = words.flatMap((w) => (SYN[w] ? [w, SYN[w]] : [w]));
      const scored = [];
      for (const el of document.querySelectorAll("body *")) {
        if (!interactive(el) && !/^H[1-6]$/.test(el.tagName) && ownText(el).trim().length < 2) continue;
        if (!visible(el, true)) continue;
        const rl = role(el);
        const hay = `${rl} ${name(el)} ${el.placeholder || ""} ${el.title || ""} ${el.getAttribute("aria-label") || ""} ${el.id || ""} ${el.name || ""}`.toLowerCase();
        let score = 0;
        for (const t of terms) if (hay.includes(t)) score += 1;
        if (score && interactive(el)) score += 0.5;
        if (score) scored.push([score, el, rl]);
      }
      scored.sort((a, b) => b[0] - a[0]);
      const lines = scored.slice(0, 20).map(([, el, rl]) => `${rl === "generic" ? "text" : rl} ${q(name(el))}${extras(el, rl)} [${refOf(el)}]`);
      return lines.length ? lines.join("\n") : `(Nothing matching ${JSON.stringify(String(query))}. Try read_page.)`;
    },
  };
})();

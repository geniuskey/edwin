// Runs only in Edwin's isolated world in the recording tab's main frame.
// A CDP binding delivers the click before a navigating document disappears.
({ binding, origin, count, paused }) => {
  globalThis.__edwinRecorder?.remove();
  const send = (data) => globalThis[binding](JSON.stringify(data));
  const host = document.createElement("div");
  const root = host.attachShadow({ mode: "closed" });
  host.style.cssText = "all:initial!important;position:fixed!important;z-index:2147483647!important;bottom:20px!important;right:20px!important";
  root.innerHTML = '<style>section{display:flex;align-items:center;gap:8px;padding:9px 12px;background:#1c1f2a;color:white;font:13px system-ui;border-radius:14px;box-shadow:0 4px 20px #0004}b{color:#ff8585}button{font:inherit;color:white;background:#383e52;border:0;border-radius:7px;padding:6px 10px;cursor:pointer}button:hover{background:#525970}#stop{background:#595bdc}</style>' +
    '<section><b></b><span></span><button id="pause"></button><button id="stop">녹화 끝내기</button><button id="move" title="위치 옮기기">↕</button></section>';
  document.documentElement.append(host);
  const sameSite = location.origin === origin && /^https?:$/.test(location.protocol);
  const pause = root.querySelector("#pause");
  const events = new AbortController();
  let expires, lastInput;
  const remove = () => {
    events.abort();
    clearTimeout(expires);
    host.remove();
    delete globalThis.__edwinRecorder;
  };
  const tick = (n, hold) => {
    if (!host.isConnected) document.documentElement.append(host);
    clearTimeout(expires);
    expires = setTimeout(remove, 4000); // Lost the app connection.
    count = n;
    paused = hold;
    root.querySelector("b").textContent = !sameSite ? "다른 사이트 · 녹화 안 함" : paused ? "일시 정지" : "● 녹화 중";
    root.querySelector("span").textContent = "Edwin · " + n + "단계";
    pause.hidden = !sameSite;
    pause.textContent = paused ? "계속 녹화" : "일시 정지";
    return true;
  };
  globalThis.__edwinRecorder = { binding, remove, tick };
  tick(count, paused);
  root.querySelector("#move").onclick = () => {
    if (host.style.top) host.style.removeProperty("top");
    else host.style.setProperty("top", "20px", "important");
    host.style.setProperty("bottom", host.style.top ? "auto" : "20px", "important");
  };
  pause.onclick = () => {
    paused = !paused;
    lastInput = null;
    send(paused ? "pause" : "resume");
    tick(count, paused);
  };
  root.querySelector("#stop").onclick = () => {
    send("stop");
    remove();
  };
  if (!sameSite) return true;

  // Prefer a unique, stable identifier. Never use value, href or page text
  // in a selector. Fall back to a structural path anchored at a unique id.
  const selector = (el) => {
    const parts = [];
    for (let node = el; node; node = node.parentElement) {
      const tag = CSS.escape(node.localName);
      for (const attr of ["id", "data-testid", "name"]) {
        const v = node.getAttribute(attr);
        if (!v || !/^[\w가-힣-]{1,64}$/.test(v) || /\d{6}|[a-f0-9]{12}/i.test(v)) continue;
        const key = attr === "id" ? "#" + CSS.escape(v) : tag + "[" + attr + '="' + v + '"]';
        if (document.querySelectorAll(key).length === 1) return [key, ...parts].join(" > ");
      }
      let i = 1;
      for (let prev = node.previousElementSibling; prev; prev = prev.previousElementSibling)
        if (prev.localName === node.localName) i++;
      parts.unshift(tag + ":nth-of-type(" + i + ")");
    }
    return parts.join(" > ");
  };
  const editable = "textarea,[contenteditable]:not([contenteditable=false]),[role=textbox]";
  const capture = (e) => {
    if (!e.isTrusted || paused || !host.isConnected || document.hidden || e.target === host || !(e.target instanceof Element)) return;
    const input = e.type === "input";
    const el = input ? e.target : e.target.closest("a,button,summary,input,[role=button],[role=tab],[role=menuitem],[role=link],[role=switch],[role=checkbox],[role=radio]");
    if (!el || __edwin.secret(el) || el.matches("input[type=file],input[type=hidden]")) return;
    const choice = el.matches("select,input[type=checkbox],input[type=radio],input[type=range],input[type=color]");
    if (input) {
      if (el === lastInput || !el.matches("input,select," + editable)) return;
      lastInput = el;
    } else {
      if (el.closest(editable) || (el.matches("input") && !el.matches("[type=button],[type=submit],[type=reset]"))) return;
      lastInput = null;
    }
    const css = selector(el);
    // Field labels and contents may change while typing. Use generic prompts.
    const label = input || el.querySelector("input,select," + editable) ? "" :
      (el.getAttribute("aria-label") || el.innerText || "").replace(/\s+/g, " ").trim().slice(0, 40);
    const title = input ? (choice ? "항목 선택하기" : "내용 입력하기") : (label || (el.matches("a") ? "링크" : "버튼")) + " 누르기";
    const body = input ? (choice ? "강조된 곳에서 원하는 항목을 선택하세요." : "강조된 입력란에 내용을 입력하세요.") :
      (label ? "강조된 **" + label + "** 항목을 누르세요." : "강조된 곳을 누르세요.");
    const path = location.pathname;
    send({ title, body, selector: css.length <= 512 ? css : "", path: path.length <= 512 ? path : "" });
  };
  for (const type of ["click", "input"])
    window.addEventListener(type, capture, { capture: true, signal: events.signal });
  return true;
}

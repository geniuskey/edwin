// Desktop guide overlay. The same page serves the highlight ring and the guide
// bubble; the window label says which. Rust sends the bubble the current step
// as the "desktop-guide" event and places both windows.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const label = window.__TAURI__.window.getCurrentWindow().label;

const $ = (s) => document.querySelector(s);

if (label === "guide-ring") {
  $(".ring").hidden = false;
} else {
  const wrap = $(".wrap");
  const card = $(".card");
  let view = null;
  let collapsed = false;
  let shown = ""; // job and step on screen, to replay the pop on a new step
  let press = null; // header pointerdown, until it turns into a drag

  const esc = (s) =>
    String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

  // **bold**, `code`, "- " lists and line breaks, as in the page overlay.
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
    for (const line of String(text ?? "").split("\n")) {
      if (/^\s*- /.test(line)) list.push(line.replace(/^\s*- /, ""));
      else {
        flush();
        out.push(line.trim() ? `<p>${inline(line)}</p>` : "");
      }
    }
    flush();
    return out.join("");
  };

  const render = (v) => {
    view = v;
    if (!v) return;
    const bar = Array.from({ length: v.total }, (_, i) => `<i class="${i < v.idx ? "done" : i === v.idx ? "now" : ""}"></i>`).join("");
    const buttons = [];
    if (v.idx > 0) buttons.push(`<button class="b" data-ev="prev">◀ 이전</button>`);
    buttons.push(`<span class="grow"></span>`);
    if (v.openLabel) buttons.push(`<button class="b go" data-ev="open">${esc(v.openLabel)}</button>`);
    if (v.manual && v.last) buttons.push(`<button class="b primary" data-ev="finish">마치기</button>`);
    else if (v.manual) buttons.push(`<button class="b primary" data-ev="next">다음 ▶</button>`);
    else buttons.push(`<button class="link" data-ev="next">건너뛰기</button>`);

    card.innerHTML = `
      <div class="head" title="끌어서 옮기기 · 두 번 눌러 제자리로">
        <img class="avatar" src="logo.png" alt="" draggable="false">
        <div class="quest"><b>${esc(v.guideTitle)}</b><span>${v.idx + 1} / ${v.total}</span></div>
        <button class="hbtn" data-ev="collapse" title="${collapsed ? "펼치기" : "접기"}">${collapsed ? "▔" : "▁"}</button>
        <button class="hbtn" data-ev="close" title="가이드 끝내기">✕</button>
      </div>
      <div class="main" ${collapsed ? "hidden" : ""}>
        <div class="bar">${bar}</div>
        <div class="body">
          <div class="step">STEP ${v.idx + 1} / ${v.total}</div>
          <h3>${esc(v.title)}</h3>
          ${markup(v.body)}
          ${v.code ? `<pre>${esc(v.code)}</pre><button class="b" data-ev="copy">복사하기</button>` : ""}
          ${v.tip ? `<div class="tip"><b class="label">팁</b>${markup(v.tip).replace(/<\/?p>/g, "")}</div>` : ""}
          ${v.manual ? "" : `<div class="status"><span class="dot"></span>해 보면 자동으로 다음 단계로 넘어가요</div>`}
        </div>
        <div class="actions">${buttons.join("")}</div>
      </div>
      ${v.celebrate ? `<div class="celebrate"><div class="big">✓</div>잘했어요!</div>` : ""}`;
    wrap.hidden = false;
    const key = `${v.jobId}:${v.idx}`;
    if (key !== shown) {
      shown = key;
      card.classList.remove("enter");
      void card.offsetWidth;
      card.classList.add("enter");
    }
  };

  card.addEventListener("click", (e) => {
    const b = e.target.closest("[data-ev]");
    if (!b || !view) return;
    const ev = b.dataset.ev;
    // A click brings Edwin to the front; give focus back, except when a
    // program opens and takes the front itself.
    const refocus = () => ev !== "open" && invoke("desktop_guide_refocus").catch(() => {});
    if (ev === "collapse") {
      collapsed = !collapsed;
      render(view);
      refocus();
    } else if (ev === "copy") {
      invoke("desktop_guide_copy", { text: view.code || "" }).then(
        () => {
          b.textContent = "복사했어요. 터미널에서 Ctrl+V";
          refocus();
        },
        () => (b.textContent = "복사하지 못했어요. 직접 선택해 복사하세요"),
      );
    } else {
      invoke("desktop_guide_event", { jobId: view.jobId, event: ev }).then(refocus, () => {});
    }
  });

  // Drag by the header once the pointer really moves; a plain click stays a click.
  card.addEventListener("pointerdown", (e) => {
    press = e.button === 0 && e.target.closest(".head") && !e.target.closest("button") ? { x: e.screenX, y: e.screenY } : null;
  });
  card.addEventListener("pointermove", (e) => {
    if (!press || !(e.buttons & 1)) return;
    if (Math.abs(e.screenX - press.x) + Math.abs(e.screenY - press.y) < 4) return;
    press = null;
    invoke("desktop_guide_move", { drag: true });
  });
  card.addEventListener("pointerup", () => (press = null));
  card.addEventListener("dblclick", (e) => {
    if (e.target.closest(".head") && !e.target.closest("button")) invoke("desktop_guide_move", { drag: false });
  });

  new ResizeObserver(() => {
    if (!wrap.hidden) invoke("desktop_guide_fit", { height: wrap.offsetHeight });
  }).observe(wrap);

  listen("desktop-guide", (e) => render(e.payload));
  invoke("desktop_guide_view").then(render);
}

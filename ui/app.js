// Edwin launcher UI. Talks to the Rust side through Tauri commands and the
// "job-updated" event; jobs live in the backend, this file only renders them.
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (sel) => document.querySelector(sel);
const jobsEl = $("#jobs");
const input = $("#request");
const resultsEl = $("#results");
const listEl = $("#results-list");
const detailEl = $("#detail");
const chipEl = $("#scope-chip");

const state = {
  jobs: new Map(), // id -> job
  order: [], // newest first
  expanded: null, // job id shown open
  // UI-only choices that must survive re-renders.
  repoChoice: {}, // jobId -> path
  approvals: {}, // jobId -> Set(changeId)
  openOutputs: new Set(), // `${jobId}/${stepId}`
  history: JSON.parse(localStorage.getItem("history") || "[]"),
  historyPos: -1,
  skill: null, // the skill or built-in task the box is scoped to
  skillsDir: null,
  skillErrors: [],
};

// ---- helpers --------------------------------------------------------------

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

const STATUS = {
  planning: "확인 중",
  needsInput: "응답 필요",
  awaitingApproval: "승인 대기",
  running: "진행 중",
  succeeded: "완료",
  failed: "실패",
  cancelled: "취소됨",
};
const STEP_ICON = { pending: "○", running: "●", done: "✓", failed: "✕", skipped: "–", cancelled: "■" };
const STEP_KIND = { read: "조회", change: "변경", build: "빌드" };
const INTERPRETED_BY = { llm: "LLM", rules: "내장 규칙", user: "직접 선택" };
const TOOL_STATE = { ok: "충족", missing: "없음", outdated: "버전 부족", unknown: "확인 불가" };

const fmtTime = (iso) =>
  new Intl.DateTimeFormat("ko-KR", { month: "numeric", day: "numeric", weekday: "short", hour: "2-digit", minute: "2-digit" }).format(new Date(iso));
const isActive = (j) => !["succeeded", "failed", "cancelled"].includes(j.status);

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e));
    throw e;
  }
}

function toast(msg, kind = "failure", ms = 6000) {
  const el = document.createElement("div");
  el.className = `card ${kind}`;
  el.textContent = msg;
  $("#toasts").append(el);
  setTimeout(() => el.remove(), ms);
}

// ---- rendering ------------------------------------------------------------

function renderAll() {
  syncView();
  const existing = new Map([...jobsEl.querySelectorAll(".job")].map((el) => [el.dataset.id, el]));
  for (const [id, el] of existing) if (!state.jobs.has(id)) el.remove();
  let prev = null;
  for (const id of state.order) {
    let el = existing.get(id);
    if (!el) {
      el = document.createElement("article");
      el.className = "job";
      el.dataset.id = id;
      renderJob(el, state.jobs.get(id));
    }
    if (prev ? prev.nextSibling !== el : jobsEl.firstChild !== el) {
      prev ? prev.after(el) : jobsEl.prepend(el);
    }
    prev = el;
  }
}

/// Open one job; the one that was open closes.
function expand(id) {
  state.expanded = id;
  for (const el of jobsEl.querySelectorAll(".job")) renderJob(el, state.jobs.get(el.dataset.id));
}

function renderJobById(id) {
  const el = jobsEl.querySelector(`.job[data-id="${CSS.escape(id)}"]`);
  if (el) renderJob(el, state.jobs.get(id));
  else renderAll();
}

let composing = false;
const deferred = new Set();
jobsEl.addEventListener("compositionstart", () => (composing = true));
jobsEl.addEventListener("compositionend", () => {
  composing = false;
  for (const id of deferred) renderJobById(id);
  deferred.clear();
});

function renderJob(el, job) {
  // Replacing the field mid-composition would break Korean input.
  if (composing && el.contains(document.activeElement)) {
    deferred.add(job.id);
    return;
  }
  const open = state.expanded === job.id;
  // Keep output panes scrolled to the bottom unless the user scrolled up.
  const pinnedScroll = new Map();
  el.querySelectorAll("pre.out").forEach((pre) => {
    pinnedScroll.set(pre.dataset.key, pre.scrollHeight - pre.scrollTop - pre.clientHeight < 20 ? null : pre.scrollTop);
  });
  const promptKey = JSON.stringify(job.prompt ?? null);
  const samePromptShown = el.dataset.prompt === promptKey;
  el.dataset.prompt = promptKey;
  const typed = samePromptShown
    ? new Map([...el.querySelectorAll("input[id], textarea[id]")].map((i) => [i.id, i.type === "checkbox" ? i.checked : i.value]))
    : new Map();
  const active = el.contains(document.activeElement) ? document.activeElement : null;
  const focusedId = active?.id || "";
  const selection = active && "selectionStart" in active ? [active.selectionStart, active.selectionEnd] : null;
  el.innerHTML = `
    <div class="job-head" data-action="toggle" role="button" tabindex="0" aria-expanded="${open}">
      <span class="badge ${job.status}">${STATUS[job.status]}</span>
      <span class="job-title" title="${esc(job.request)}">${esc(job.request)}</span>
      <span class="job-time">${fmtTime(job.createdAt)}</span>
    </div>
    ${open ? `<div class="job-body">${jobBody(job)}</div>` : ""}`;
  el.querySelectorAll("pre.out").forEach((pre) => {
    const saved = pinnedScroll.get(pre.dataset.key);
    pre.scrollTop = saved == null ? pre.scrollHeight : saved;
  });
  for (const [id, v] of typed) {
    const i = el.querySelector(`#${CSS.escape(id)}`);
    if (i) i.type === "checkbox" ? (i.checked = v) : (i.value = v);
  }
  const refocus = focusedId && el.querySelector(`#${CSS.escape(focusedId)}`);
  if (refocus) {
    refocus.focus();
    if (selection && selection[0] != null) {
      try {
        refocus.setSelectionRange(...selection);
      } catch {}
    }
  }
}

function jobBody(job) {
  return `
    <dl class="meta">
      <dt>할 일</dt><dd>${esc(job.task)}</dd>
      <dt>실행 대상</dt><dd>${esc(job.target || "확인 중")}</dd>
      <dt>해석</dt><dd>${INTERPRETED_BY[job.interpretedBy] || "내장 규칙"}</dd>
    </dl>
    ${job.prompt ? promptCard(job) : ""}
    ${outcomeCard(job)}
    <ol class="steps">${job.steps.map((s) => stepItem(job, s)).join("")}</ol>
    ${resultSection(job)}
    <div class="actions" style="display:flex;gap:8px;margin-top:8px">
      ${isActive(job) ? `<button class="btn danger" data-action="cancel">작업 취소</button>` : ""}
    </div>`;
}

function stepItem(job, s) {
  const key = `${job.id}/${s.id}`;
  const hasOut = s.output || s.command;
  // The model's notes between browser actions.
  if (s.id.startsWith("note-")) return `<li class="step note">${esc(s.title)}</li>`;
  return `
    <li class="step">
      <div class="step-line">
        <span class="step-icon ${s.status}">${STEP_ICON[s.status]}</span>
        <span class="step-title">${esc(s.title)}</span>
        <span class="step-kind">${STEP_KIND[s.kind]}</span>
      </div>
      ${s.detail ? `<div class="step-detail">${esc(s.detail)}</div>` : ""}
      ${
        hasOut
          ? `<details data-key="${esc(key)}" ${state.openOutputs.has(key) || s.status === "failed" ? "open" : ""}>
              <summary>${s.command ? `<code>${esc(s.command)}</code>` : "출력"}</summary>
              ${s.output ? `<pre class="out" data-key="${esc(key)}">${esc(s.output)}</pre>` : ""}
              ${s.logPath ? `<button class="link" data-action="open-path" data-path="${esc(s.logPath)}">전체 로그 열기</button>` : ""}
            </details>`
          : ""
      }
    </li>`;
}

function promptCard(job) {
  const p = job.prompt;
  if (p.type === "selectRepo") {
    const chosen = state.repoChoice[job.id] ?? p.candidates[0]?.path;
    return `
      <div class="card attention">
        <h4>${esc(p.message)}</h4>
        ${p.candidates
          .map(
            (c) => `
          <label class="option">
            <input type="radio" name="repo-${job.id}" value="${esc(c.path)}" ${c.path === chosen ? "checked" : ""} data-action="pick-repo" />
            <span><strong>${esc(c.name)}</strong> <span class="tag">${esc(c.reason)}</span>
              <div class="sub">${esc(c.path)}${c.remote ? ` · ${esc(c.remote)}` : ""}</div></span>
          </label>`,
          )
          .join("")}
        <div class="actions">
          ${p.candidates.length ? `<button class="btn primary" data-action="confirm-repo">이 저장소로 진행</button>` : ""}
          <button class="btn" data-action="browse-repo">폴더 직접 선택…</button>
          <button class="btn ghost" data-action="cancel">취소</button>
        </div>
      </div>`;
  }
  if (p.type === "approve") {
    if (!state.approvals[job.id]) state.approvals[job.id] = new Set(p.changes.filter((c) => c.automatic).map((c) => c.id));
    const sel = state.approvals[job.id];
    return `
      <div class="card attention">
        <h4>${esc(p.message)}</h4>
        ${p.changes
          .map(
            (c) => `
          <label class="option ${c.automatic ? "" : "disabled"}">
            <input type="checkbox" value="${esc(c.id)}" data-action="toggle-change" ${sel.has(c.id) ? "checked" : ""} ${c.automatic ? "" : "disabled"} />
            <span><span class="tag">${esc(c.action)}</span><strong>${esc(c.target)}</strong>
              <div class="sub">${esc(c.description)}</div>
              ${c.automatic ? "" : `<div class="sub">자동으로 처리할 수 없어 안내만 합니다.</div>`}
              ${c.commands.length ? `<div class="cmds">${c.commands.map((x) => `<code>${esc(x)}</code>`).join("")}</div>` : ""}
            </span>
          </label>`,
          )
          .join("")}
        <div class="actions">
          <button class="btn primary" data-action="approve">선택한 항목 승인하고 진행</button>
          <button class="btn ghost" data-action="decline">승인하지 않음</button>
        </div>
      </div>`;
  }
  if (p.type === "llmSetup") {
    return `
      <div class="card attention">
        <h4>${esc(p.message)}</h4>
        <div class="grid2">
          <input type="text" ${lockedLLM() ? "hidden" : ""} id="llm-url-${job.id}" placeholder="API 주소 (기본: https://api.openai.com/v1)" />
          <input type="text" ${lockedLLM() ? "hidden" : ""} id="llm-model-${job.id}" placeholder="모델 (예: 게이트웨이의 모델 이름)" />
          <input type="password" id="llm-key-${job.id}" data-enter="save-llm" placeholder="API 키 (필요 없으면 비워 두기)" />
          <button class="btn primary" data-action="save-llm">저장하고 계속</button>
        </div>
        <p class="hint">OpenAI 호환 Chat Completions API라면 어디든 됩니다(사내 게이트웨이, Azure OpenAI, vLLM, Ollama 등). 키 헤더 이름이나 추가 헤더는 설정에서 바꿉니다.</p>
        <div class="actions">
          <button class="btn" data-action="open-settings">설정 열기</button>
          <button class="btn" data-action="retry">다시 시도</button>
          <button class="btn ghost" data-action="cancel">취소</button>
        </div>
      </div>`;
  }
  if (p.type === "ask") {
    return `
      <div class="card attention">
        <h4>${p.login ? "로그인이 필요합니다" : "AI의 질문"}</h4>
        <p class="question">${esc(p.question)}</p>
        ${
          p.login
            ? `<p class="hint">Edwin 브라우저 창에서 직접 로그인한 뒤 ‘로그인했어요’를 누르세요. Edwin은 비밀번호를 입력하지 않습니다.</p>
               <div class="actions">
                 <button class="btn primary" data-action="answer-login">로그인했어요</button>
                 <button class="btn" data-action="show-browser">브라우저 창 보기</button>
               </div>`
            : ""
        }
        <div class="row">
          <input type="text" id="answer-${job.id}" data-enter="answer" placeholder="${p.login ? "다른 답변 (선택)" : "답변"}" />
          <button class="btn ${p.login ? "" : "primary"}" data-action="answer">답하기</button>
        </div>
      </div>`;
  }
  if (p.type === "confirmAction") {
    return `
      <div class="card attention">
        <h4>${esc(p.message)}</h4>
        <p class="confirm-action">${esc(p.action)}</p>
        ${p.url ? `<p class="sub">${esc(p.url)}</p>` : ""}
        ${
          p.site && p.remember
            ? `<label class="option"><input type="checkbox" id="allow-${job.id}" />
                 <span>${esc(p.site)}에서는 이번 작업 동안 다시 묻지 않기</span></label>`
            : ""
        }
        <div class="actions">
          <button class="btn primary" data-action="confirm-yes">실행</button>
          <button class="btn ghost" data-action="confirm-no">거절</button>
          <button class="btn" data-action="show-browser">브라우저에서 보기</button>
        </div>
      </div>`;
  }
  if (p.type === "connectGitHub") {
    return `
      <div class="card attention">
        <h4>${esc(p.message)}</h4>
        <div class="row">
          <input type="password" id="token-${job.id}" placeholder="개인 액세스 토큰 (ghp_… 또는 github_pat_…)" />
          <button class="btn primary" data-action="connect-github">연결하고 계속</button>
        </div>
        <p class="hint">GitHub CLI를 쓴다면 터미널에서 <code>gh auth login</code> 후 ‘다시 시도’를 누르세요.
          토큰 권한: 클래식은 <code>repo</code>, 세분화된 토큰은 Actions·Metadata 읽기.</p>
        <div class="actions">
          <button class="btn" data-action="retry">다시 시도</button>
          <button class="btn ghost" data-action="cancel">취소</button>
        </div>
      </div>`;
  }
  return "";
}

/// Completion / failure / cancellation summary.
function outcomeCard(job) {
  if (isActive(job)) return "";
  const done = job.steps.filter((s) => s.status === "done");
  const broken = job.steps.filter((s) => s.status === "failed" || s.status === "cancelled");
  const skipped = job.steps.filter((s) => s.status === "skipped");
  const changes = job.appliedChanges;
  const cls = job.status === "succeeded" ? "success" : job.status === "failed" ? "failure" : "";
  const list = (items) => `<ul>${items.map((x) => `<li>${x}</li>`).join("")}</ul>`;
  const changesHtml = changes.length
    ? list(changes.map((c) => `${esc(c.description)} <span class="muted">(${esc(c.target)})</span>`))
    : `<p class="muted" style="margin:2px 0">${job.steps.every((s) => s.kind === "read") ? "없음 (조회만 했습니다)" : "없음"}</p>`;
  if (job.status === "succeeded") {
    return `<div class="card success"><h4>✓ ${esc(job.summary)}</h4>
      <div class="summary-lists"><div><h5>적용된 변경</h5>${changesHtml}</div></div></div>`;
  }
  return `
    <div class="card ${cls}">
      <h4>${job.status === "failed" ? "✕" : "■"} ${esc(job.summary)}</h4>
      <div class="summary-lists">
        <div><h5>완료된 단계</h5>${done.length ? list(done.map((s) => esc(s.title))) : `<p class="muted" style="margin:2px 0">없음</p>`}</div>
        <div><h5>${job.status === "failed" ? "실패한 단계" : "중단된 단계"}</h5>${
          broken.length ? list(broken.map((s) => `${esc(s.title)}${s.detail ? ` — ${esc(s.detail)}` : ""}`)) : `<p class="muted" style="margin:2px 0">없음</p>`
        }</div>
        ${skipped.length ? `<div><h5>실행하지 않은 단계</h5>${list(skipped.map((s) => esc(s.title)))}</div>` : ""}
        <div><h5>이미 적용된 변경</h5>${changesHtml}</div>
      </div>
    </div>`;
}

function resultSection(job) {
  const r = job.result;
  if (!r) return "";
  if (r.type === "setup") {
    const rows = r.tools
      .map(
        (t) => `<tr>
          <td>${esc(t.name)}</td>
          <td>${esc(t.required || "아무 버전")}</td>
          <td>${esc(t.found || "—")}</td>
          <td class="state-${t.state}">${TOOL_STATE[t.state]}</td>
          <td class="muted">${esc(t.sources.join(", "))}</td>
        </tr>`,
      )
      .join("");
    const b = r.build;
    const build = !b
      ? ""
      : b.success
        ? `<div class="card success"><h4>빌드 성공</h4><div class="cmds">${b.commands.map((c) => `<code>${esc(c)}</code>`).join(" ")}</div></div>`
        : `<div class="card failure"><h4>빌드 실패${b.failedCommand ? `: <code>${esc(b.failedCommand)}</code>` : ""}</h4>
            ${b.errorExcerpt ? `<pre class="out" data-key="${esc(job.id)}/build-error">${esc(b.errorExcerpt)}</pre>` : ""}
            ${b.logPath ? `<button class="link" data-action="open-path" data-path="${esc(b.logPath)}">전체 로그 열기</button>` : ""}
          </div>`;
    return `
      <h4 style="margin:12px 0 6px">도구 확인 결과 · ${esc(r.repoName)}</h4>
      <table><thead><tr><th>도구</th><th>필요</th><th>설치됨</th><th>상태</th><th>근거</th></tr></thead><tbody>${rows}</tbody></table>
      ${r.notes.length ? `<ul class="hint">${r.notes.map((n) => `<li>${esc(n)}</li>`).join("")}</ul>` : ""}
      ${build}`;
  }
  if (r.type === "browser") {
    const u = r.usage;
    return `
      ${r.answer ? `<h4 style="margin:12px 0 6px">결과</h4><div class="answer">${esc(r.answer)}</div>` : ""}
      <p class="muted">${esc(r.model)} · 요청 ${r.turns}회 · 브라우저 동작 ${r.actions}회${r.sites.length ? ` · 방문: ${r.sites.map(esc).join(", ")}` : ""}
        · 토큰 입력 ${u.input.toLocaleString()}${u.cacheRead ? ` (캐시 ${u.cacheRead.toLocaleString()})` : ""} / 출력 ${u.output.toLocaleString()}</p>
      ${r.finalUrl ? `<button class="link" data-action="show-browser">브라우저 창 보기</button>` : ""}`;
  }
  if (r.type === "guide") {
    const pct = Math.round(((r.completed + r.skipped) / r.total) * 100);
    return `
      <div class="card ${r.finished ? "success" : ""}">
        <h4>${r.finished ? "🏆 퀘스트 완료" : "가이드 진행"} · ${esc(r.title)}</h4>
        <div class="progress"><i style="width:${pct}%"></i></div>
        <p class="muted" style="margin:4px 0 0">${r.total}단계 중 ${r.completed}단계 완료${r.skipped ? ` · 건너뜀 ${r.skipped}` : ""}</p>
        <div class="actions"><button class="btn" data-action="restart-guide" data-guide="${esc(r.guideId)}">${r.finished ? "다시 하기" : "처음부터 다시"}</button></div>
      </div>`;
  }
  if (r.type === "actionsFailures") {
    const range = `${fmtTime(r.since)} ~ ${r.until ? fmtTime(r.until) : "지금"}`;
    const skipped = r.reposSkipped.length
      ? `<details><summary class="muted">Actions를 읽을 수 없는 저장소 ${r.reposSkipped.length}개</summary><p class="hint">${r.reposSkipped.map(esc).join(", ")}</p></details>`
      : "";
    if (!r.failures.length) {
      return `<div class="card success"><h4>${esc(r.periodLabel)} 실패한 실행이 없습니다</h4>
        <p class="muted" style="margin:0">@${esc(r.account)} · 저장소 ${r.reposChecked}개 확인 · ${range}</p>${skipped}</div>`;
    }
    const rows = r.failures
      .map(
        (f) => `<tr>
          <td>${esc(f.repo)}</td>
          <td>${esc(f.workflow)} <span class="muted">#${f.runNumber}</span><div class="muted">${esc(f.title)}</div></td>
          <td>${fmtTime(f.createdAt)}</td>
          <td>${esc(f.branch || "")}<div class="muted">${esc(f.event)}</div></td>
          <td><button class="link" data-action="open-url" data-url="${esc(f.url)}">열기</button></td>
        </tr>`,
      )
      .join("");
    return `
      <h4 style="margin:12px 0 6px">실패한 실행 ${r.failures.length}건 · @${esc(r.account)} · ${range}</h4>
      <table><thead><tr><th>저장소</th><th>워크플로</th><th>실행 시각</th><th>브랜치</th><th>상세</th></tr></thead><tbody>${rows}</tbody></table>
      ${skipped}`;
  }
  return "";
}

// ---- actions --------------------------------------------------------------

let submitting = false;
/// Start a job. With `skill` the request goes to that skill without being interpreted.
async function submit(text = input.value.trim(), skill = null, remember = !skill) {
  if (!text || submitting) return;
  submitting = true;
  let id;
  try {
    id = await call("submit_request", { text, skill });
  } finally {
    submitting = false;
  }
  if (remember) {
    state.history = [text, ...state.history.filter((h) => h !== text)].slice(0, 30);
    localStorage.setItem("history", JSON.stringify(state.history));
  }
  state.historyPos = -1;
  expand(id);
  exitSkill();
  input.value = "";
  showJobs();
}

const respond = (jobId, response) => call("respond", { jobId, response });

jobsEl.addEventListener("keydown", (e) => {
  if ((e.key === "Enter" || e.key === " ") && e.target.classList?.contains("job-head")) {
    e.preventDefault();
    e.target.click();
  }
});

jobsEl.addEventListener("click", async (e) => {
  const t = e.target.closest("[data-action]");
  if (!t) return;
  const jobEl = t.closest(".job");
  const id = jobEl?.dataset.id;
  const job = id && state.jobs.get(id);
  switch (t.dataset.action) {
    case "toggle":
      state.expanded = state.expanded === id ? null : id;
      renderAll();
      for (const el of jobsEl.querySelectorAll(".job")) renderJob(el, state.jobs.get(el.dataset.id));
      jobsEl.querySelector(`.job[data-id="${CSS.escape(id)}"] .job-head`)?.focus();
      break;
    case "cancel":
      await call("cancel_job", { jobId: id });
      break;
    case "pick-repo":
      state.repoChoice[id] = t.value;
      break;
    case "confirm-repo": {
      const path = state.repoChoice[id] ?? job.prompt.candidates[0]?.path;
      if (path) await respond(id, { type: "selectRepo", path });
      break;
    }
    case "browse-repo": {
      const path = await call("pick_folder");
      if (path) await respond(id, { type: "selectRepo", path });
      break;
    }
    case "toggle-change": {
      const set = state.approvals[id];
      t.checked ? set.add(t.value) : set.delete(t.value);
      break;
    }
    case "approve":
      await respond(id, { type: "approve", approved: true, changeIds: [...(state.approvals[id] || [])] });
      break;
    case "decline":
      await respond(id, { type: "approve", approved: false, changeIds: [] });
      break;
    case "connect-github": {
      const token = jobEl.querySelector(`#token-${CSS.escape(id)}`).value;
      const login = await call("github_connect", { token });
      toastOk(`@${login} 계정을 연결했습니다`);
      await respond(id, { type: "retry" });
      break;
    }
    case "retry":
      await respond(id, { type: "retry" });
      break;
    case "save-llm": {
      const q = (k) => jobEl.querySelector(`#${k}-${CSS.escape(id)}`).value.trim();
      const [url, model, key] = [q("llm-url"), q("llm-model"), q("llm-key")];
      const v = await call("get_settings");
      const settings = { ...v.settings, llm: { ...v.settings.llm, baseUrl: url || v.settings.llm.baseUrl, model: model || v.settings.llm.model } };
      const warning = await call("save_settings", { settings });
      if (warning) toast(warning);
      if (key) await call("set_llm_key", { key, baseUrl: settings.llm.baseUrl });
      await respond(id, { type: "retry" });
      break;
    }
    case "open-settings":
      showSettings();
      break;
    case "answer": {
      const text = jobEl.querySelector(`#answer-${CSS.escape(id)}`).value.trim();
      if (!text) return toast("답변을 입력하세요");
      await respond(id, { type: "answer", text });
      break;
    }
    case "answer-login":
      await respond(id, { type: "answer", text: "로그인했습니다. 계속하세요." });
      break;
    case "confirm-yes": {
      const allow = jobEl.querySelector(`#allow-${CSS.escape(id)}`)?.checked ?? false;
      await respond(id, { type: "confirmAction", approved: true, allowSite: allow });
      break;
    }
    case "confirm-no":
      await respond(id, { type: "confirmAction", approved: false, allowSite: false });
      break;
    case "show-browser":
      await openBrowser();
      break;
    case "open-url":
      await call("open_url", { url: t.dataset.url });
      break;
    case "open-path":
      await call("open_path", { path: t.dataset.path });
      break;
    case "restart-guide":
      await startGuide(t.dataset.guide);
      break;
  }
});

// Enter in a prompt's input presses its button.
jobsEl.addEventListener("keydown", (e) => {
  const action = e.target.dataset?.enter;
  if (e.key === "Enter" && !e.isComposing && action) {
    e.preventDefault();
    e.target.closest(".card").querySelector(`[data-action="${action}"]`)?.click();
  }
});

async function openBrowser() {
  const r = await call("open_browser");
  if (r === "busy") toast("웹 작업이 브라우저를 사용하는 중입니다. 작업 표시줄에서 브라우저 창을 여세요.");
}

// Remember which output panes are open across re-renders.
jobsEl.addEventListener(
  "toggle",
  (e) => {
    const d = e.target;
    if (d.tagName !== "DETAILS" || !d.dataset.key) return;
    d.open ? state.openOutputs.add(d.dataset.key) : state.openOutputs.delete(d.dataset.key);
  },
  true,
);

function toastOk(msg) {
  toast(msg, "success", 3000);
}

// ---- launcher ---------------------------------------------------------------
// One ranked list for skills, repositories, commands and recent requests.
// "/" lists skills, "@" repositories, ">" commands. Picking an agent skill or
// a built-in task scopes the box to it (state.skill): the request then goes
// straight to it.

let PLACEHOLDER = "할 일을 맡기거나 스킬·저장소를 찾으세요";
const enabled = (key) => !state.edition || !!state.edition.features[key];
const lockedLLM = () => !!state.edition && (!state.edition.policy.allowExternalLlm || !state.edition.policy.allowCustomEndpoint);
const SCOPES = { "/": "skills", "@": "repos", ">": "commands" };
const NO_MATCH = { skills: "맞는 스킬이 없습니다.", repos: "맞는 저장소가 없습니다.", commands: "맞는 명령이 없습니다." };
const SKILL_SOURCE = { builtIn: "", team: "팀", user: "개인" };
const ICON = { ask: "✦", run: "✦", guide: "▶", agent: "◆", task: "◇", repo: "⎇", command: "›", history: "↺", example: "✎", more: "…" };
const REPO_ACTIONS = [
  { with: "primary", label: "편집기에서 열기", key: "Enter" },
  { with: "terminal", label: "터미널", key: "Ctrl+Enter" },
  { with: "folder", label: "탐색기", key: "Shift+Enter" },
  { with: "web", label: "웹에서 보기", key: "Ctrl+G", web: true },
  { with: "copy", label: "경로 복사", key: "Ctrl+Shift+C" },
  { with: "setup", label: "빌드 준비", key: "Ctrl+B" },
];
const COMMANDS = [
  { title: "설정 열기", sub: "단축키, LLM API, GitHub 계정, 브라우저, 스킬 폴더", words: "settings 단축키 llm api 키 토큰 github 계정 모델", run: () => showSettings() },
  { feature: "recorder", title: "가이드 녹화기", sub: "웹에서 직접 시범을 보이고 단계별 가이드로 저장합니다", words: "record recorder 튜토리얼 만들기 녹화", run: () => showRecorder() },
  { feature: "browser", title: "Edwin 브라우저 열기", sub: "웹 작업에 쓰는 브라우저 창을 열어 사이트에 미리 로그인합니다", words: "browser 로그인 login 웹", run: () => openBrowser() },
  { personal: true, title: "스킬 폴더 열기", sub: "SKILL.md가 든 폴더를 넣으면 스킬이 추가됩니다", words: "skill folder 추가 개인", run: () => state.skillsDir && call("open_path", { path: state.skillsDir }) },
  { title: "끝난 작업 지우기", sub: "완료·실패·취소된 작업을 목록에서 지웁니다", words: "clear 정리 삭제", run: () => call("clear_finished") },
  { title: "Edwin 종료", sub: "트레이에서도 내리고 완전히 끕니다", words: "quit exit 끝내기 닫기", run: () => invoke("quit") },
];

const res = { key: null, scope: "all", query: "", items: [], sel: -1, seq: 0, indexing: false, note: "", skillTotal: 0 };

function parseInput() {
  const raw = input.value.trimStart();
  if (state.skill) return { scope: "skill", query: raw.trim() };
  const scope = SCOPES[raw[0]];
  return scope ? { scope, query: raw.slice(1).trim() } : { scope: "all", query: raw.trim() };
}
const keyOf = (p) => `${p.scope}\n${state.skill?.name ?? ""}\n${p.query}`;

/// Mark the first item of a section with its heading.
function headed(head, items) {
  if (items.length) items[0] = { ...items[0], head };
  return items;
}

function matchCommands(query) {
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
  const q = tokens.join(" ");
  return COMMANDS.map((c) => {
    if ((c.feature && !enabled(c.feature)) || (c.personal && state.edition && !state.edition.policy.allowPersonalSkills)) return null;
    const title = c.title.toLowerCase();
    if (!tokens.every((t) => `${title} ${c.words}`.includes(t))) return null;
    return { type: "command", ...c, score: !q ? 0 : title.startsWith(q) ? 800 : title.includes(q) ? 600 : 400 };
  })
    .filter(Boolean)
    .sort((a, b) => b.score - a.score);
}

function homeItems(r) {
  return [
    ...headed("최근 요청", state.history.slice(0, 3).map((text) => ({ type: "history", text }))),
    ...headed("추천 스킬", r.skills.map((s) => ({ type: "skill", ...s }))),
    { type: "more", title: "모든 스킬 보기", sub: `${r.skillTotal}개 · 이름, 설명, 예시로 찾을 수 있습니다`, fill: "/", key: "/" },
  ];
}

function mixedItems(query, r) {
  const skills = r.skills.map((s) => ({ type: "skill", ...s }));
  const picked = skills.find((s) => s.name === r.picked);
  const rest = skills.filter((s) => s !== picked);
  if (r.skillMatches > r.skills.length) {
    rest.push({ type: "more", title: `스킬 ${r.skillMatches - r.skills.length}개 더 보기`, sub: "맞는 스킬을 모두 봅니다", fill: `/${query}` });
  }
  const repos = r.repos.map((x) => ({ type: "repo", ...x }));
  const commands = matchCommands(query).slice(0, 3);
  const q = query.toLowerCase();
  const recent = state.history
    .filter((h) => h !== query && h.toLowerCase().includes(q))
    .slice(0, 3)
    .map((text) => ({ type: "history", text }));
  const found = [
    ["스킬", rest],
    ["저장소", repos],
    ["명령", commands],
    ["최근 요청", recent],
  ]
    .filter(([, items]) => items.length)
    .sort((a, b) => (b[1][0].score ?? 0) - (a[1][0].score ?? 0))
    .flatMap(([head, items]) => headed(head, items));
  // The rules send this text to `picked` anyway: say so, and run exactly that.
  if (picked) return [{ ...picked, picked: true, head: "이 스킬이 실행합니다" }, ...found];
  const ask = { type: "ask", text: query };
  // A sentence is a request; a single word is more likely a name.
  return /\s/.test(query) || !found.length ? [ask, ...found] : [...found, { ...ask, head: "요청" }];
}

function browseItems(query, r) {
  const items = r.skills.map((s) => ({ type: "skill", ...s }));
  if (query) return headed(`스킬 ${r.skillMatches}개`, items);
  const count = {};
  for (const s of items) count[s.category] = (count[s.category] || 0) + 1;
  return items.map((s, i) => (i && items[i - 1].category === s.category ? s : { ...s, head: `${s.category || "기타"} · ${count[s.category]}` }));
}

function scopedItems(query) {
  if (query) return [{ type: "run", text: query }];
  return headed("예시", state.skill.examples.map((text) => ({ type: "example", text })));
}

async function search() {
  const p = parseInput();
  const seq = ++res.seq;
  // Switch between jobs and results at once; the rows follow.
  res.scope = p.scope;
  res.query = p.query;
  syncView();
  let items;
  if (p.scope === "skill") items = scopedItems(p.query);
  else if (p.scope === "commands") items = headed("명령", matchCommands(p.query));
  else {
    let r = { skills: [], skillMatches: 0, skillTotal: res.skillTotal, repos: [], indexing: false, picked: null };
    try {
      r = await invoke("launcher_search", p);
    } catch {}
    if (seq !== res.seq) return;
    res.skillTotal = r.skillTotal;
    res.indexing = r.indexing && p.scope !== "skills" && !!p.query;
    if (p.scope === "skills") items = browseItems(p.query, r);
    else if (p.scope === "repos") items = headed("저장소", r.repos.map((x) => ({ type: "repo", ...x })));
    else items = p.query ? mixedItems(p.query, r) : homeItems(r);
  }
  const key = keyOf(p);
  if (res.key !== key) {
    // Nothing is preselected on the home list or among a skill's examples.
    const open = p.scope === "skill" ? !!p.query : p.scope !== "all" || !!p.query;
    res.sel = open && items.length ? 0 : -1;
    res.note = "";
  }
  res.sel = Math.min(res.sel, items.length - 1);
  Object.assign(res, { key, items });
  showResults();
}

function currentView() {
  if (!$("#recorder").hidden) return "recorder";
  if (!$("#settings").hidden) return "settings";
  return state.skill || res.scope !== "all" || res.query || !state.order.length ? "results" : "jobs";
}

function syncView() {
  const view = currentView();
  resultsEl.hidden = view !== "results";
  jobsEl.hidden = view !== "jobs";
  input.disabled = $("#toggle-settings").disabled = view === "recorder";
  const scopes = [["/", "스킬"], ["@", "저장소"], [">", "명령"]].filter(([k]) => SCOPES[k]);
  const keys =
    view === "recorder" ? [["Esc", "녹화기 접기"]]
    : view === "settings"
      ? [["Esc", "설정 닫기"]]
      : view === "jobs"
        ? [...scopes, ["↑", "이전 요청"], ["Esc", "닫기 (작업은 계속됨)"]]
        : state.skill
          ? [["Enter", "실행"], ["Tab", "예시 넣기"], ["Backspace", "스킬 해제"]]
          : [["↑↓", "이동"], ["Enter", "실행"], ["Tab", "채우기"], ...scopes];
  $("#footer-keys").innerHTML = keys.map(([k, label]) => `<span><kbd>${esc(k)}</kbd> ${label}</span>`).join("");
  $("#clear-finished").hidden = view !== "jobs" || ![...state.jobs.values()].some((j) => !isActive(j));
}

function marked(name, idx) {
  const on = new Set(idx);
  return Array.from(name)
    .map((c, i) => (on.has(i) ? `<mark>${esc(c)}</mark>` : esc(c)))
    .join("");
}

function rowView(it) {
  switch (it.type) {
    case "ask":
      return { icon: ICON.ask, title: "Edwin에게 맡기기", sub: esc(it.text) };
    case "run":
      return { icon: ICON.run, title: `‘${esc(state.skill.title)}’에 요청`, sub: esc(it.text) };
    case "skill":
      return {
        icon: ICON[it.kind],
        title: marked(it.title, it.highlight),
        sub: esc(it.description),
        tag: it.kind === "guide" ? "가이드" : it.kind === "task" ? "기본" : "",
      };
    case "repo":
      return { icon: ICON.repo, title: marked(it.name, it.highlight), sub: esc(it.dir) };
    case "command":
    case "more":
      return { icon: ICON[it.type], title: esc(it.title), sub: esc(it.sub), tag: it.key ? `<kbd>${esc(it.key)}</kbd>` : "" };
    default:
      return { icon: ICON[it.type], title: esc(it.text) };
  }
}

function rowHtml(it, i) {
  const v = rowView(it);
  const selected = i === res.sel;
  return `
    ${it.head ? `<div class="r-head" role="presentation">${esc(it.head)}</div>` : ""}
    <div class="result${selected ? " selected" : ""}" role="option" id="result-${i}" data-i="${i}" aria-selected="${selected}">
      <span class="r-icon">${v.icon}</span>
      <span class="r-text"><strong>${v.title}</strong>${v.sub ? `<span class="r-sub">${v.sub}</span>` : ""}</span>
      ${v.tag ? `<span class="r-keys">${v.tag}</span>` : ""}
    </div>`;
}

function showResults() {
  renderAll();
  const errors = state.skillErrors;
  const showErrors = errors.length && (res.scope === "skills" || (res.scope === "all" && !res.query));
  resultsEl.classList.toggle("split", !!state.skill || res.scope !== "all" || !!res.query);
  const top = listEl.scrollTop;
  listEl.innerHTML =
    res.items.map(rowHtml).join("") +
    (!res.items.length && NO_MATCH[res.scope] ? `<p class="hint">${NO_MATCH[res.scope]}</p>` : "") +
    (res.note ? `<p class="hint error">${esc(res.note)}</p>` : "") +
    (res.indexing ? `<p class="hint">저장소를 찾는 중입니다…</p>` : "") +
    (showErrors
      ? `<details class="hint"><summary>확인이 필요한 스킬 ${errors.length}건</summary>${errors.map((e) => `<p>${esc(e)}</p>`).join("")}</details>`
      : "");
  listEl.scrollTop = top;
  select(res.sel);
}

function select(i) {
  const old = listEl.querySelector(".result.selected");
  old?.classList.remove("selected");
  old?.setAttribute("aria-selected", "false");
  res.sel = i;
  const el = listEl.querySelector(`.result[data-i="${i}"]`);
  el?.classList.add("selected");
  el?.setAttribute("aria-selected", "true");
  if (i <= 0) listEl.scrollTop = 0;
  else el?.scrollIntoView({ block: "nearest" });
  input.setAttribute("aria-activedescendant", el ? el.id : "");
  renderDetail();
}

// ---- detail pane: what the selected row is and what its keys do

const kbd = (k) => `<kbd>${k}</kbd>`;
const primaryButton = (label) => `<div class="d-actions"><button class="btn primary" data-do="primary">${label} ${kbd("Enter")}</button></div>`;

function skillDetail(s, mode) {
  const kind = s.kind === "guide" ? `가이드${s.steps ? ` · ${s.steps}단계` : ""}` : s.kind === "task" ? "기본 기능" : "스킬";
  const tags = [kind, s.kind !== "task" && s.category, s.site, SKILL_SOURCE[s.source], s.version && `v${s.version}`].filter(Boolean);
  const how =
    mode === "scoped"
      ? "요청을 입력하고 Enter를 누르면 해석을 거치지 않고 바로 실행합니다."
      : mode === "picked"
        ? "입력한 요청이 이 스킬의 규칙에 맞습니다."
        : s.kind === "guide"
          ? `${s.site === "Windows" ? "Windows 화면" : "실제 사이트"} 위에서 한 단계씩 안내합니다. Edwin이 대신 누르거나 입력하지 않습니다.`
          : "";
  const label = mode === "picked" ? "이 스킬로 실행" : s.kind === "guide" ? "가이드 시작" : s.kind === "task" ? "이 기능에 요청" : "이 스킬에 요청";
  // A guide runs without a request: its examples only show how to ask for it.
  const examples = s.examples
    .map((e) => (s.kind === "guide" ? `<li>${esc(e)}</li>` : `<li><button class="d-example" data-example="${esc(e)}">${esc(e)}</button></li>`))
    .join("");
  return `
    <h3>${esc(s.title)}</h3>
    <div class="d-tags">${tags.map((t) => `<span class="tag">${esc(t)}</span>`).join("")}</div>
    <p class="d-desc">${esc(s.description)}</p>
    ${how ? `<p class="hint">${how}</p>` : ""}
    ${examples && mode !== "scoped" ? `<h5>이렇게 요청해 보세요</h5><ul class="d-examples">${examples}</ul>` : ""}
    ${s.owner ? `<p class="hint">문의: ${esc(s.owner)}</p>` : ""}
    ${mode === "scoped" ? "" : primaryButton(label)}`;
}

function itemDetail(it) {
  switch (it.type) {
    case "skill":
      return skillDetail(it, it.picked ? "picked" : "");
    case "ask":
      return `
        <h3>Edwin에게 맡기기</h3>
        <p class="d-desc d-quote">${esc(it.text)}</p>
        <p class="hint">요청을 해석해 맞는 스킬이나 기본 기능을 골라 실행합니다. 조회는 바로 실행하고, 설치는 실행 전에 확인을 받습니다. 웹에서 보내기·제출 같은 변경은 설정에서 허용했을 때만 합니다.</p>
        ${primaryButton("실행")}`;
    case "repo":
      return `
        <h3>${esc(it.name)}</h3>
        <p class="d-desc d-path">${esc(it.path)}</p>
        ${it.webUrl ? `<p class="hint d-path">${esc(it.webUrl)}</p>` : ""}
        <div class="d-actions column">${REPO_ACTIONS.filter((a) => (!a.web || it.webUrl) && (a.with !== "setup" || enabled("setup")))
          .map((a) => `<button class="r-act" data-do="${a.with}"><span>${a.label}</span>${kbd(a.key)}</button>`)
          .join("")}</div>`;
    case "history":
      return `
        <h3>최근 요청</h3>
        <p class="d-desc d-quote">${esc(it.text)}</p>
        <div class="d-actions">
          <button class="btn primary" data-do="primary">다시 실행 ${kbd("Enter")}</button>
          <button class="btn" data-do="fill">입력창에 넣기 ${kbd("Tab")}</button>
        </div>`;
    default:
      return `<h3>${esc(it.title)}</h3><p class="d-desc">${esc(it.sub)}</p>${primaryButton(it.type === "more" ? "보기" : "실행")}`;
  }
}

function renderDetail() {
  const split = resultsEl.classList.contains("split");
  detailEl.hidden = !split;
  if (!split) return;
  const it = res.items[res.sel];
  detailEl.innerHTML = state.skill
    ? skillDetail(state.skill, "scoped")
    : it
      ? itemDetail(it)
      : `<p class="hint">${kbd("/")} 스킬 · ${enabled("repos") ? kbd("@") + " 저장소 · " : ""}${kbd("&gt;")} 명령으로 범위를 좁힐 수 있습니다.</p>`;
  detailEl.scrollTop = 0;
}

// ---- keys and actions

function fillInput(text) {
  state.historyPos = -1;
  input.value = text;
  input.focus();
  return search();
}

function enterSkill(skill, text = "") {
  state.skill = skill;
  chipEl.textContent = skill.title;
  chipEl.hidden = false;
  input.placeholder = skill.examples[0] || "요청을 입력하세요";
  return fillInput(text);
}

function exitSkill() {
  state.skill = null;
  chipEl.hidden = true;
  input.placeholder = PLACEHOLDER;
}

function resetInput() {
  exitSkill();
  return fillInput("");
}

/// Handle a key for the result list; true when it was used.
function resultKey(e) {
  const n = res.items.length;
  const k = e.key.toLowerCase();
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const down = e.key === "ArrowDown";
    // Above the first row of a list with nothing preselected is the box itself.
    const loose = res.scope === "all" ? !res.query : res.scope === "skill" && !res.query;
    if (!n || (!down && res.sel < 0)) return false;
    e.preventDefault();
    if (down) select(res.sel + 1 < n ? res.sel + 1 : 0);
    else select(res.sel > 0 ? res.sel - 1 : loose ? -1 : n - 1);
    return true;
  }
  const repo = res.items[res.sel]?.type === "repo";
  let how = null;
  if (e.key === "Enter") how = repo && e.ctrlKey ? "terminal" : repo && e.shiftKey ? "folder" : "primary";
  else if (e.key === "Tab" && !e.shiftKey) how = "fill";
  else if (repo && e.ctrlKey && e.shiftKey && k === "c") how = "copy";
  else if (repo && e.ctrlKey && !e.shiftKey && k === "g") how = "web";
  else if (repo && e.ctrlKey && !e.shiftKey && k === "b" && enabled("setup")) how = "setup";
  if (!how) return false;
  e.preventDefault();
  activate(how);
  return true;
}

async function activate(how = "primary", index = res.sel) {
  // Results may lag behind fast typing: act on what is in the box.
  if (res.key !== keyOf(parseInput())) {
    await search();
    index = res.sel;
  }
  const it = res.items[index];
  if (!it) return;
  const fill = how === "fill";
  switch (it.type) {
    case "ask":
      return fill ? undefined : submit(it.text);
    case "run":
      return fill ? undefined : submit(it.text, state.skill.name);
    case "history":
      return fill ? fillInput(it.text) : submit(it.text);
    case "example":
      return fillInput(it.text);
    case "more":
      return fillInput(it.fill);
    case "command":
      if (fill) return;
      await resetInput();
      return it.run();
    case "skill":
      if (it.picked && !fill) return submit(res.query, it.name, true);
      if (it.kind === "guide") return fill ? undefined : startGuide(it.name);
      // Keep a sentence typed before the skill was chosen as its request.
      return enterSkill(it, it.picked || (res.scope === "all" && /\s/.test(res.query)) ? res.query : "");
    case "repo":
      return fill ? undefined : openRepo(it, how);
  }
}

async function openRepo(it, how) {
  res.note = "";
  if (how === "copy") {
    try {
      await navigator.clipboard.writeText(it.path);
      toastOk("경로를 복사했습니다");
    } catch (e) {
      res.note = `복사하지 못했습니다: ${e}`;
      showResults();
    }
    return;
  }
  if (how === "setup") return submit(`이 PC에서 ${it.name}를 빌드할 수 있게 준비해줘.`);
  if (how === "web" && !it.webUrl) return;
  try {
    await invoke("launcher_open", { path: it.path, with: how === "primary" ? "editor" : how });
    resetInput();
  } catch (e) {
    res.note = String(e);
    showResults();
  }
}

let warmedAt = 0;
input.addEventListener("input", () => {
  state.historyPos = -1;
  search();
  // A sentence may be a web task: start the browser early.
  const scope = parseInput().scope;
  if (!enabled("browser")) return;
  if ((scope !== "all" && scope !== "skill") || !/\S\s+\S/.test(input.value) || Date.now() - warmedAt < 60000) return;
  warmedAt = Date.now();
  invoke("warm_browser").catch(() => {});
});

input.addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  if (e.key === "Backspace" && state.skill && !input.value) {
    e.preventDefault();
    resetInput();
    return;
  }
  // While stepping through earlier requests the arrows and Enter belong to the box.
  const recalling = state.historyPos >= 0;
  if (!resultsEl.hidden && !recalling && resultKey(e)) return;
  if (e.key === "Enter") {
    e.preventDefault();
    submit();
  } else if (e.key === "ArrowUp" && !state.skill && (!input.value.trim() || recalling)) {
    if (state.historyPos + 1 < state.history.length) {
      state.historyPos++;
      input.value = state.history[state.historyPos];
      e.preventDefault();
    }
  } else if (e.key === "ArrowDown" && recalling) {
    state.historyPos--;
    input.value = state.historyPos >= 0 ? state.history[state.historyPos] : "";
    e.preventDefault();
  }
});

// Keep focus in the box: a click selects a row, a second click runs it.
resultsEl.addEventListener("mousedown", (e) => e.target.closest("summary") || e.preventDefault());
listEl.addEventListener("click", (e) => {
  const row = e.target.closest(".result");
  if (!row) return;
  const i = Number(row.dataset.i);
  if (i === res.sel || !resultsEl.classList.contains("split")) return activate("primary", i);
  select(i);
});
detailEl.addEventListener("click", (e) => {
  const example = e.target.closest("[data-example]");
  if (example) {
    const it = state.skill || res.items[res.sel];
    return state.skill ? fillInput(example.dataset.example) : enterSkill(it, example.dataset.example);
  }
  const act = e.target.closest("[data-do]");
  if (act) activate(act.dataset.do);
});
chipEl.addEventListener("click", resetInput);

document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || e.isComposing) return;
  if (!$("#recorder").hidden) closeRecorder();
  else if (!$("#settings").hidden) showJobs();
  else if (state.skill) resetInput();
  else invoke("hide_window");
});

$("#clear-finished").addEventListener("click", async () => {
  await call("clear_finished");
});

// A second Enter while the first start is on its way starts nothing.
let startingGuide = false;
async function startGuide(id) {
  if (startingGuide) return;
  startingGuide = true;
  try {
    const jobId = await call("start_guide", { id });
    expand(jobId);
    exitSkill();
    input.value = "";
    showJobs();
  } finally {
    startingGuide = false;
  }
}

async function refreshSkills() {
  try {
    const v = await invoke("refresh_skills");
    state.skillsDir = v.dir;
    state.skillErrors = v.errors;
  } catch {}
  return search();
}

// The window is as tall as what it shows, up to MAX_HEIGHT.
const MAX_HEIGHT = 640;
let fitted = 0;
function fit() {
  const main = getComputedStyle($("#main"));
  const shown = [resultsEl, jobsEl, $("#settings"), $("#recorder")].find((el) => !el.hidden);
  const chrome = $("#employee-preview").offsetHeight + $("#update-notice").offsetHeight + $(".bar").offsetHeight + $(".footer").offsetHeight + parseFloat(main.paddingTop) + parseFloat(main.paddingBottom) + 2;
  const height = Math.min(MAX_HEIGHT, Math.ceil(chrome + (shown?.offsetHeight ?? 0)));
  if (height === fitted) return;
  fitted = height;
  invoke("fit_window", { height }).catch(() => {});
}
const fitObserver = new ResizeObserver(fit);
for (const el of [resultsEl, jobsEl, $("#settings"), $("#recorder"), $("#update-notice")]) fitObserver.observe(el);

// ---- settings -------------------------------------------------------------

function showJobs() {
  $("#settings").hidden = true;
  search();
  input.focus();
}

async function showSettings() {
  $("#settings").hidden = false;
  syncView();
  $("#settings-msg").textContent = "";
  const v = await call("get_settings");
  $("#hotkey").value = v.settings.hotkey;
  $("#hotkey-state").textContent = v.activeHotkey ? `사용 중: ${v.activeHotkey}` : "등록되지 않음";
  $("#hide-on-blur").checked = v.settings.hideOnBlur;
  $("#autostart").checked = v.autostart;
  $("#auto-update").checked = v.settings.autoUpdate;
  $("#scan-roots").value = v.settings.scanRoots.join("\n");
  $("#skill-dirs").value = v.settings.skillDirs.join("\n");
  $("#disabled-skills").value = v.settings.disabledSkills.join("\n");
  $("#gh-api").value = v.settings.githubApi;
  state.settings = v.settings;
  $("#use-llm").checked = v.settings.useLlm;
  $("#llm-url").value = v.settings.llm.baseUrl;
  fillModels([], v.settings.llm.model);
  $("#llm-key-header").value = v.settings.llm.apiKeyHeader;
  $("#llm-headers").value = v.settings.llm.headers;
  $("#llm-vision").checked = v.settings.llm.vision;
  $("#web-writes").checked = v.settings.webWrites;
  $("#llm-test-msg").textContent = "";
  const b = v.settings.browser || "auto";
  const preset = ["auto", "edge", "chrome"].includes(b);
  $("#browser-choice").value = preset ? b : "custom";
  $("#browser-path").value = preset ? "" : b;
  $("#browser-path").hidden = preset;
  $("#browser-state").textContent = v.browserPath
    ? `사용할 브라우저: ${v.browserPath}`
    : "브라우저를 찾지 못했습니다. Edge나 Chrome을 설치하거나 경로를 직접 지정하세요.";
  $("#browser-profile").textContent = v.browserProfile;
  renderKeyState(v);
  $("#version").textContent = `v${v.version}`;
  $("#footer-hotkey").textContent = v.activeHotkey ? `${v.activeHotkey} 열기` : "";
  if (enabled("github")) refreshGitHub();
  if (!lockedLLM()) loadModels();
}

function renderKeyState(v) {
  const binding = v.llmKeyBinding;
  $("#llm-key-state").textContent = v.llmKeyStored
    ? binding && !binding.sentToBase
      ? `API 키가 저장되어 있지만 ${binding.origin || "다른 주소"}에만 보냅니다. 지금 주소에 쓰려면 키를 다시 저장하세요.`
      : "API 키가 저장되어 있습니다."
    : v.llmKeyFromEnv
      ? "환경 변수 OPENAI_API_KEY를 사용합니다."
      : "저장된 API 키가 없습니다. 키가 필요 없는 서버(로컬 모델 등)면 비워 두세요.";
}

// ---- LLM model picker: the server's GET /models, or a name typed in.
const CUSTOM_MODEL = "__custom__";

function formLlm() {
  return {
    baseUrl: $("#llm-url").value.trim(),
    model: modelValue(),
    apiKeyHeader: $("#llm-key-header").value.trim() || "Authorization",
    headers: $("#llm-headers").value,
    vision: $("#llm-vision").checked,
  };
}

function modelValue() {
  const sel = $("#llm-model");
  return sel.value === CUSTOM_MODEL ? $("#llm-model-custom").value.trim() : sel.value;
}

function fillModels(models, current) {
  const sel = $("#llm-model");
  const names = current && !models.includes(current) ? [current, ...models] : models;
  sel.innerHTML =
    names.map((m) => `<option value="${esc(m)}">${esc(m)}</option>`).join("") +
    `<option value="${CUSTOM_MODEL}">직접 입력…</option>`;
  sel.value = current || names[0] || CUSTOM_MODEL;
  $("#llm-model-custom").value = sel.value === CUSTOM_MODEL ? current : "";
  syncModelInput();
}

function syncModelInput(focus = false) {
  const custom = $("#llm-model").value === CUSTOM_MODEL;
  $("#llm-model-custom").hidden = !custom;
  if (custom && focus) $("#llm-model-custom").focus();
}

let modelsRequest = 0;
async function loadModels() {
  if (lockedLLM()) return;
  const el = $("#llm-models-msg");
  const current = modelValue();
  const id = ++modelsRequest;
  el.className = "hint";
  el.textContent = "모델 목록을 가져오는 중…";
  try {
    const models = await invoke("llm_models", { llm: formLlm() });
    if (id !== modelsRequest) return;
    fillModels(models, current);
    el.textContent = models.length
      ? `서버에서 모델 ${models.length}개를 가져왔습니다.`
      : "서버가 알려 준 모델이 없습니다. 직접 입력하세요.";
  } catch (e) {
    if (id !== modelsRequest) return;
    el.textContent = `모델 목록을 가져오지 못했습니다: ${e} — 직접 입력할 수 있습니다.`;
    el.className = "hint error";
  }
}

$("#llm-model").addEventListener("change", () => syncModelInput(true));
$("#llm-models-refresh").addEventListener("click", loadModels);
for (const id of ["#llm-url", "#llm-key-header", "#llm-headers"]) {
  $(id).addEventListener("change", loadModels);
}

async function refreshGitHub() {
  const el = $("#gh-status");
  el.textContent = "확인 중…";
  el.className = "muted";
  try {
    const s = await invoke("github_status");
    if (s.connected) el.textContent = `연결됨: @${s.login} (${s.sourceLabel})`;
    else if (s.error) {
      el.textContent = `${s.sourceLabel}: ${s.error}`;
      el.className = "error";
    } else el.textContent = "연결되어 있지 않습니다.";
  } catch (e) {
    el.textContent = String(e);
    el.className = "error";
  }
}

$("#toggle-settings").addEventListener("click", () => ($("#settings").hidden ? showSettings() : showJobs()));
$("#settings-close").addEventListener("click", showJobs);
$("#settings-save").addEventListener("click", async () => {
  const settings = {
    // Keep fields this form doesn't show.
    ...state.settings,
    hotkey: $("#hotkey").value.trim() || "Ctrl+Alt+Space",
    hideOnBlur: $("#hide-on-blur").checked,
    autoUpdate: $("#auto-update").checked,
    scanRoots: $("#scan-roots").value.split("\n").map((s) => s.trim()).filter(Boolean),
    skillDirs: $("#skill-dirs").value.split("\n").map((s) => s.trim()).filter(Boolean),
    disabledSkills: $("#disabled-skills").value.split("\n").map((s) => s.trim()).filter(Boolean),
    githubApi: $("#gh-api").value.trim() || "https://api.github.com",
    useLlm: $("#use-llm").checked,
    llm: formLlm(),
    webWrites: $("#web-writes").checked,
    browser: $("#browser-choice").value === "custom" ? $("#browser-path").value.trim() || "auto" : $("#browser-choice").value,
  };
  try {
    const warning = await invoke("save_settings", { settings });
    state.autoUpdate = settings.autoUpdate;
    if (!state.preview) await invoke("set_autostart", { enabled: $("#autostart").checked });
    showSettings();
    refreshSkills();
    $("#settings-msg").textContent = warning ? `저장했습니다. ${warning}` : "저장했습니다";
  } catch (e) {
    $("#settings-msg").textContent = String(e);
  }
});
$("#gh-connect").addEventListener("click", async () => {
  const login = await call("github_connect", { token: $("#gh-token").value });
  $("#gh-token").value = "";
  $("#settings-msg").textContent = `@${login} 연결됨`;
  refreshGitHub();
});
$("#gh-disconnect").addEventListener("click", async () => {
  await call("github_disconnect");
  refreshGitHub();
});
$("#llm-key-save").addEventListener("click", async () => {
  const key = $("#llm-key").value.trim();
  if (!key) {
    $("#llm-key-state").textContent = "키를 입력하세요";
    $("#llm-key").focus();
    return;
  }
  await call("set_llm_key", { key, baseUrl: $("#llm-url").value.trim() });
  $("#llm-key").value = "";
  renderKeyState(await call("get_settings"));
});
$("#llm-key-clear").addEventListener("click", async () => {
  await call("set_llm_key", { key: null });
  renderKeyState(await call("get_settings"));
});
$("#llm-test").addEventListener("click", async () => {
  const el = $("#llm-test-msg");
  el.className = "hint";
  el.textContent = "저장한 설정으로 요청을 보내는 중… (설정을 바꿨다면 먼저 ‘설정 저장’)";
  try {
    el.textContent = await invoke("llm_test");
  } catch (e) {
    el.textContent = String(e);
    el.className = "hint error";
  }
});
$("#browser-choice").addEventListener("change", () => {
  $("#browser-path").hidden = $("#browser-choice").value !== "custom";
});
$("#open-browser").addEventListener("click", openBrowser);
$("#quit").addEventListener("click", () => invoke("quit"));
document.querySelector(".about").addEventListener("click", (e) => {
  const a = e.target.closest("[data-url]");
  if (a) {
    e.preventDefault();
    call("open_url", { url: a.dataset.url });
  }
});

// ---- events ---------------------------------------------------------------

const samePrompt = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
const isStale = (job, prev) => prev?.revision != null && job.revision != null && job.revision < prev.revision;

function upsert(job) {
  const isNew = !state.jobs.has(job.id);
  const prev = state.jobs.get(job.id);
  if (isStale(job, prev)) return;
  if (!samePrompt(prev?.prompt, job.prompt)) {
    delete state.approvals[job.id];
    delete state.repoChoice[job.id];
  }
  state.jobs.set(job.id, job);
  // Bring forward a job that just started waiting for the user.
  if (job.prompt && !prev?.prompt && state.expanded !== job.id) {
    state.expanded = job.id;
    state.jobs.set(job.id, job);
    if (!isNew) {
      for (const el of jobsEl.querySelectorAll(".job")) renderJob(el, state.jobs.get(el.dataset.id));
      return;
    }
  }
  if (isNew) {
    state.order.unshift(job.id);
    renderAll();
  } else {
    renderJobById(job.id);
  }
  if (!isActive(job)) {
    delete state.approvals[job.id];
    delete state.repoChoice[job.id];
  }
  syncView();
}

let reloading = null;
let reloadAgain = false;
function reload() {
  if (reloading) {
    reloadAgain = true;
    return reloading;
  }
  reloading = (async () => {
    do {
      reloadAgain = false;
      await doReload();
    } while (reloadAgain);
  })().finally(() => (reloading = null));
  return reloading;
}

async function doReload() {
  const snapshot = await invoke("list_jobs");
  const ids = new Set(snapshot.map((j) => j.id));
  const merged = snapshot.map((j) => {
    const cur = state.jobs.get(j.id);
    return isStale(j, cur) ? cur : j;
  });
  // Running jobs announced by an event after the snapshot was taken.
  const newer = state.order.map((id) => state.jobs.get(id)).filter((j) => j && !ids.has(j.id) && isActive(j));
  const jobs = [...newer, ...merged];
  state.jobs = new Map(jobs.map((j) => [j.id, j]));
  state.order = jobs.map((j) => j.id);
  if (state.expanded && !state.jobs.has(state.expanded)) state.expanded = null;
  // Open the job that needs the user, else the newest running one.
  const needy = jobs.find((j) => j.status === "needsInput" || j.status === "awaitingApproval") || jobs.find(isActive);
  if (needy && !state.expanded) state.expanded = needy.id;
  renderAll();
  for (const el of jobsEl.querySelectorAll(".job")) renderJob(el, state.jobs.get(el.dataset.id));
}

listen("job-updated", (e) => upsert(e.payload));
listen("jobs-cleared", reload);
listen("jobs-removed", (e) => {
  for (const id of e.payload) {
    state.jobs.delete(id);
    delete state.approvals[id];
    delete state.repoChoice[id];
  }
  state.order = state.order.filter((id) => state.jobs.has(id));
  if (state.expanded && !state.jobs.has(state.expanded)) state.expanded = null;
  renderAll();
});
listen("repos-indexed", () => (res.query || res.scope === "repos") && search());
listen("launcher-shown", async () => {
  if ($("#settings").hidden) {
    input.focus();
    input.select();
  }
  await reload();
  refreshSkills();
});

function configureEdition(edition) {
  state.edition = edition;
  if (!edition) return;
  if (!enabled("repos")) delete SCOPES["@"];
  PLACEHOLDER = edition.name + " · 할 일을 입력하거나 / 로 업무를 찾으세요";
  COMMANDS[0].sub = edition.name + " · 단축키와 앱 설정";
  COMMANDS[0].words = "settings 단축키 설정";
  const sections = {
    "scan-roots": enabled("repos"),
    "skill-dirs": false,
    "disabled-skills": false,
    "gh-api": enabled("github"),
    "browser-choice": enabled("browser"),
    "llm-url": !!edition.llm || !lockedLLM(),
  };
  for (const [id, visible] of Object.entries(sections)) {
    const field = $("#" + id).closest(".field");
    field.hidden = !visible;
    if (field.previousElementSibling?.matches("h3")) field.previousElementSibling.hidden = !visible;
  }
  $("#llm-url").readOnly = $("#llm-model").disabled = $("#llm-models-refresh").hidden = lockedLLM();
  $("#llm-vision").disabled = !edition.policy.allowScreenshots;
  $("#edition").hidden = false;
  $("#edition").textContent = [edition.name, edition.branding.organization, edition.branding.support].filter(Boolean).join(" · ");
}

(async () => {
  const v = await invoke("get_settings");
  configureEdition(v.edition);
  if (v.updatesEnabled) initUpdates(v.settings.autoUpdate);
  state.preview = v.preview;
  if (v.preview) {
    $("#employee-preview").hidden = false;
    $("#preview-name").textContent = v.edition.name;
    $("#preview-quit").onclick = () => invoke("quit");
    $("#hotkey").closest(".field").hidden = true;
    $("#autostart").closest(".field").hidden = true;
    $("#gh-token").closest(".field").querySelector(".hint").textContent =
      "체험 중 직접 연결한 토큰만 사용하며 종료하면 지워집니다.";
    $("#llm-headers").nextElementSibling.textContent =
      "체험 중에는 환경 변수를 불러오지 않습니다. API 키와 설정은 체험을 종료하면 지워집니다.";
    COMMANDS[0].sub = v.edition.name + " · 체험용 임시 설정";
  }
  input.placeholder = PLACEHOLDER;
  input.focus();
  await reload();
  refreshSkills();
  $("#footer-hotkey").textContent = v.activeHotkey ? `${v.activeHotkey} 열기` : "";
})();

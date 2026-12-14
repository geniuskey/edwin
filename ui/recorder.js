// Keep the unsaved draft in this window only, including while the launcher is hidden.
"use strict";

function showRecorder() {
  $("#settings").hidden = true;
  $("#recorder").hidden = false;
  syncView();
  $("#main").scrollTop = 0;
  if (!$("#rec-setup").hidden) $("#rec-url").focus();
  else if (!$("#rec-edit").hidden) $("#rec-name").focus();
}

function closeRecorder() {
  if (!$("#rec-active").hidden) return invoke("hide_window");
  $("#recorder").hidden = true;
  syncView();
  showJobs();
}

(() => {
  const list = $("#rec-steps");
  let start, savedId;
  const message = (text) => {
    $("#rec-msg").textContent = text;
    $("#rec-msg").hidden = !text;
    $("#main").scrollTop = 0;
  };
  const stage = (name, note = "") => {
    for (const id of ["setup", "active", "edit", "saved"]) $("#rec-" + id).hidden = name !== id;
    $("#rec-status").textContent = { setup: "웹", active: "브라우저에서 녹화", edit: "초안 편집", saved: "저장 완료" }[name];
    $("#rec-close").textContent = name === "active" || name === "edit" ? "접기" : "닫기";
    message(note);
  };
  const renumber = () => {
    const rows = [...list.children];
    rows.forEach((row, i) => {
      row.querySelector("strong").textContent = String(i + 1).padStart(2, "0");
      row.querySelector("[data-op=up]").disabled = !i;
      row.querySelector("[data-op=down]").disabled = i === rows.length - 1;
    });
    $("#rec-status").textContent = "초안 편집 · " + rows.length + "단계";
    $("#rec-add").disabled = rows.length >= 60;
    $("#rec-save").disabled = !rows.length;
    $("#rec-discard").textContent = "초안 버리기";
  };
  function add(step) {
    const row = document.createElement("div");
    row.className = "card";
    row.innerHTML = `
      <div class="row">
        <strong></strong>
        <input type="text" name="title" required maxlength="120" aria-label="단계 제목" placeholder="단계 제목" />
        <button type="button" class="btn small" data-op="up" aria-label="위로 이동">↑</button>
        <button type="button" class="btn small" data-op="down" aria-label="아래로 이동">↓</button>
        <button type="button" class="btn small danger" data-op="delete">삭제</button>
      </div>
      <textarea name="body" rows="2" maxlength="1500" required aria-label="안내 문구" placeholder="이 단계에서 할 일을 알려 주세요"></textarea>
      <details>
        <summary></summary>
        <label>강조할 대상 · CSS 선택자<input type="text" name="selector" maxlength="512" spellcheck="false" placeholder="비우면 설명만 표시" /></label>
        <label>단계가 시작된 경로<input type="text" name="path" maxlength="512" spellcheck="false" placeholder="비우면 수동 진행" /></label>
      </details>`;
    const summary = () => {
      row.querySelector("summary").textContent = (row.querySelector("[name=selector]").value || "강조 없음") +
        "  ·  " + (row.querySelector("[name=path]").value || "경로 없음");
    };
    for (const field of row.querySelectorAll("[name]")) field.value = step[field.name] || "";
    summary();
    row.addEventListener("input", summary);
    list.append(row);
    return row;
  }
  list.onclick = (e) => {
    const op = e.target.dataset.op;
    if (!op) return;
    const row = e.target.closest(".card");
    if (op === "delete") row.remove();
    if (op === "up") row.previousElementSibling.before(row);
    if (op === "down") row.nextElementSibling.after(row);
    renumber();
    if (op !== "delete") row.scrollIntoView({ block: "nearest" });
  };
  $("#rec-add").onclick = () => {
    const row = add({});
    renumber();
    row.querySelector("input").focus();
    row.scrollIntoView({ block: "center" });
  };
  function reset() {
    list.replaceChildren();
    $("#rec-name").value = "";
    stage("setup");
    $("#rec-url").focus();
  }
  $("#rec-close").onclick = closeRecorder;
  $("#rec-new").onclick = reset;
  $("#rec-discard").onclick = (e) => {
    if (e.target.textContent === "정말 버리기") reset();
    else e.target.textContent = "정말 버리기";
  };
  $("#rec-edit").oninput = () => { $("#rec-discard").textContent = "초안 버리기"; };
  $("#rec-setup").onsubmit = async (e) => {
    e.preventDefault();
    stage("active");
    try {
      const draft = await invoke("record_guide", { start: $("#rec-url").value });
      if (!draft.steps.length) return stage("setup", "기록된 단계가 없습니다. 녹화 표시가 뜬 뒤 버튼을 누르거나 입력해 보세요.");
      start = draft.start;
      $("#rec-origin").textContent = "시작 주소 · " + start;
      stage("edit", draft.notice);
      list.replaceChildren();
      draft.steps.forEach(add);
      renumber();
      $("#rec-name").focus();
    } catch (err) {
      stage("setup", String(err));
    }
  };
  $("#rec-stop").onclick = () => call("stop_recording");
  $("#rec-edit").onsubmit = async (e) => {
    e.preventDefault();
    if ($("#rec-save").disabled) return;
    const steps = [];
    for (const row of list.children) {
      const step = Object.fromEntries([...row.querySelectorAll("[name]")].map((el) => [el.name, el.value.trim()]));
      try {
        if (step.selector) document.createDocumentFragment().querySelector(step.selector);
      } catch {
        row.querySelector("details").open = true;
        message((steps.length + 1) + "번째 단계의 CSS 선택자가 올바르지 않습니다.");
        row.querySelector("[name=selector]").focus();
        return;
      }
      steps.push(step);
    }
    const title = $("#rec-name").value.trim();
    $("#rec-save").disabled = true;
    try {
      savedId = await invoke("save_recording", { title, start, steps });
      await refreshSkills();
      $("#rec-title").textContent = title + " · " + steps.length + "단계";
      list.replaceChildren();
      stage("saved");
    } catch (err) {
      message(String(err));
    } finally {
      $("#rec-save").disabled = false;
    }
  };
  $("#rec-play").onclick = () => {
    closeRecorder();
    startGuide(savedId);
  };
  $("#rec-folder").onclick = () => call("open_path", { path: state.skillsDir + "/" + savedId });
  stage("setup");
})();

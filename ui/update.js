"use strict";

// Initialized only for public Windows x64 release builds.
function initUpdates(autoUpdate) {
  state.autoUpdate = autoUpdate;
  $("#updates").hidden = false;
  const checkButton = $("#update-check");
  const installButton = $("#update-install");
  const notice = $("#update-notice");
  const now = $("#update-now");
  const later = $("#update-later");
  let version = null, dismissed = null, busy = false, installing = false;

  function render(message) {
    $("#update-status").textContent = message;
    $("#update-text").textContent = message;
    notice.hidden = !version || (dismissed === version && !installing);
    installButton.hidden = !version;
    now.hidden = later.hidden = installing;
    now.disabled = installButton.disabled = checkButton.disabled = busy;
  }

  async function check(automatic) {
    if (busy || (automatic && !state.autoUpdate)) return;
    busy = true;
    render("새 버전을 확인하고 있습니다…");
    let message;
    try {
      version = await invoke("check_update");
      if (!automatic) dismissed = null;
      message = version ? `Edwin v${version} 업데이트가 있습니다.` : "최신 버전입니다.";
    } catch (err) {
      message = String(err);
      if (!automatic) version = null;
    } finally {
      busy = false;
      render(message);
    }
  }

  async function install() {
    if (busy || !version) return;
    if (!$("#rec-edit").hidden || !$("#rec-active").hidden) {
      toast("가이드 녹화를 끝내고 초안을 저장하거나 버린 뒤 다시 시도하세요.");
      return;
    }
    busy = installing = true;
    dismissed = null;
    render(`Edwin v${version} 다운로드 중…`);
    try {
      await invoke("install_update", { version });
    } catch (err) {
      busy = installing = false;
      render(String(err));
    }
  }

  listen("update-progress", ({ payload }) => {
    if (installing) render(payload === 100 ? "설치 파일 서명 확인 중…" : `Edwin v${version} 다운로드 중 · ${payload}%`);
  });
  checkButton.onclick = () => check(false);
  now.onclick = installButton.onclick = install;
  later.onclick = () => {
    dismissed = version;
    notice.hidden = true;
  };
  setTimeout(() => check(true), 8000);
  setInterval(() => check(true), 12 * 60 * 60 * 1000);
}

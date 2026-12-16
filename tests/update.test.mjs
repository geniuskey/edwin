import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function launcher(autoUpdate = true) {
  const elements = new Map();
  const $ = id => {
    if (!elements.has(id)) elements.set(id, { hidden: true });
    return elements.get(id);
  };
  const calls = [];
  const app = {
    $, state: {}, calls,
    setTimeout(fn, ms) { assert.equal(ms, 8000); app.startup = fn; },
    setInterval(fn, ms) { assert.equal(ms, 43200000); app.periodic = fn; },
    listen(event, fn) { assert.equal(event, "update-progress"); app.progress = fn; },
    toast(message) { app.warning = message; },
    async invoke(command, args) {
      calls.push([command, args?.version]);
      if (command === "check_update") return "0.2.0";
      app.progress({ payload: 50 });
      assert.match($("#update-text").textContent, /50%/);
      throw Error("서명 오류");
    },
  };
  vm.runInNewContext(readFileSync(new URL("../ui/update.js", import.meta.url), "utf8"), app);
  app.initUpdates(autoUpdate);
  return app;
}

test("automatic checks respect the preference and never install without a click", async () => {
  const app = launcher(false);
  await app.startup();
  await app.periodic();
  assert.equal(app.calls.length, 0);
  app.state.autoUpdate = true;
  await app.periodic();
  assert.deepEqual(app.calls, [["check_update", undefined]]);
  assert.equal(app.$("#update-notice").hidden, false);
  app.$("#update-later").onclick();
  await app.periodic();
  assert.equal(app.$("#update-notice").hidden, true);
  await app.$("#update-check").onclick();
  assert.equal(app.$("#update-notice").hidden, false);
});

test("protect unsaved recordings, display progress and allow retry after failure", async () => {
  const app = launcher();
  await app.startup();
  const { $ } = app;
  $("#rec-edit").hidden = false;
  await $("#update-now").onclick();
  assert.match(app.warning, /초안/);
  assert.equal(app.calls.length, 1);
  $("#rec-edit").hidden = true;
  await $("#update-install").onclick();
  assert.deepEqual(app.calls[1], ["install_update", "0.2.0"]);
  assert.match($("#update-status").textContent, /서명 오류/);
  assert.equal($("#update-check").disabled, false);
});

test("a failed background check stays quiet and manual checks can recover", async () => {
  const app = launcher();
  app.invoke = async () => { throw Error("offline"); };
  await app.startup();
  assert.equal(app.$("#update-notice").hidden, true);
  assert.match(app.$("#update-status").textContent, /offline/);
  app.invoke = async () => null;
  await app.$("#update-check").onclick();
  assert.match(app.$("#update-status").textContent, /최신/);
  assert.equal(app.$("#update-install").hidden, true);
});

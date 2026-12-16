// The publication step and the installed app must agree on the version,
// update key, and URL even when a release is built from a warm cache.
import assert from "node:assert/strict";
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const text = path => readFileSync(path, "utf8");
const config = JSON.parse(text("src-tauri/tauri.conf.json"));
const { version } = config;
assert.match(version, /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/);
assert.equal(JSON.parse(text("package.json")).version, version);
assert.equal(text("Cargo.toml").match(/^version = "([^"]+)"/m)?.[1], version);
assert.equal(text("Cargo.lock").match(/name = "edwin"\r?\nversion = "([^"]+)"/)?.[1], version);

const root = "https://github.com/geniuskey/edwin/releases";
const updater = config.plugins.updater;
assert.deepEqual(updater.endpoints, [root + "/latest/download/latest.json"]);
assert.equal(updater.requireSignedVersion, true);

const asset = "Edwin_x64-setup.exe";
const dir = process.argv[3] ?? "packages";
const file = dir + "/" + asset;
const decode = value => Buffer.from(value, "base64");

// Tauri CLI emits a minisign signature. Check both Ed25519 signatures with
// the public key embedded in Edwin before publishing a new version.
function manifest() {
  const encoded = text(file + ".sig").trim();
  const key = decode(decode(updater.pubkey).toString().split("\n")[1]);
  const [, sig, comment, global] = decode(encoded).toString().split(/\r?\n/);
  const packet = decode(sig);
  assert.equal(key.length, 42);
  assert.equal(packet.length, 74);
  assert.deepEqual(packet.subarray(2, 10), key.subarray(2, 10), "Unknown update signing key");
  const publicKey = createPublicKey({
    key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), key.subarray(10)]),
    format: "der", type: "spki",
  });
  const installer = readFileSync(file);
  const algorithm = packet.toString("ascii", 0, 2);
  assert.ok(algorithm === "ED" || algorithm === "Ed");
  const data = algorithm === "ED" ? createHash("blake2b512").update(installer).digest() : installer;
  const signature = packet.subarray(10);
  assert.ok(verify(null, data, publicKey, signature), "Invalid installer signature");
  assert.match(comment, /^trusted comment: /);
  const trusted = comment.slice("trusted comment: ".length);
  assert.ok(verify(null, Buffer.concat([signature, Buffer.from(trusted)]), publicKey, decode(global)));
  assert.equal(trusted.split("\t").find(s => s.startsWith("version:")), "version:" + version);
  return {
    version,
    platforms: { "windows-x86_64": { url: root + "/download/v" + version + "/" + asset, signature: encoded } },
  };
}

switch (process.argv[2]) {
  case "version": console.log(version); break;
  case "manifest": writeFileSync(dir + "/latest.json", JSON.stringify(manifest(), null, 2) + "\n"); break;
  case "verify": assert.deepEqual(JSON.parse(text(dir + "/latest.json")), manifest()); break;
  default: throw Error("Expected version, manifest or verify");
}

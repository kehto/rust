// Rebuild the separately pinned FLOW expressions from a clean napplet/web
// checkout. Cargo embeds the checked-in bytes without a network or Node step.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const cwd = resolve(process.argv[2]);
const asset = name => new URL("./vendor/" + name, import.meta.url);
const lock = JSON.parse(readFileSync(asset("flow.lock.json"), "utf8"));
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd, encoding: "utf8" });
assert.equal(head.trim(), lock.commit, "Build the pinned napplet/web revision first");
for (const [file, digest] of Object.entries(lock.source)) {
  assert.equal(sha256(readFileSync(resolve(cwd, file))), digest, file);
}
const render = target => execFileSync(process.execPath, ["scripts/render-flow.mjs", target], { cwd });
const files = [
  ["LICENSE.napplet", readFileSync(resolve(cwd, "LICENSE"))],
  ["flow.js", render("binding")],
  ["flow-payload.js", render("payload")],
];
for (const [name, bytes] of files) {
  assert.equal(sha256(bytes), lock.assets[name], "Review " + name + " before changing the lock");
  assert.doesNotMatch(bytes.toString(), /<\/script/i);
  if (process.argv.includes("--check")) assert.deepEqual(readFileSync(asset(name)), bytes);
  else writeFileSync(asset(name), bytes);
}

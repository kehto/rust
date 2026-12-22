// Maintainer tool only. Cargo builds use the checked-in, offline template.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { strict as assert } from "node:assert";

const revision = "cce65053597a0145130761c2a3689e3a4649d55d";
const digest = "6126c592b20d5af395a0c33b90d6cb5e00a4676c8002a624d42cd272a99d1609";
const checkout = resolve(process.argv[2]);
const output = new URL("./vendor/prelude.html", import.meta.url);

const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: checkout, encoding: "utf8" });
assert.equal(head.trim(), revision, "Build the pinned kehto/web revision first");
const web = await import(pathToFileURL(resolve(checkout, "packages/shell/dist/index.js")));
let source = web.renderNappletNamespacePrelude({
  domains: ["__KEHTO_DOMAINS__"],
  experimental: { nestedContextLock: true, resourceHintLock: true },
});
assert.equal(createHash("sha256").update(source).digest("hex"), digest, "Review changes to the bootstrap");

function replace(before, after) {
  const offset = source.indexOf(before);
  assert(offset >= 0 && offset === source.lastIndexOf(before), "Ambiguous bootstrap patch");
  source = source.replace(before, () => after);
}

function splice(start, end, text) {
  const from = source.indexOf(start);
  const to = source.indexOf(end, from);
  assert(from >= 0 && to > from);
  replace(source.slice(from, to), text);
}

// Only tracked NAP bindings are projected. Host utilities stay in Rust.
splice("  function makeLlm()", "  const intentDelivery =", "");
replace('      case "llm":\n        return makeLlm();\n', "");

// Keep the binding self-contained. Never interpolate caller-supplied JS.
splice("  const channel = new target.MessageChannel();", "  function request(",
  readFileSync(new URL("./port.js", import.meta.url), "utf8"));

// Operation names and correlation IDs belong to the binding. Callers may
// supply optional fields, but cannot reinterpret a request as another NAP.
replace("const requestId = message.id ?? id();", "const requestId = id();");
replace('{ type: "notify.send", ...notification }', '{ ...notification, type: "notify.send" }');
replace('{ type: "notify.channel.register", ...channel2 }',
  '{ ...channel2, type: "notify.channel.register" }');
replace('{ type: "config.openSettings", ...options && typeof options === "object" ? options : {} }',
  '{ ...options && typeof options === "object" ? options : {}, type: "config.openSettings" }');
assert.equal(source.match(/\{ type, \.\.\.payload \}/g)?.length, 6);
source = source.replaceAll("{ type, ...payload }", "{ ...payload, type }");

// Each subscription owns one registration even for a repeated callback.
replace("state.handlers.add(callback);",
  "const registration = event => callback(event);\n        state.handlers.add(registration);");
replace("current.handlers.delete(callback);", "current.handlers.delete(registration);");
replace("Migrate to window.napplet.intent.onDelivery.", "Migrate to window.napplet.intent.onDelivery. Warned once per iframe.");
assert.equal(source.match(/<\/script/gi)?.length, 1);
assert.equal(source.match(/__KEHTO_DOMAINS__/g)?.length, 1);
assert.equal(source.match(/\{"intentOverInc":true\}/g)?.length, 1);
if (process.argv.includes("--check")) {
  assert.equal(readFileSync(output, "utf8"), source);
} else {
  writeFileSync(output, source);
}

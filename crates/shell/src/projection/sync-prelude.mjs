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

// The separately pinned FLOW expression only ships to granted documents.
replace("function nappletNamespacePrelude(domains, ", "function nappletNamespacePrelude(domains, makeFlow, ");
replace('})(["__KEHTO_DOMAINS__"], ', '})(["__KEHTO_DOMAINS__"], /*__KEHTO_FLOW__*/null, ');

// Keep the binding self-contained. Never interpolate caller-supplied JS.
splice("  const channel = new target.MessageChannel();", "  function request(",
  readFileSync(new URL("./port.js", import.meta.url), "utf8"));

// Operation names and correlation IDs belong to the binding. Callers may
// supply optional fields, but cannot reinterpret a request as another NAP.
// Track every changed executable line in the finished script, independent
// of upstream line shifts. The port adapter has its own coverage target.
const mark = "__KEHTO_LOCAL_EDIT__";
assert(!source.includes(mark));
function patch(before, after, count = 1) {
  assert.equal(source.split(before).length - 1, count, "Unexpected number of binding edits");
  source = source.replaceAll(before, () => mark + after.replaceAll("\n", "\n" + mark));
}
patch('return domain === "media" ||', 'return domain === "flow" || domain === "media" ||');
patch('if (domain === "shell") return shell;', 'if (domain === "shell") return shell;\n    if (domain === "flow") return flow.api;');
patch("const requestId = message.id ?? id();", "const requestId = id();");
patch('{ type: "notify.send", ...notification }', '{ ...notification, type: "notify.send" }');
patch('{ type: "notify.channel.register", ...channel2 }',
  '{ ...channel2, type: "notify.channel.register" }');
patch('{ type: "config.openSettings", ...options && typeof options === "object" ? options : {} }',
  '{ ...options && typeof options === "object" ? options : {}, type: "config.openSettings" }');
patch("{ type, ...payload }", "{ ...payload, type }", 6);

// Each subscription owns one registration even for a repeated callback.
patch("state.handlers.add(callback);",
  "const registration = event => callback(event);\n        state.handlers.add(registration);");
patch("current.handlers.delete(callback);", "current.handlers.delete(registration);");
patch("Migrate to window.napplet.intent.onDelivery.", "Migrate to window.napplet.intent.onDelivery. Warned once per iframe.");
const lines = [];
source = source.split("\n").map((line, index) => {
  if (line.includes(mark)) lines.push(index + 1);
  return line.replaceAll(mark, "");
}).join("\n");
assert.equal(source.match(/<\/script/gi)?.length, 1);
assert.equal(source.match(/__KEHTO_DOMAINS__/g)?.length, 1);
assert.equal(source.match(/\{"intentOverInc":true\}/g)?.length, 1);
const sha256 = createHash("sha256").update(source).digest("hex");
const metadata = new URL("./vendor/patch-lines.json", import.meta.url);
for (const [file, text] of [[output, source], [metadata, JSON.stringify({ sha256, lines }, null, 2) + "\n"]]) {
  if (process.argv.includes("--check")) {
    assert.equal(readFileSync(file, "utf8"), text);
  } else {
    writeFileSync(file, text);
  }
}

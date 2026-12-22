// Regenerate signed fixtures and web expectations from the pinned checkout.
// A re-run reuses existing signatures after NIP-01 verification, since Schnorr
// signatures from nostr-tools can use fresh auxiliary randomness.
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { compileFunction } from "node:vm";

const revision = "cce65053597a0145130761c2a3689e3a4649d55d";
const checkout = resolve(process.argv[2]);
const output = new URL("./projection-vectors.json", import.meta.url);
assert.equal(execFileSync("git", ["rev-parse", "HEAD"], { cwd: checkout, encoding: "utf8" }).trim(), revision);
const web = await import(pathToFileURL(resolve(checkout, "packages/shell/dist/index.js")));
const require = createRequire(resolve(checkout, "packages/shell/package.json"));
const { finalizeEvent, getEventHash, verifyEvent } = require("nostr-tools/pure");
const existing = existsSync(output) ? JSON.parse(readFileSync(output, "utf8")) : {};
const nip = await import(pathToFileURL(resolve(checkout, "packages/nip/dist/index.js")));

// Inspect the exported operations, including nested groups such as
// inc.channel and cvm.registry. The service-only LLM extension is omitted.
function referenceBindings() {
  const domains = [
    "ble", "common", "config", "count", "cvm", "dm", "fs", "gamepad", "identity",
    "inc", "intent", "keys", "link", "lists", "media", "notify", "outbox", "relay",
    "resource", "serial", "shell", "storage", "theme", "upload", "webrtc",
  ];
  const html = web.renderNappletNamespacePrelude({
    domains,
    experimental: { nestedContextLock: true, resourceHintLock: true },
  });
  const script = html.slice(html.indexOf(">") + 1, html.lastIndexOf("</script>"));
  const window = {
    MessageChannel, crypto,
    parent: { postMessage: (_, __, ports) => ports[0].close() },
    document: { implementation: { createHTMLDocument: () => ({}) } },
  };
  compileFunction(script, ["window"])(window);
  const shape = object => Object.fromEntries(Object.entries(object).map(([name, value]) => {
    if (typeof value === "function") return [name, value.length];
    if (Array.isArray(value)) return [name, "array"];
    if (value === null || typeof value !== "object") return [name, typeof value];
    return [name, shape(value)];
  }));
  return shape(window.napplet);
}

function sign(html, legacy = false) {
  const hash = createHash("sha256").update(html).digest("hex");
  const existingEvent = legacy ? existing.legacy : existing.documents?.find(d => d.html === html)?.event;
  const tags = legacy
    ? [["d", "legacy"], ["path", "/index.html", hash],
      ["x", nip.computeAggregateHash([{ path: "/index.html", sha256: hash }]), "aggregate"]]
    : [["x", hash], ["d", "projection"], ["O", "theme"]];
  const unsigned = { kind: 35129, created_at: 1700000000, content: "Projection fixture", tags };
  if (existingEvent && verifyEvent(existingEvent)
    && getEventHash({ ...unsigned, pubkey: existingEvent.pubkey }) === existingEvent.id) {
    return existingEvent;
  }
  return finalizeEvent(unsigned, new Uint8Array(32).fill(17));
}

function documentVector(html) {
  const event = sign(html);
  if (web.nappletMarkupHasFrame(html)) return { html, event, error: "frame" };
  if (web.nappletMarkupHasResourceHint(html)) return { html, event, error: "hint" };
  const rendered = web.prepareNappletSrcdoc(html, { domains: ["theme"] });
  const start = rendered.indexOf("<script data-kehto-nip5d-injection>");
  const end = rendered.indexOf("</script>", start);
  assert(start >= 0 && end > start);
  // Compare the entire rendered document outside the independently checked
  // namespace template, including the CSP, byte order and trusted wrapper.
  return {
    html, event, cspOnly: web.injectNappletCsp(html),
    expected: rendered.slice(0, start) + rendered.slice(end + 9),
  };
}

const documents = [
  "<!doctype html><html><head><title>napplet</title></head><body></body></html>",
  " \n<!DOCTYPE\tHTML > <HTML>\t<HEAD><meta charset=utf-8></HEAD></HTML>",
  "<html><body>napplet</body></html>",
  "<script>window.authored = true</script><head></head>",
  "<!-- <head> decoy --><script>window.authored = true</script>",
  "<!--><script>window.authored = true</script><!-- <head> -->",
  '<html lang="en"><head data-name=">fake"><title>napplet</title></head>',
  "<template><head></head></template><script>window.authored = true</script>",
  '<script>const decoy = "<head>"</script>',
  "<head><style>body{color: red}</style></head>",
  "<!doctypehtml><main>🍎</main>",
  "<!doctype html PUBLIC 'quirks'><main>app</main>",
  "<!doctype name><main>app</main>",
  "<!doctype html>🔥",
  '<template><iframe srcdoc="nested"></iframe></template>',
  '<LINK rel="icon preconnect" href="https://example.test/">',
  '<link rel="pre&#99;onnect" href="https://example.test/">',
].map(documentVector);

const policies = [
  {},
  { connectOrigins: ["https://B.example:443/", "wss://relay.example", "https://b.example"] },
  { connectOrigins: ["https://b.example", "wss://relay.example"], directives: { "connect-src": ["https://b.example/"] } },
  { connectOrigins: ["https://b.example"], directives: { "connect-src": ["'none'"] } },
  { directives: { "img-src": ["https://images.example/a?x=1&y=2"], "media-src": ["blob:"], "script-src": ["'unsafe-inline'"], "script-src-attr": ["'none'"] } },
  { directives: { "default-src": ["https:"], "style-src": ["'sha256-YWJj'"] } },
].map(options => ({ options, csp: web.buildNappletCsp(options), meta: web.renderNappletCspMeta(options) }));

const sources = [
  ...["connect-src", "script-src", "style-src", "img-src", "font-src", "worker-src", "media-src"]
    .map(directive => ({ directive, origin: "https://" + directive + ".example.test" })),
  { directive: "img-src", origin: "https://IMG-SRC.example.test:443/" },
  { directive: "connect-src", origin: "wss://relay.example.test" },
];
// The approved-document renderer is internal to the web admission flow.
// Exercise the real session registry and approval coordinator to obtain it.
async function approvedPolicy(remoteSources, baseOrigin) {
  const { event, html } = documents[0];
  const artifactHash = event.tags[0][1];
  const { runtime } = web.createShellBridge({
    services: {},
    permissions: {
      now: () => 0,
      prompt: async () => ({ effect: "allow", lifetime: "session" }),
      createCancellation: () => new AbortController(),
      schedule(callback, delay) {
        const handle = setTimeout(callback, delay);
        return () => clearTimeout(handle);
      },
    },
  });
  let retired = false;
  const result = await web.admitBrowserDocument({
    hostDocument: { querySelectorAll: () => [{ content: web.NAPPLET_FRAME_POLICY }] },
    runtime,
    entry: {
      pubkey: "", windowId: "frame", origin: "null", type: "nip5d",
      dTag: "projection", aggregateHash: artifactHash, registeredAt: 0,
      instanceId: "frame-1", provenance: "nip-5d",
      permissionPrincipal: {
        kind: "verified", manifestKey: "nip5d:35129:" + event.pubkey + ":projection", artifactHash,
      },
    },
    verifiedHtml: html,
    available: ["theme"], required: [], optional: ["theme"],
    remoteSources, baseOrigin,
    isCurrentSource: () => true,
    commit(srcdoc) { assert(srcdoc.includes("data-kehto-nip5d-injection")); },
    onRetire() { retired = true; },
  });
  assert.equal(result.status, "committed");
  result.retire();
  assert(retired);
  return result.csp;
}

const json = JSON.stringify({
  revision, documents, policies, sources, legacy: sign(documents[0].html, true),
  requirements: web.classifyBrowserRemoteSources(sources).requirements,
  hostMeta: web.renderNappletFramePolicyMeta(),
  hostBase: web.renderNappletHostBase(),
  referrerMeta: web.renderNappletReferrerPolicyMeta(),
  bindings: referenceBindings(),
  admitted: {
    isolated: await approvedPolicy([]),
    direct: await approvedPolicy(sources),
    development: await approvedPolicy(sources, "https://script-src.example.test"),
  },
}, null, 2) + "\n";
if (process.argv.includes("--check")) {
  assert.equal(readFileSync(output, "utf8"), json);
} else {
  writeFileSync(output, json);
}

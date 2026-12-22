// Maintainer build only. A packaged shell serves the generated module offline.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const revision = "cce65053597a0145130761c2a3689e3a4649d55d";
const root = resolve(process.argv[2]);
const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" });
assert.equal(head.trim(), revision, "Use the pinned Kehto Web checkout");
const shell = await import(pathToFileURL(resolve(root, "packages/shell/dist/index.js")));
const runtime = await import(pathToFileURL(resolve(root, "packages/runtime/dist/index.js")));
const require = createRequire(resolve(root, "packages/shell/package.json"));
const esbuild = createRequire(require.resolve("tsup"))("esbuild");
assert.equal(esbuild.version, "0.27.7");
assert.equal(shell.DEFAULT_PROMPT_OPEN_ORIGINS, 5);
assert.equal(runtime.DEFAULT_RULE_GRANT_PREFIX, "rule:");

// Keep only the pure rules editor helpers. No web runtime, storage or bridge
// is instantiated by the optional browser UI.
const build = await esbuild.build({
  absWorkingDir: root, bundle: true, format: "esm", platform: "browser",
  charset: "utf8", target: "es2022", write: false,
  stdin: {
    contents: 'export * from "./packages/shell/src/browser-approval-ui.ts";',
    resolveDir: root,
  },
  plugins: [{
    name: "kehto-ui-only",
    setup(context) {
      context.onResolve({ filter: /^@kehto\/runtime$/ }, () => ({
        namespace: "binding", path: "rules",
      }));
      context.onLoad({ filter: /^rules$/, namespace: "binding" }, () => ({
        resolveDir: root,
        contents: 'export { permissionRuleSubject, resolvePermissionRule, setPermissionRule } ' +
          'from "./packages/firewall/src/permission-rules.ts";' +
          'export const DEFAULT_RULE_GRANT_PREFIX = ' + JSON.stringify(runtime.DEFAULT_RULE_GRANT_PREFIX) + ';',
      }));
    },
  }],
});
let script = build.outputFiles[0].text;
const digest = createHash("sha256").update(script).digest("hex");
assert.equal(digest, "7b90d2ead7d2ec6fb59a6e16dea82e6ad71155ec5ba444d2a40f75da8c87bd8f");

// Keep the raw web API available. A native prompt answer also carries a request
// ID and the user's rule choice so Rust can bind both to its original ticket.
const hooks = new Map([
  ["await presenter.prompt(request);", "return options[nativeUi].reply(request, answer, asRule, userGesture);"],
  ["function revoke(grants) {", 'return options[nativeUi].submit("revoke", { ids: grants.map(grant => grant.id) });'],
  ["function resetStaleRuleGrants() {", "return;"],
  ['clear.addEventListener("click", () => {', 'return options[nativeUi].submit("clear");'],
  ['retry.addEventListener("click", () => {', 'return options[nativeUi].submit("retry");'],
  ["options.mount.append(root);", "options[nativeUi].bind(root, status);"],
]);
for (const [needle, code] of hooks) {
  script = script.replace(needle, "$&\n    if (options[nativeUi]) " + code);
}
script = script.replace("options.onAnswer?.(answer,", "options.onAnswer?.(Object.freeze({ ...answer }),");
script = script.replace("const target = offersRule() ?", "const target = offersRule() && request[nativeUi] !== false ?");
script = script.replace("grantList.render(permissions.grants);", "warnRuleGrants(root, permissions.grants);\n    $&");
// With editing disabled, use the presenter's own no-rules default.
script = script.replace("() => !!options.rules, options.openOriginLimit", "options.rules ? () => true : undefined, options.openOriginLimit");
const split = script.indexOf("// packages/shell/src/browser-approval-dom.ts");
assert.ok(split > 0);
const rules = "// Adapted from kehto/web " + revision + " (MIT, see vendor/LICENSE)\n" + script.slice(0, split).trimEnd() + "\n";
const styles = shell.BROWSER_APPROVAL_UI_STYLES;
const ui = script.slice(split) + "export const BROWSER_APPROVAL_UI_STYLES = " + JSON.stringify(styles) + ";\n";
const combined = rules + "\n" + ui;
const lines = combined.split("\n").flatMap((line, i) =>
  /\[nativeUi\]|options\.onAnswer\?\.\(Object\.freeze|warnRuleGrants\(|options\.rules \? \(\) => true/.test(line) ? [i + 1] : [],
);
assert.equal(lines.length, hooks.size + 4);
const sha256 = createHash("sha256").update(combined).digest("hex");
const adapter = readFileSync(new URL("adapter.js", import.meta.url), "utf8");
const moduleBytes = Buffer.from(combined + "\n" + adapter).toString("base64");
const packaged = await import("data:text/javascript;base64," + moduleBytes);
assert.equal(packaged.BROWSER_APPROVAL_UI_STYLES, styles);
assert.equal(packaged.DEFAULT_PROMPT_OPEN_ORIGINS, shell.DEFAULT_PROMPT_OPEN_ORIGINS);
assert.equal(typeof packaged.createBrowserApprovalUi, "function");
assert.equal(typeof packaged.connectBrowserApprovalUi, "function");
for (const [file, text] of Object.entries({
  "rules.js": rules,
  "browser-approval.js": ui,
  "browser-approval.css": styles,
  "patch-lines.json": JSON.stringify({ sha256, lines }, null, 2) + "\n",
  LICENSE: readFileSync(resolve(root, "LICENSE"), "utf8"),
})) {
  const path = new URL("vendor/" + file, import.meta.url);
  if (process.argv.includes("--check")) assert.equal(readFileSync(path, "utf8"), text, file);
  else writeFileSync(path, text);
}

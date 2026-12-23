// Exercise the standalone tools in clean directories, including fresh
// signatures. Use the same Node coverage engine as node:test, with no npm
// dependencies in the Rust workspace.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const tools = ["sync-prelude.mjs", "projection-web.mjs", "approval/sync-ui.mjs"];
const reference = process.env.KEHTO_FLOW_REFERENCE || process.argv[3];
const flow = reference ? resolve(reference) : "";
if (flow) tools.push("sync-flow.mjs");
const here = path => new URL(path, import.meta.url);

function checkCoverage(checkout) {
  const directory = mkdtempSync(join(tmpdir(), "kehto-projection-"));
  try {
    mkdirSync(join(directory, "vendor"));
    for (const name of ["sync-prelude.mjs", "port.js"]) {
      copyFileSync(here(name), join(directory, name));
    }
    if (flow) {
      for (const name of ["sync-flow.mjs", "vendor/flow.lock.json"]) {
        copyFileSync(here(name), join(directory, name));
      }
    }
    copyFileSync(here("../../tests/projection-web.mjs"), join(directory, "projection-web.mjs"));
    mkdirSync(join(directory, "approval", "vendor"), { recursive: true });
    for (const name of ["sync-ui.mjs", "adapter.js"]) {
      copyFileSync(here("../approval/" + name), join(directory, "approval", name));
    }
    const report = execFileSync(process.execPath, [
      "--test", "--test-reporter=spec", "--experimental-test-coverage",
      "--test-coverage-lines=100", "--test-coverage-branches=100", "--test-coverage-functions=100",
      ...tools.map(name => "--test-coverage-include=**/" + name),
      fileURLToPath(import.meta.url),
    ], {
      cwd: directory,
      env: { ...process.env, KEHTO_BINDING_REFERENCE: checkout, KEHTO_FLOW_REFERENCE: flow },
      encoding: "utf8",
    });
    process.stdout.write(report);
    // Node reports 100% on an empty set. Require every tool row as well.
    for (const tool of tools) {
      assert(report.split("\n").some(line => line.includes(tool.split("/").at(-1)) && line.includes("|")),
        "Missing coverage row for " + tool);
    }
  } finally {
    rmSync(directory, { recursive: true });
  }
}

// Schnorr signatures can differ across signing runs. The --check operation
// verifies each signature. Compare all remaining fields, including event IDs.
function vectors(path) {
  const result = JSON.parse(readFileSync(path, "utf8"));
  delete result.legacy.sig;
  for (const { event } of result.documents) delete event.sig;
  return result;
}

const checkout = process.env.KEHTO_BINDING_REFERENCE;
if (checkout) {
  test("regenerate the browser projection, approval controls and signed vectors from scratch", () => {
    for (const tool of tools) {
      const source = tool === "sync-flow.mjs" ? flow : checkout;
      execFileSync(process.execPath, [tool, source]);
      execFileSync(process.execPath, [tool, source, "--check"]);
    }
    const assets = ["vendor/prelude.html", "vendor/patch-lines.json"];
    if (flow) assets.push("vendor/flow.js", "vendor/flow-payload.js", "vendor/LICENSE.napplet");
    for (const name of assets) {
      assert.deepEqual(readFileSync(name), readFileSync(here(name)));
    }
    for (const name of ["rules.js", "browser-approval.js", "browser-approval.css", "patch-lines.json", "LICENSE"]) {
      const path = "approval/vendor/" + name;
      assert.deepEqual(readFileSync(path), readFileSync(here("../" + path)));
    }
    assert.deepEqual(vectors("projection-vectors.json"), vectors(here("../../tests/projection-vectors.json")));
  });
} else {
  assert(process.argv[2], "Pass the built, pinned Kehto Web directory");
  checkCoverage(resolve(process.argv[2]));
}

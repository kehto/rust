// Exercise both standalone tools in clean directories, including fresh
// signatures. Use the same Node coverage engine as node:test, with no npm
// dependencies in the Rust workspace.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const tools = ["sync-prelude.mjs", "projection-web.mjs"];
const here = path => new URL(path, import.meta.url);

function checkCoverage(checkout) {
  const directory = mkdtempSync(join(tmpdir(), "kehto-projection-"));
  try {
    mkdirSync(join(directory, "vendor"));
    for (const name of ["sync-prelude.mjs", "port.js"]) {
      copyFileSync(here(name), join(directory, name));
    }
    copyFileSync(here("../../tests/projection-web.mjs"), join(directory, "projection-web.mjs"));
    const report = execFileSync(process.execPath, [
      "--test", "--test-reporter=spec", "--experimental-test-coverage",
      "--test-coverage-lines=100", "--test-coverage-branches=100", "--test-coverage-functions=100",
      ...tools.map(name => "--test-coverage-include=**/" + name),
      fileURLToPath(import.meta.url),
    ], {
      cwd: directory,
      env: { ...process.env, KEHTO_BINDING_REFERENCE: checkout },
      encoding: "utf8",
    });
    process.stdout.write(report);
    // Node reports 100% on an empty set. Require both tool rows as well.
    for (const tool of tools) {
      assert(report.split("\n").some(line => line.includes(tool) && line.includes("|")),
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
  test("regenerate the browser projection and signed parity vectors from scratch", () => {
    for (const tool of tools) {
      execFileSync(process.execPath, [tool, checkout]);
      execFileSync(process.execPath, [tool, checkout, "--check"]);
    }
    for (const name of ["vendor/prelude.html", "vendor/patch-lines.json"]) {
      assert.deepEqual(readFileSync(name), readFileSync(here(name)));
    }
    assert.deepEqual(vectors("projection-vectors.json"), vectors(here("../../tests/projection-vectors.json")));
  });
} else {
  assert(process.argv[2], "Pass the built, pinned Kehto Web directory");
  checkCoverage(resolve(process.argv[2]));
}

// Run against the built kehto/web revision selected by the workspace parity check.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const web = process.argv[2];
if (!web) throw new Error("Pass the path to the built kehto/web checkout");
const entry = (file) => pathToFileURL(resolve(web, "packages/rate-limit/dist", file));
const core = await import(entry("index.js"));
const legacy = await import(entry("legacy/index.js"));

const operations = core.defaultRateLimitConfig();
const prompts = core.defaultPromptRateLimitConfig();
const config = {
  ...operations,
  capacity: 1,
  windowMs: 1000,
  action: "block",
  burst: { ...operations.burst, maxOperations: 2 },
};
const observation = {
  subject: "35129:publisher:app",
  operation: "link.open",
  lifecycle: "frame:1",
  elapsedSinceStartMs: 0,
  focused: true,
  now: 4000,
};

function captureOperations() {
  const limiter = core.createRateLimiter(config);
  const steps = [];
  function check(override = {}, mode = "enforce") {
    const input = { ...observation, ...override };
    steps.push({ input, mode, result: limiter.evaluate(input, mode) });
  }
  check();
  check({ now: 4500 }, "observe");
  check({ operation: "relay.query", now: 4550 });
  check({ now: 4600 }, "observe");
  const retired = [observation.subject, observation.lifecycle];
  limiter.retire(...retired);
  steps.push({ retired });
  check({ now: 3000 });
  check({ now: 5000 });
  const next = { ...config, capacity: 4, unfocusedMultiplier: 0.5 };
  limiter.setConfig(next);
  steps.push({ config: next });
  check({ focused: false, elapsedSinceStartMs: 3000, now: 5500 });
  check({ operation: 'quoted:"\\', subject: "α:β", now: 6500 });
  check({ operation: 'β:quoted:"\\', subject: "α", now: 6500 });
  return steps;
}

function captureLegacy() {
  const block = { capacity: 1, windowMs: 5000, action: "block" };
  let settings = legacy.setPolicy(legacy.defaultConfig(), "denied", "deny");
  settings = legacy.setPolicy(settings, "ask", "ask");
  settings = legacy.setPolicy(settings, "allowed", "allow");
  settings = legacy.setRateLimit(settings, "allowed", "relay:write", block);
  settings = legacy.setRateLimit(settings, "chat", "relay:write", block);
  settings = legacy.setGlobalRate(settings, "chat", { ...block, capacity: 0, action: "flag" });
  settings = legacy.setUnfocusedMultiplier(settings, 0.5);
  settings = legacy.setBurstGuard(settings, { windowMs: 3000, maxOps: 2, action: "block" });
  settings = legacy.addMatcher(settings, {
    id: "delete-spam", opClass: "relay:write", kinds: [5], minSize: 600, focused: true,
    maxMsSinceFocusGain: 500, action: "block",
  });
  const persisted = legacy.serialize(settings);
  const loaded = legacy.deserialize(persisted);
  let state = legacy.createState();
  const steps = [];
  function check(napplet, override = {}) {
    const input = {
      napplet, opClass: "relay:write", focused: true, now: 1000, initElapsedMs: 0,
      initKey: "frame:" + napplet, kind: 5, size: 600, msSinceFocusGain: 500, ...override,
    };
    const result = legacy.evaluate(loaded, state, input);
    steps.push({ input, result });
    state = result.newState;
  }
  check("denied");
  check("ask");
  check("chat");
  check("chat", { kind: 1 });
  check("chat");
  check("chat", { initElapsedMs: 3000, kind: 1 });
  check("chat", { initElapsedMs: 3000, opClass: "relay:read" });
  check("allowed");
  check("allowed");
  check("feed", { focused: false });
  // Numeric ranges are checked after load. One out-of-range startup
  // count must preserve the separate deny policy and its diagnostic.
  const ranges = [1.5, -1].map((maxOps) => {
    const raw = JSON.stringify({ ...loaded, burstGuard: { ...loaded.burstGuard, maxOps } });
    const parsed = legacy.deserialize(raw);
    try {
      legacy.evaluate(parsed, legacy.createState(), { napplet: "chat", opClass: "relay:write", now: 0, focused: true });
    } catch (error) {
      return { maxOps, error: error.message };
    }
    throw new Error("Expected an invalid web startup count");
  });
  return { persisted, steps, ranges };
}

const vectors = { operations, prompts, config, steps: captureOperations(), legacy: captureLegacy() };
process.stdout.write(JSON.stringify(vectors, null, 2) + "\n");

// Run against the built kehto/web revision selected by the workspace parity check.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const web = process.argv[2];
if (!web) throw new Error("Pass the path to the built kehto/web checkout");
const entry = (file) => pathToFileURL(resolve(web, "packages/rate-limit/dist", file));
const core = await import(entry("index.js"));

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

const vectors = { operations, prompts, config, steps: captureOperations() };
process.stdout.write(JSON.stringify(vectors, null, 2) + "\n");

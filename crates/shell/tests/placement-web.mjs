// Run with the built kehto/web checkout as the first argument.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const path = resolve(process.argv[2], "packages/shell/dist/index.js");
const shell = await import(pathToFileURL(path));

const inputs = [
  {},
  { rpcTimeoutMs: 1e9, revokeDeadlineMs: -5, serviceStartTimeoutMs: 1e9,
    servicePlanTimeoutMs: 1e9, maxPendingServiceRequests: 1e9 },
  { rpcTimeoutMs: 1.75, maxPendingServiceRequests: 0 },
  { rpcTimeoutMs: 0, maxPendingServiceRequests: 3.99 },
  { revokeDeadlineMs: 1e9, activityIntervalMs: 1e9, serviceStartTimeoutMs: -1,
    servicePlanTimeoutMs: -2, maxPendingServiceRequests: -10 },
];
const messages = [
  { type: "relay.subscribe", subId: "s1" },
  { type: "relay.subscribe", subId: 2 },
  { type: "relay.subscribe" },
  { type: 42 },
  { type: "relay.publish", id: "p1" },
  { type: "relay.publishEncrypted", id: 33 },
  { type: "relay.query", id: "q" },
  {},
];

const reason = "relay service unavailable";
const vectors = {
  defaults: shell.DEFAULT_RUNTIME_WORKER_POLICY,
  ceilings: shell.RUNTIME_WORKER_POLICY_CEILINGS,
  policies: inputs.map(input => ({ input, output: shell.resolveRuntimeWorkerPolicy(input) })),
  failures: messages.map(input => ({ input, reason, output: shell.relayExecutionFailure(input, reason) })),
  routesEvicted: shell.SERVICE_ROUTES_EVICTED_WARNING_ID,
  workerFailed: shell.SERVICE_WORKER_FAILED_WARNING_ID,
};
process.stdout.write(JSON.stringify(vectors, null, 2) + "\n");

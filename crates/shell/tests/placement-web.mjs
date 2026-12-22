// Run with the built kehto/web checkout as the first argument.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const path = resolve(process.argv[2], "packages/shell/dist/index.js");
const shell = await import(pathToFileURL(path));

// Exercise the web host's real failure paths. Synthetic worker messages keep
// the probe independent of browser scheduling, disk space and storage policy.
function failuresFromWeb() {
  const runtime = new EventTarget();
  const service = new EventTarget();
  const handle = (target) => Object.assign(target, {
    postMessage(message) { message.link?.close(); },
    terminate() {},
  });
  const reject = () => { throw new Error("storage full"); };
  Object.defineProperty(globalThis, "localStorage", {
    value: { length: 0, setItem: reject, removeItem: reject },
    configurable: true,
  });
  const persisted = [];
  const stopped = [];
  const bridge = shell.createShellBridge({}, {
    experimental: {
      runtimePlacement: "worker",
      runtimeWorker: {
        createWorker: () => handle(runtime),
        policy: { revokeDeadlineMs: 0 },
        onPersistError: failure => persisted.push(failure),
        onServiceWorkerFailed: failure => stopped.push(failure),
      },
      servicePlacement: { theme: "worker" },
      serviceWorkers: { theme: { createWorker: () => handle(service) } },
    },
  });
  const post = (worker, data) => worker.dispatchEvent(new MessageEvent("message", { data }));
  post(runtime, { t: "persist", seq: 1, key: "napplet:acl", op: "set", value: "[]" });
  post(runtime, { t: "persist", seq: 2, key: "napplet:manifest-cache", op: "remove" });
  post(service, { t: "fatal", code: "KEHTO_SERVICE_WORKER_FAILED", detail: "service unavailable" });
  post(service, { t: "fatal", code: "second", detail: "already down" });
  bridge.destroy();
  return { persisted, stopped };
}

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
  callbacks: failuresFromWeb(),
  defaults: shell.DEFAULT_RUNTIME_WORKER_POLICY,
  ceilings: shell.RUNTIME_WORKER_POLICY_CEILINGS,
  policies: inputs.map(input => ({ input, output: shell.resolveRuntimeWorkerPolicy(input) })),
  failures: messages.map(input => ({ input, reason, output: shell.relayExecutionFailure(input, reason) })),
  routesEvicted: shell.SERVICE_ROUTES_EVICTED_WARNING_ID,
  workerFailed: shell.SERVICE_WORKER_FAILED_WARNING_ID,
};
process.stdout.write(JSON.stringify(vectors, null, 2) + "\n");

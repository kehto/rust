// Trusted parent module. Rust decides whether the operation can take place.
// Keep each payload here until postMessage snapshots it or takes ownership.
const closeReasons = new Set(["closed", "failed", "invalid", "overloaded", "revoked"]);
const inboundTypes = new Set([
  "flow.pull.result", "flow.signal", "flow.close", "flow.pull", "flow.opened", "flow.cancel", "flow.closed",
]);
const text = value => typeof value === "string" && value.length > 0;
const positive = value => Number.isSafeInteger(value) && value > 0;

function inspect(payload, options) {
  let transfer;
  const list = options?.transfer;
  if (list !== undefined) {
    const length = Array.isArray(list) ? list.length : -1;
    if (!Number.isSafeInteger(length) || length < 0 || length > 65536) throw new TypeError("Invalid buffer transfer list");
    transfer = [];
    for (let i = 0; i < length; i++) transfer.push(list[i]);
  }
  let bytes;
  const status = inspectFlowPayload(payload, transfer, size => { bytes = size; });
  if (status === "invalid") throw new TypeError("Invalid FLOW value or transfer");
  return bytes === undefined ? null : { bytes, transfer };
}

function inspectIncoming(message) {
  if (message.type === "flow.close") return { status: "ok", bytes: 0 };
  const error = message.type === "flow.pull.result" && Object.hasOwn(message, "error");
  if (error && (Object.hasOwn(message, "payload") || !text(message.error))) {
    return { status: "invalid", bytes: 0 };
  }
  if (error && message.error.length > 65536) return { status: "overloaded", bytes: 0 };
  if (!error && !Object.hasOwn(message, "payload")) return { status: "invalid", bytes: 0 };
  let bytes = 0;
  const value = error ? message.error : message.payload;
  const status = inspectFlowPayload(value, undefined, size => { bytes = size; });
  return { status, bytes };
}

function offerOf(offer) {
  const { format, ticksPerSecond, capacity } = offer;
  if (!text(format) || format.length > 4096 || !positive(ticksPerSecond) || !positive(capacity) || capacity > 1024) return null;
  return Object.freeze({ format, ticksPerSecond, capacity });
}

// One endpoint retains its original transport even when a window slot is reused.
function processor(endpoint, flowId, offer, observer) {
  const { gate, send, flows } = endpoint;
  const pending = new Set();
  let ended = false;

  function finish(reason, notifyRust = true) {
    if (ended) return false;
    ended = true;
    flows.delete(flowId);
    pending.clear();
    try {
      if (notifyRust) gate.close(flowId, reason);
      send({ type: "flow.closed", flowId, reason });
    } catch {
      // The local close remains final even when the last handoff failed.
    }
    try {
      observer.onClosed(reason);
    } catch (error) {
      globalThis.reportError?.(error);
    }
    return true;
  }

  function post(message, transfer) {
    try {
      if (send(message, transfer)) return true;
    } catch (error) {
      // A proxy can fail the browser's final clone after local validation.
      // Undo the private reservation. Nothing reached the processor.
      if (error?.name === "DataCloneError" && Object.hasOwn(message, "payload")) {
        if (message.id) {
          pending.delete(message.id);
          gate.cancel(flowId, message.id, "cancelled");
        }
        throw error;
      }
    }
    finish("failed");
    return false;
  }

  function receive(message) {
    if (ended || !inboundTypes.has(message.type)) return;
    const result = message.type === "flow.pull.result";
    const key = result && text(message.id) ? message.id : "";
    if (key && !pending.has(key)) return;
    const { status, bytes } = inspectIncoming(message);
    const outcome = gate.receive(flowId, message.type, key, status, bytes);
    if (outcome === "ignored") return;
    if (outcome !== "accepted") {
      // A temporarily unavailable policy can refuse delivery without
      // withdrawing the registration. Retire that handle explicitly too.
      finish(closeReasons.has(outcome) ? outcome : "failed", outcome === "revoked");
      return;
    }
    try {
      if (result) {
        pending.delete(key);
        observer.onResult(Object.hasOwn(message, "error")
          ? { id: key, error: message.error } : { id: key, payload: message.payload });
      } else {
        observer.onSignal(message.payload);
      }
    } catch {
      finish("failed");
    }
  }

  const handle = Object.freeze({
    flowId, ...offer,
    get outstanding() { return pending.size; },
    pull(start, length, payload, options) {
      if (ended || !Number.isSafeInteger(start) || start < 0 || !positive(length)
        || !Number.isSafeInteger(start + length) || pending.size >= offer.capacity) return null;
      const charge = inspect(payload, options);
      if (!charge || ended) return null;
      const id = gate.pull(flowId, start, length, charge.bytes);
      if (!text(id)) return null;
      pending.add(id);
      return post({ type: "flow.pull", flowId, id, start, length, payload }, charge.transfer) ? id : null;
    },
    cancel(pullId, reason = "cancelled") {
      if (!pending.has(pullId) || reason !== "cancelled" && reason !== "expired"
        || !gate.cancel(flowId, pullId, reason)) return false;
      pending.delete(pullId);
      return post({ type: "flow.cancel", flowId, pullId, reason });
    },
    signal(payload, options) {
      if (ended) return false;
      const charge = inspect(payload, options);
      if (!charge || ended || !gate.signal(flowId, charge.bytes)) return false;
      return post({ type: "flow.signal", flowId, payload }, charge.transfer);
    },
    close(reason = "closed") { return closeReasons.has(reason) && finish(reason); },
  });
  flows.set(flowId, { receive, finish });
  return post({ type: "flow.opened", flowId, ...offer }) ? handle : null;
}

/**
 * Synchronous host API. Pass bind(windowId, gate) as mountNapplet's flow
 * option. The gate is the Rust session belonging to this exact mount.
 * onResult and onClosed are required. Supply onSignal for signaling formats.
 */
export function createFlowService({ authorize } = {}) {
  const endpoints = new Map();

  function bind(windowId, gate) {
    if (!text(windowId) || !gate) throw new TypeError("Expected a bound FLOW host");
    const flows = new Map();
    let endpoint;
    return Object.freeze({
      connect(send) {
        if (endpoint || endpoints.has(windowId)) throw new Error("Duplicate FLOW registration");
        endpoint = { send, gate, flows };
        endpoints.set(windowId, endpoint);
      },
      receive(message) { flows.get(message.flowId)?.receive(message); },
      withdraw(flowId) { flows.get(flowId)?.finish("revoked", false); },
      disconnect(reason) {
        if (endpoints.get(windowId) !== endpoint) return;
        endpoints.delete(windowId);
        for (const flow of flows.values()) flow.finish(reason);
      },
    });
  }

  function open(windowId, offer, observer) {
    const endpoint = endpoints.get(windowId);
    if (!endpoint || !offer || typeof observer?.onResult !== "function"
      || typeof observer.onClosed !== "function") return null;
    const spec = offerOf(offer);
    if (!spec) return null;
    try {
      if (authorize && authorize(windowId, spec) !== true) return null;
      if (endpoints.get(windowId) !== endpoint) return null;
      const id = endpoint.gate.open(spec.format, spec.ticksPerSecond, spec.capacity);
      if (text(id)) return processor(endpoint, id, spec, observer);
    } catch (error) {
      globalThis.reportError?.(error);
    }
    return null;
  }

  return Object.freeze({ bind, open });
}

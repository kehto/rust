((post, schedule) => (function bindFlow(post, schedule, parts) {
  const queue = { bytes: 0 };
  const opened = parts.events(queue);
  const live = /* @__PURE__ */ new Map();
  const known = Map.prototype.has.bind(live);
  let disposed = false;
  function requestClose(flowId) {
    try {
      post({ type: "flow.close", flowId });
    } catch {
    }
  }
  const session = { post, parts, queue, opened, live, requestClose };
  function consume(message) {
    if (disposed || !message || typeof message !== "object" || Array.isArray(message)) return;
    const envelope = message;
    const { flowId, format, capacity, ticksPerSecond } = envelope;
    if (!parts.text(flowId)) return;
    const flow = live.get(flowId);
    if (flow) return parts.deliver(flow, envelope);
    if (envelope.type !== "flow.opened") return;
    if (!parts.text(format) || !parts.positive(capacity) || !parts.positive(ticksPerSecond) || live.size >= 256 || capacity > 1024) {
      requestClose(flowId);
      return;
    }
    parts.open(session, { flowId, format, capacity, ticksPerSecond });
  }
  function overload(id, reason, request = reason === void 0) {
    if (disposed) return;
    const flow = live.get(id);
    if (flow) flow.finish(reason ?? "overloaded", request);
    else if (request) requestClose(id);
  }
  const tasks = schedule && parts.defer(schedule, consume, overload, known);
  function receive(message) {
    if (disposed) return;
    if (tasks) tasks.receive(message);
    else consume(message);
  }
  function dispose(reason = "revoked") {
    if (disposed) return;
    disposed = true;
    const endings = tasks?.queuedTerminals();
    tasks?.reset();
    opened.end();
    for (const [flowId, flow] of live) flow.finish(endings?.[flowId] ?? reason, false);
  }
  return { api: Object.freeze({ onOpened: opened.subscribe }), receive, dispose };
})(post, schedule, {inspect:(function inspectFlowPayload(value, transfer, onBytes) {
  const maxBytes = 256 * 1024 * 1024;
  const maxNodes = 65536;
  let bytes = 0;
  let remaining = maxNodes;
  let overloaded = false;
  let ancestors;
  let firstStore;
  let stores;
  function charge(count) {
    bytes += count;
    if (bytes > maxBytes) overloaded = true;
    return !overloaded;
  }
  function text2(s, overhead = 2) {
    let size = overhead + s.length;
    if (size > maxBytes - bytes) return charge(size);
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c === 34 || c === 92) size++;
      else if (c < 32) size += c === 8 || c === 9 || c === 10 || c === 12 || c === 13 ? 1 : 5;
      else if (c >= 55296 && c <= 57343) {
        const next = s.charCodeAt(i + 1);
        if (c < 56320 && next >= 56320 && next <= 57343) {
          size += 2;
          i++;
        } else size += 5;
      } else if (c >= 128) size += c < 2048 ? 1 : 2;
    }
    return charge(size);
  }
  function binary(item) {
    const buffer = ArrayBuffer.isView(item) ? Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), "buffer").get.call(item) : item;
    if (firstStore && (firstStore === buffer || stores?.has(buffer))) return true;
    const size = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get.call(buffer);
    if (Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "resizable")?.get?.call(buffer)) return false;
    if (size === 0) new Uint8Array(buffer, 0, 0);
    if (!firstStore) firstStore = buffer;
    else (stores ??= (/* @__PURE__ */ new Set()).add(firstStore)).add(buffer);
    return charge(size);
  }
  function fields(item, depth) {
    const list = Array.isArray(item);
    const keys = Reflect.ownKeys(item);
    if (list && (keys.pop() !== "length" || item.length !== keys.length)) return false;
    if (keys.length > remaining) {
      overloaded = true;
      return false;
    }
    if (!charge(2 + Math.max(0, keys.length - 1))) return false;
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      if (typeof key !== "string") return false;
      if (list ? key !== String(i) : !text2(key, 3)) return false;
      const field = Object.getOwnPropertyDescriptor(item, key);
      if (!field?.enumerable || !Object.hasOwn(field, "value") || !visit(field.value, depth + 1)) return false;
    }
    return true;
  }
  function visit(item, depth) {
    if (--remaining < 0 || depth > 32) {
      overloaded = true;
      return false;
    }
    if (item === null) return charge(4);
    if (typeof item === "boolean") return charge(item ? 4 : 5);
    if (typeof item === "string") return text2(item);
    if (typeof item === "number") return Number.isFinite(item) && charge(String(item).length);
    if (typeof item !== "object") return false;
    if (ArrayBuffer.isView(item)) return binary(item);
    const prototype = Object.getPrototypeOf(item);
    if (!Array.isArray(item) && prototype !== Object.prototype && prototype !== null) {
      const ctor = Object.getOwnPropertyDescriptor(prototype, "constructor")?.value;
      if (Object.getPrototypeOf(prototype) !== null || typeof ctor !== "function" || Function.prototype.toString.call(ctor) !== Function.prototype.toString.call(Object)) return binary(item);
    }
    if (depth === 0) return fields(item, depth);
    if (item === value) return false;
    const path = ancestors ??= /* @__PURE__ */ Object.create(null);
    for (let i = 1; i < depth; i++) {
      if (item === path[i]) return false;
    }
    path[depth] = item;
    return fields(item, depth);
  }
  function validTransfer(list) {
    if (!Array.isArray(list)) return false;
    const length = list.length;
    if (length === 0) return true;
    if (!stores) return length === 1 && firstStore !== void 0 && list[0] === firstStore;
    if (!Number.isSafeInteger(length) || length < 0 || length > stores.size) return false;
    if (length === 1) return stores.has(list[0]);
    const listed = /* @__PURE__ */ new Set();
    for (let i = 0; i < length; i++) {
      const store = list[i];
      if (!stores.has(store) || listed.has(store)) return false;
      listed.add(store);
    }
    return true;
  }
  try {
    if (!visit(value, 0)) return overloaded ? "overloaded" : "invalid";
    if (transfer !== void 0 && !validTransfer(transfer)) return "invalid";
    if (onBytes && firstStore && !stores) stores = (/* @__PURE__ */ new Set()).add(firstStore);
  } catch {
    return "invalid";
  }
  onBytes?.(bytes, stores);
  return "ok";
}),events:(function events(queue) {
  const pending = [];
  const listeners = /* @__PURE__ */ new Set();
  let ended = false;
  function notify(listener, value) {
    try {
      listener(value);
    } catch (error) {
      globalThis.reportError?.(error);
    }
  }
  function remove(index) {
    const [item] = pending.splice(index, 1);
    queue.bytes -= item.bytes;
    return item.value;
  }
  function subscribe(listener) {
    if (!ended) {
      listeners.add(listener);
      while (pending.length && listeners.has(listener)) notify(listener, remove(0));
    }
    return () => {
      listeners.delete(listener);
    };
  }
  function emit(value, bytes) {
    if (listeners.size === 0) {
      if (pending.length >= 1024 || queue.bytes + bytes > 256 * 1024 * 1024) return false;
      pending.push({ value, bytes });
      queue.bytes += bytes;
    } else if (listeners.size === 1) {
      for (const listener of listeners) {
        notify(listener, value);
        break;
      }
    } else {
      const current = Array.from(listeners);
      for (const listener of current) if (listeners.has(listener)) notify(listener, value);
    }
    return true;
  }
  function forget(match) {
    const index = pending.findIndex((item) => match(item.value));
    if (index < 0) return false;
    remove(index);
    return true;
  }
  function end() {
    ended = true;
    for (const item of pending) queue.bytes -= item.bytes;
    pending.length = 0;
    listeners.clear();
  }
  return { subscribe, emit, forget, end, notify };
}),open:(function open(session, descriptor) {
  const { flowId, format, capacity, ticksPerSecond } = descriptor;
  const { opened, live, queue, parts } = session;
  const closed = parts.events(queue);
  const flow = {
    session,
    capacity,
    pending: /* @__PURE__ */ new Set(),
    pulls: parts.events(queue),
    cancellations: parts.events(queue),
    signals: parts.events(queue),
    charge: 0,
    count(bytes) {
      flow.charge = bytes;
    },
    finish(reason, request) {
      if (flow.terminal) return false;
      flow.terminal = reason;
      live.delete(flowId);
      opened.forget((item) => item === handle);
      flow.pending.clear();
      flow.pulls.end();
      flow.cancellations.end();
      flow.signals.end();
      if (request) session.requestClose(flowId);
      closed.emit(reason, 0);
      closed.end();
      return true;
    }
  };
  const handle = Object.freeze({
    flowId,
    format,
    ticksPerSecond,
    capacity,
    onPull: flow.pulls.subscribe,
    onCancel: flow.cancellations.subscribe,
    onSignal: flow.signals.subscribe,
    onClosed(listener) {
      if (!flow.terminal) return closed.subscribe(listener);
      closed.notify(listener, flow.terminal);
      return () => void 0;
    },
    reply: (id, payload, options) => parts.send(flow, { type: "flow.pull.result", flowId, id, payload }, options),
    fail: (id, error) => parts.text(error) && parts.send(flow, { type: "flow.pull.result", flowId, id, error }),
    signal: (payload, options) => parts.send(flow, { type: "flow.signal", flowId, payload }, options),
    close: () => flow.finish("closed", true)
  });
  live.set(flowId, flow);
  if (!opened.emit(handle, 0)) flow.finish("overloaded", true);
}),deliver:(function deliver(flow, message) {
  const { pending, capacity, pulls, cancellations, signals, count, finish } = flow;
  const { text: text2, positive: positive2, inspect } = flow.session.parts;
  switch (message.type) {
    case "flow.pull": {
      const { id, start, length, payload } = message;
      if (!text2(id) || pending.has(id) || typeof start !== "number" || !Number.isSafeInteger(start) || start < 0 || !positive2(length) || !Number.isSafeInteger(start + length) || pending.size >= capacity) {
        finish("invalid", true);
        return;
      }
      const verdict = inspect(payload, void 0, count);
      if (verdict !== "ok") {
        finish(verdict, true);
        return;
      }
      pending.add(id);
      if (!pulls.emit({ id, start, length, payload }, flow.charge)) finish("overloaded", true);
      return;
    }
    case "flow.cancel": {
      const { pullId, reason } = message;
      if (!text2(pullId) || reason !== "cancelled" && reason !== "expired") {
        finish("invalid", true);
      } else if (pending.delete(pullId) && !pulls.forget((item) => item.id === pullId)) {
        if (!cancellations.emit({ pullId, reason }, 0)) finish("overloaded", true);
      }
      return;
    }
    case "flow.signal": {
      const verdict = inspect(message.payload, void 0, count);
      if (verdict !== "ok") finish(verdict, true);
      else if (!signals.emit(message.payload, flow.charge)) finish("overloaded", true);
      return;
    }
    case "flow.closed": {
      const { reason } = message;
      if (reason === "closed" || reason === "revoked" || reason === "invalid" || reason === "overloaded" || reason === "failed") finish(reason, false);
      else finish("invalid", true);
      return;
    }
    case "flow.opened":
    case "flow.pull.result":
    case "flow.close":
      finish("invalid", true);
  }
}),send:(function send(flow, message, options) {
  const { session, pending } = flow;
  if (flow.terminal) return false;
  const result = message.type === "flow.pull.result";
  if (result && !pending.has(message.id)) return false;
  let transfer;
  if ("payload" in message) {
    const list = options?.transfer;
    if (list !== void 0) {
      if (!Array.isArray(list) || list.length > 65536) throw new TypeError("Invalid flow transfer list");
      transfer = [];
      for (let i = 0; i < list.length; i++) transfer.push(list[i]);
    }
    const verdict = session.parts.inspect(message.payload, transfer);
    if (verdict === "invalid") throw new TypeError("Invalid flow payload or transfer");
    if (verdict === "overloaded") throw new RangeError("Flow payload exceeds the local limit");
  }
  if (flow.terminal || result && !pending.delete(message.id)) return false;
  try {
    if (session.post(message, transfer) !== false) return true;
  } catch (error) {
    if (error instanceof Error && error.name === "DataCloneError") {
      if (!flow.terminal && result) pending.add(message.id);
      throw error;
    }
    flow.finish("failed", true);
    return false;
  }
  if (!flow.terminal && result) pending.add(message.id);
  return false;
}),defer:(function defer(schedule, consume, overload, known) {
  let head;
  let tail;
  let count = 0;
  let closed = 0;
  let excess = 0;
  const create = Object.create;
  let terminals = create(null);
  let requests = create(null);
  let overflow = create(null);
  const own = Object.getOwnPropertyDescriptor;
  function closeReason(message) {
    const reason = own(message, "reason")?.value;
    return reason === "closed" || reason === "revoked" || reason === "invalid" || reason === "overloaded" || reason === "failed" ? reason : void 0;
  }
  function queuedOpening(flowId) {
    let item = head;
    while (item) {
      const { message } = item;
      if (message && typeof message === "object" && own(message, "flowId")?.value === flowId && own(message, "type")?.value === "flow.opened") return true;
      item = item.next;
    }
    return false;
  }
  function queuedTerminals() {
    const retained = create(null);
    let item = head;
    while (item) {
      const { message } = item;
      if (message && typeof message === "object" && typeof own(message, "flowId")?.value === "string" && own(message, "type")?.value === "flow.closed") {
        const reason = closeReason(message);
        const flowId = own(message, "flowId").value;
        if (reason && retained[flowId] === void 0) retained[flowId] = reason;
      }
      item = item.next;
    }
    for (const flowId of Object.keys(terminals)) {
      if (retained[flowId] === void 0 && !requests[flowId]) retained[flowId] = terminals[flowId];
    }
    return retained;
  }
  function drain() {
    const terminal = terminals;
    const requested = requests;
    const rejected = overflow;
    let item = head;
    reset();
    while (item) {
      const { message } = item;
      if (message && typeof message === "object") {
        const { flowId, type } = message;
        if (typeof flowId !== "string" || terminal[flowId] === void 0 || type === "flow.opened") consume(message);
      }
      item = item.next;
    }
    for (const id of Object.keys(terminal)) overload(id, terminal[id], requested[id] === true);
    for (const id of Object.keys(rejected)) overload(id);
  }
  function reset() {
    head = tail = void 0;
    count = closed = excess = 0;
    terminals = create(null);
    requests = create(null);
    overflow = create(null);
  }
  function receive(message) {
    if (!message || typeof message !== "object") return;
    const type = own(message, "type")?.value;
    if (type !== "flow.opened" && type !== "flow.pull" && type !== "flow.cancel" && type !== "flow.signal" && type !== "flow.closed" && type !== "flow.close" && type !== "flow.pull.result") return;
    if (count >= 1024) {
      const id = own(message, "flowId")?.value;
      if (typeof id !== "string" || id.length === 0) return;
      const reason = type === "flow.closed" ? closeReason(message) : void 0;
      if (terminals[id] !== void 0) {
        if (reason && requests[id]) {
          terminals[id] = reason;
          delete requests[id];
        }
      } else if (overflow[id] !== void 0) {
        if (reason) {
          delete overflow[id];
          excess--;
        }
      } else if (closed < 256 && (known(id) || queuedOpening(id))) {
        terminals[id] = reason ?? "overloaded";
        if (!reason) requests[id] = true;
        closed++;
      } else if (type === "flow.opened" && excess < 256) {
        overflow[id] = true;
        excess++;
      }
      return;
    }
    const item = { message, next: void 0 };
    if (tail) tail.next = item;
    else head = item;
    tail = item;
    if (++count === 1) schedule(drain);
  }
  return { receive, reset, queuedTerminals };
}),positive:(function positive(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}),text:(function text(value) {
  return typeof value === "string" && value.length > 0;
})}))

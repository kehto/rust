// Shared by the private binding and the trusted receiving adapter.
let incEncoder;
function incTextBytes(value) {
  // Most routing metadata is printable ASCII. Include the quotes without
  // allocating an encoded copy of every object key on every message.
  if (!/[\x00-\x1f"\\\x7f-\uffff]/.test(value)) return value.length + 2;
  if (/[\uD800-\uDFFF]/u.test(value)) throw new TypeError("Invalid INC string");
  incEncoder ??= new TextEncoder();
  return incEncoder.encode(JSON.stringify(value)).length;
}

// Count compact UTF-8 JSON with a null slot per view, plus each reachable
// backing store once. Never enumerate numeric properties of typed arrays.
function incPayloadBytes(payload, typed) {
  const active = new Set();
  const costs = [];
  const buffers = new Set();
  let storage = 0;

  function viewBytes(view) {
    const buffer = view.buffer;
    if (view instanceof DataView || !(buffer instanceof ArrayBuffer) || buffer.detached) {
      throw new TypeError("INC expects typed arrays backed by ordinary ArrayBuffers");
    }
    if (!buffers.has(buffer)) {
      buffers.add(buffer);
      storage += buffer.byteLength;
    }
    return 4;
  }

  function bytes(value) {
    if (value === null || typeof value === "boolean" || Number.isFinite(value)) return JSON.stringify(value).length;
    if (typeof value === "string") return incTextBytes(value);
    if (ArrayBuffer.isView(value)) {
      if (!typed) throw new TypeError("INC expects plain objects and dense arrays");
      return viewBytes(value);
    }
    // Reserve room for the native IPC envelope in serde_json's depth budget.
    if (typeof value !== "object" || active.has(value) || active.size >= 120) {
      throw new TypeError("INC expects acyclic JSON data up to 120 levels deep");
    }
    // Aliases can expand exponentially in JSON. Reuse their encoded size at
    // this depth without skipping the depth check on a longer path.
    const known = costs[active.size] ??= new Map();
    if (known.has(value)) return known.get(value);
    const keys = Object.keys(value);
    const array = Array.isArray(value);
    if (array ? keys.length !== value.length || keys.some((key, i) => key !== String(i))
      : Object.getPrototypeOf(value) !== Object.prototype) {
      throw new TypeError("INC expects plain objects and dense arrays");
    }
    active.add(value);
    let size = 2 + Math.max(0, keys.length - 1);
    for (const key of keys) size += (array ? 0 : incTextBytes(key) + 1) + bytes(value[key]);
    active.delete(value);
    known.set(value, size);
    return size;
  }

  // Saturate above every supported limit. An oversized channel must still
  // reach the router for terminal handling, including on 32-bit hosts.
  return Math.min(0xffffffff, bytes(payload) + storage);
}

function incEmission(type) {
  return type === "inc.emit" || type === "inc.channel.emit" || type === "inc.channel.broadcast";
}

function measureIncMessage(message, typedLimit) {
  const size = incPayloadBytes(message.payload, typedLimit !== 0);
  if (message.type === "inc.emit" && size > (typedLimit || 1048576)) {
    throw new RangeError(typedLimit ? "INC topic payload exceeds the configured limit" : "INC topic payload exceeds 1 MiB");
  }
  return size;
}

// Host adapter. Keep this table outside the injected binding.
const incFields = {
  "inc.subscribe": ["id", "topic"],
  "inc.unsubscribe": ["topic"],
  "inc.emit": ["topic"],
  "inc.channel.open": ["id", "target"],
  "inc.channel.emit": ["channelId"],
  "inc.channel.broadcast": [],
  "inc.channel.close": ["channelId"],
  "inc.channel.list": ["id"],
};

// Call only on a structured-cloned message from the authenticated port.
// The return value belongs to one synchronous dispatch. Pass only envelope
// through JSON and retain payload in the trusted realm until delivery ends.
export function prepareIncMessage(message, maxPayloadBytes = 1048576) {
  if (!Number.isInteger(maxPayloadBytes) || maxPayloadBytes <= 0 || maxPayloadBytes >= 0xffffffff) {
    throw new RangeError("Invalid INC payload limit");
  }
  const type = message?.type;
  if (typeof type !== "string" || !Object.hasOwn(incFields, type)) {
    throw new TypeError("Invalid INC operation");
  }
  const envelope = { type };
  for (const key of incFields[type]) {
    if (!Object.hasOwn(message, key) || typeof message[key] !== "string" || /[\uD800-\uDFFF]/u.test(message[key])) {
      throw new TypeError("Invalid INC routing field");
    }
    envelope[key] = message[key];
  }
  if (!Object.hasOwn(message, "payload")) return { envelope, payload: undefined, payloadBytes: 0 };
  if (!incEmission(type)) throw new TypeError("Unexpected INC payload");
  const payloadBytes = measureIncMessage(message, maxPayloadBytes);
  return { envelope, payload: message.payload, payloadBytes };
}

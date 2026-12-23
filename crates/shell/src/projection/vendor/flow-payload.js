(function inspectFlowPayload(value, transfer, onBytes) {
  const maxBytes = 256 * 1024 * 1024;
  const maxNodes = 65536;
  let bytes = 0;
  let remaining = maxNodes;
  let overloaded = false;
  let ancestors;
  let stores;
  function charge(count) {
    bytes += count;
    if (bytes > maxBytes) overloaded = true;
    return !overloaded;
  }
  function text2(s) {
    if (!charge(2 + s.length)) return false;
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c === 34 || c === 92) bytes++;
      else if (c < 32) bytes += c === 8 || c === 9 || c === 10 || c === 12 || c === 13 ? 1 : 5;
      else if (c >= 55296 && c <= 57343) {
        const next = s.charCodeAt(i + 1);
        if (c < 56320 && next >= 56320 && next <= 57343) {
          bytes += 2;
          i++;
        } else bytes += 5;
      } else if (c >= 128) bytes += c < 2048 ? 1 : 2;
    }
    return charge(0);
  }
  function binary(item) {
    const buffer = ArrayBuffer.isView(item) ? Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), "buffer").get.call(item) : item;
    if (stores?.has(buffer)) return true;
    const size = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get.call(buffer);
    if (Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "resizable")?.get?.call(buffer)) return false;
    if (size === 0) new Uint8Array(buffer, 0, 0);
    (stores ??= /* @__PURE__ */ new Set()).add(buffer);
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
      if (list ? key !== String(i) : !text2(key) || !charge(1)) return false;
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
    if (ancestors?.has(item)) return false;
    (ancestors ??= /* @__PURE__ */ new Set()).add(item);
    const ok = fields(item, depth);
    ancestors.delete(item);
    return ok;
  }
  try {
    if (!visit(value, 0)) return overloaded ? "overloaded" : "invalid";
    if (transfer !== void 0) {
      if (!Array.isArray(transfer) || transfer.length > (stores?.size ?? 0)) return "invalid";
      if (transfer.length > 0) {
        const listed = /* @__PURE__ */ new Set();
        for (let i = 0; i < transfer.length; i++) {
          const store = transfer[i];
          if (!stores?.has(store) || listed.has(store)) return "invalid";
          listed.add(store);
        }
      }
    }
  } catch {
    return "invalid";
  }
  onBytes?.(bytes, stores);
  return "ok";
})

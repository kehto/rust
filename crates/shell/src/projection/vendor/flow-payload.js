(function inspectFlowPayload(value, transfer, onBytes) {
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
})

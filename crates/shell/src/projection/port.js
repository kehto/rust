  // Bind operations while this is still the only script in the realm.
  // Never run application code on a real MessageEvent. Its target and the
  // legacy window.event would otherwise expose the private MessagePort.
  const channel = new target.MessageChannel();
  const port = channel.port1;
  const postToHost = port.postMessage.bind(port);
  // A microtask still sees window.event in some engines. A fresh task
  // lets the original event finish before application code observes data.
  const schedule = allowed.has("flow") && target.scheduler?.postTask?.bind(target.scheduler);
  const priority = Object.freeze({ __proto__: null, priority: "user-blocking" });
  const defer = target.setTimeout.bind(target);
  const deferFlow = schedule ? task => schedule(task, priority) : defer;
  let flowLost = false;
  const postFlow = (message, transfer) => flowLost ? false : postToHost(message, transfer);
  const runFlow = task => deferFlow(() => {
    if (!flowLost) task();
  });
  const flow = allowed.has("flow") ? makeFlow(postFlow, runFlow) : null;
  const disposeFlow = flow?.dispose;
  function retireFlow(reason) {
    if (flowLost || !disposeFlow) return;
    flowLost = true;
    deferFlow(() => disposeFlow(reason));
  }
  const own = Object.getOwnPropertyDescriptor;
  const begins = Function.prototype.call.bind(String.prototype.startsWith);
  const readData = Function.prototype.call.bind(
    Object.getOwnPropertyDescriptor(MessageEvent.prototype, "data").get
  );
  const subscribers = new EventTarget();
  const subscribe = subscribers.addEventListener.bind(subscribers);
  const unsubscribe = subscribers.removeEventListener.bind(subscribers);
  const dispatch = subscribers.dispatchEvent.bind(subscribers);
  const LocalEvent = MessageEvent;
  let delivering;
  port.addEventListener("message", event => {
    const data = readData(event);
    const kind = flow && data && own(data, "type")?.value;
    if (typeof kind === "string" && begins(kind, "flow.")) {
      if (flowLost) return;
      flow.receive(data);
      return;
    }
    defer(() => {
      delivering = new LocalEvent("message", { data });
      try {
        dispatch(delivering);
      } finally {
        delivering = undefined;
      }
    }, 0);
  });
  if (disposeFlow) {
    port.addEventListener("close", () => retireFlow());
    port.addEventListener("messageerror", () => retireFlow("failed"));
  }
  port.start();
  target.parent.postMessage({ type: "napplet.hello" }, "*", [channel.port2]);

  // INC uses the common JSON value model that reaches both web and native
  // recipients unchanged. Snapshot getters before measuring or delivering.
  const loneSurrogate = /[\uD800-\uDFFF]/u;
  function checkValue(value, seen) {
    if (value === null || typeof value === "boolean" || typeof value === "string" && !loneSurrogate.test(value)
      || Number.isFinite(value)) return;
    // Reserve room for the native IPC envelope in serde_json's depth budget.
    if (typeof value !== "object" || seen.has(value) || seen.size >= 120) {
      throw new TypeError("INC expects acyclic JSON data up to 120 levels deep");
    }
    const keys = Object.keys(value);
    if (Array.isArray(value) ? keys.length !== value.length || keys.some((key, i) => key !== String(i))
      : Object.getPrototypeOf(value) !== Object.prototype || keys.some(key => loneSurrogate.test(key))) {
      throw new TypeError("INC expects plain objects and dense arrays");
    }
    seen.add(value);
    for (const key of keys) checkValue(value[key], seen);
    seen.delete(value);
  }

  function post(message) {
    const { type } = message;
    if ((type === "inc.emit" || type === "inc.channel.emit" || type === "inc.channel.broadcast")
      && Object.hasOwn(message, "payload")) {
      message.payload = structuredClone(message.payload);
      checkValue(message.payload, new Set());
      if (type === "inc.emit" && new TextEncoder().encode(JSON.stringify(message.payload)).length > 1048576) {
        throw new RangeError("INC topic payload exceeds 1 MiB");
      }
    }
    postToHost(message);
  }

  function listen(listener) {
    subscribe("message", listener);
    return () => unsubscribe("message", listener);
  }

  function isShellMessage(event) {
    return event === delivering;
  }

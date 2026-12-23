  // Bind operations while this is still the only script in the realm.
  // Never run application code on a real MessageEvent. Its target and the
  // legacy window.event would otherwise expose the private MessagePort.
  const channel = new target.MessageChannel();
  const port = channel.port1;
  const postToHost = port.postMessage.bind(port);
  const defer = target.setTimeout.bind(target);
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
    defer(() => {
      delivering = new LocalEvent("message", { data });
      try {
        dispatch(delivering);
      } finally {
        delivering = undefined;
      }
    }, 0);
  });
  port.start();
  target.parent.postMessage({ type: "napplet.hello" }, "*", [channel.port2]);

  // Snapshot getters once, before measurement and delivery. A host must
  // explicitly select a typed value model before any authored code runs.
  const typedLimit = Object.hasOwn(compat, "typedIncLimit") ? compat.typedIncLimit : 0;
  function post(message) {
    if (incEmission(message.type) && Object.hasOwn(message, "payload")) {
      message.payload = structuredClone(message.payload);
      measureIncMessage(message, typedLimit);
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

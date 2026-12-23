// Runs in the trusted parent only. Observe the real port's close() independently
// of the projection's onClose callback and the iframe disappearing from the DOM.
const closedPorts = new WeakSet();
const closePort = MessagePort.prototype.close;
MessagePort.prototype.close = function () {
  closedPorts.add(this);
  return closePort.call(this);
};

const mounts = new Map();
const observers = new Map();
const failures = [];
const violations = [];
let previous = Promise.resolve();
const { mountNapplet } = await import('./projection.js');
const { prepareIncMessage } = await import('./inc.js');

document.addEventListener('securitypolicyviolation', event => {
  violations.push({ directive: event.effectiveDirective, blocked: event.blockedURI });
});

window.addEventListener('message', event => {
  for (const mount of mounts.values()) {
    if (event.source === mount.source) mount.events.push(event);
  }
}, true);

function dispatch(command) {
  // Keep the host callback order even if the browser schedules fetches on
  // separate connections. The child has neither this function nor the slot.
  const next = previous.then(async () => {
    const response = await fetch('/driver', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(command),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error);
    return data.value;
  });
  previous = next.catch(error => failures.push(String(error)));
  return next;
}

function deliver(replies, payload) {
  for (const reply of replies) {
    const target = mounts.get(reply.slot);
    const message = reply.withPayload ? { ...reply.message, payload } : reply.message;
    if (target.frame.send(message)) target.trace.replies.push(reply.message);
  }
}

function mount(options) {
  const { slot, srcdoc, hold, manual, deny, fail, shadow } = options;
  const trace = { hellos: 0, accepted: false, messages: [], replies: [], closed: [] };
  let resume;
  const gate = hold ? new Promise(resolve => { resume = resolve; }) : null;

  const root = document.querySelector('main');
  let container = root;
  for (let level = 0; level < shadow; level++) {
    container = container.attachShadow({ mode: 'open' }).appendChild(document.createElement('section'));
  }
  const frame = mountNapplet(container, srcdoc, {
    onUnroutedMessage: observers.get(options.observer),
    async onHello() {
      trace.hellos++;
      if (gate) await gate;
      if (fail === 'hello') throw new Error('Host declined admission');
      if (deny || slot < 0) return false;
      trace.accepted = await dispatch({ op: 'hello', slot });
      return trace.accepted;
    },
    onMessage(message) {
      if (fail === 'message') throw new Error('Host failed dispatch');
      if (options.typedIncLimit && message.type.startsWith('inc.')) {
        const { envelope, payload, payloadBytes } = prepareIncMessage(message, options.typedIncLimit);
        trace.messages.push(envelope);
        const request = { op: 'message', slot, message: envelope };
        if (payload !== undefined) request.payloadBytes = payloadBytes;
        return dispatch(request).then(replies => deliver(replies, payload));
      }
      trace.messages.push(message);
      if (manual) return;
      return dispatch({ op: 'message', slot, message }).then(deliver);
    },
    async onClose(reason) {
      trace.closed.push(reason);
      if (slot < 0) return;
      const { retired, replies } = await dispatch({ op: 'close', slot });
      trace.retired = retired;
      deliver(replies);
    },
  });
  frame.iframe.dataset.slot = slot;
  mounts.set(slot, { frame, trace, resume, source: frame.iframe.contentWindow, events: [] });
}

function inspect(slot) {
  const { trace, events } = mounts.get(slot);
  const windowMessages = events.map(event => ({
    data: event.data,
    ports: event.ports.length,
    closed: event.ports.filter(port => closedPorts.has(port)).length,
  }));
  return { ...trace, windowMessages };
}

async function finish() {
  for (const { frame } of mounts.values()) frame.destroy();
  await previous;
  return failures;
}

window.harness = { mount, mounts, observers, inspect, finish, violations, closedPorts };

// Trusted parent module. Keep native APIs on this side of the sandbox.
const claimed = new WeakSet();
const protectedDocuments = new WeakSet();
const maxWaiting = 1024;

/** Enforce the NIP-5D navigation policy on the whole embedding page. */
export function installNappletFramePolicy(doc = document) {
  if (!doc.head || !doc.defaultView) {
    throw new Error("Kehto needs a live host document with a head");
  }
  if (protectedDocuments.has(doc)) return;

  // A pre-existing meta might have been edited after parsing. Browsers
  // ignore those edits, so append a fresh enforcing policy once.
  const meta = doc.createElement("meta");
  meta.httpEquiv = "Content-Security-Policy";
  meta.content = "frame-src 'none'";
  doc.head.append(meta);
  if (!meta.isConnected || meta.parentNode !== doc.head) {
    throw new Error("Could not install the host frame policy");
  }
  protectedDocuments.add(doc);
}

function closeTransferred(ports) {
  for (const port of ports) {
    if (!claimed.has(port)) port.close();
  }
}

function isEnvelope(data) {
  return data !== null && typeof data === "object" && !Array.isArray(data)
    && typeof data.type === "string";
}

// NAP-UPLOAD sends a Blob/ArrayBuffer by structured clone. Only trusted
// native IPC receives an array. Reject arrays supplied by napplet scripts.
async function forNative(message) {
  if (message.type !== "upload.upload" || !message.request) return message;
  const { request } = message;
  const { data } = request;
  let bytes = data;
  if (data instanceof Blob) {
    bytes = await data.arrayBuffer();
    if (request.mimeType === undefined && data.type) request.mimeType = data.type;
  }
  request.data = bytes instanceof ArrayBuffer ? Array.from(new Uint8Array(bytes)) : null;
  return message;
}

/**
 * Mount the exact srcdoc prepared by the Rust shell. The caller must pass
 * the trusted parent a separate set of callbacks for each prepared frame.
 * onHello binds its Rust FrameId. A false result or rejection retires it.
 * onMessage sees only the bound port's envelopes. onClose retires the
 * Rust session once, including on host-initiated destroy or removal.
 */
export function mountNapplet(container, srcdoc, { onHello, onMessage, onClose }) {
  const doc = container.ownerDocument;
  if (!container.isConnected || doc !== document || typeof srcdoc !== "string"
    || !srcdoc || ![onHello, onMessage, onClose].every(fn => typeof fn === "function")) {
    throw new TypeError("Expected a live container, prepared srcdoc and lifecycle callbacks");
  }
  installNappletFramePolicy(doc);
  const iframe = doc.createElement("iframe");
  iframe.setAttribute("sandbox", "allow-scripts");
  iframe.setAttribute("allow", "gamepad 'none'; hid 'none'; usb 'none'; serial 'none'; bluetooth 'none'");
  iframe.referrerPolicy = "no-referrer";
  iframe.title = "Napplet";

  let source;
  let port;
  let loadSeen = false;
  let closed = false;
  let admitted = false;
  let delivering = false;
  const waiting = [];
  const removal = new MutationObserver(() => {
    if (!iframe.isConnected || iframe.contentWindow !== source) retire("host");
  });

  function retire(reason) {
    if (closed) return;
    closed = true;
    waiting.length = 0;
    removal.disconnect();
    window.removeEventListener("message", handoff);
    window.removeEventListener("pagehide", destroy);
    iframe.removeEventListener("load", loaded);
    if (port) {
      port.removeEventListener("message", receive);
      port.removeEventListener("messageerror", lost);
      port.removeEventListener("close", lost);
      port.close();
    }
    iframe.remove();
    onClose(reason);
  }

  function live() {
    if (closed) return false;
    if (!iframe.isConnected || !source || iframe.contentWindow !== source) {
      retire("host");
    } else if (source.length > 0) {
      retire("nested-context");
    }
    return !closed;
  }

  function destroy() { retire("host"); }
  function lost() { retire("port-closed"); }
  function failed() { retire("host-error"); }
  function loaded() {
    if (loadSeen) retire("second-load");
    else if (live()) loadSeen = true;
  }

  async function handoff(event) {
    if (closed || !source || event.source !== source) return;
    const hello = event.data?.type === "napplet.hello";
    if (!hello || port || event.ports.length !== 1 || claimed.has(event.ports[0])) {
      closeTransferred(event.ports);
      if (!hello) retire("window-message");
      else retire(port ? "second-hello" : "invalid-hello");
      return;
    }
    if (!live()) {
      closeTransferred(event.ports);
      return;
    }
    port = event.ports[0];
    claimed.add(port);
    port.addEventListener("message", receive);
    port.addEventListener("messageerror", lost);
    port.addEventListener("close", lost);
    port.start();
    try {
      if (await onHello() === false) return failed();
      if (!live()) return;
      admitted = true;
      deliver();
    } catch {
      failed();
    }
  }

  function receive(event) {
    if (event.ports.length) closeTransferred(event.ports);
    if (!live() || event.currentTarget !== port || !isEnvelope(event.data)) return;
    if (waiting.length >= maxWaiting) return retire("deferred-overflow");
    waiting.push(event.data);
    deliver();
  }

  // Start operations in order without waiting for replies. A cancellation
  // must be able to reach Rust while its original operation is in flight.
  async function deliver() {
    if (!admitted || delivering) return;
    delivering = true;
    try {
      while (waiting.length) {
        const message = await forNative(waiting.shift());
        if (!live()) break;
        Promise.resolve(onMessage(message)).catch(failed);
      }
    } catch {
      failed();
    } finally {
      delivering = false;
    }
  }

  function send(message) {
    if (!admitted || !live() || !isEnvelope(message)) return false;
    port.postMessage(message);
    return true;
  }

  window.addEventListener("message", handoff);
  window.addEventListener("pagehide", destroy);
  iframe.addEventListener("load", loaded);
  try {
    iframe.srcdoc = srcdoc;
    container.append(iframe);
    source = iframe.contentWindow;
    if (!source) throw new Error("The browser could not create the napplet frame");
    removal.observe(doc, { childList: true, subtree: true });
    const root = container.getRootNode();
    if (root !== doc) removal.observe(root, { childList: true, subtree: true });
    return Object.freeze({ iframe, send, destroy });
  } catch (error) {
    failed();
    throw error;
  }
}

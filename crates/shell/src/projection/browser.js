// Trusted parent module. Keep native APIs on this side of the sandbox.
const claimed = new WeakSet();
const protectedDocuments = new WeakSet();
const registeredWindows = new WeakSet();
const observers = new Map();
const maxWaiting = 1024;
export const NAPPLET_FRAME_POLICY = "frame-src 'none'";
export const NAPPLET_REFERRER_POLICY = "no-referrer";

// Inspect the source before a handoff handler can retire it. A mounted
// sibling's messages are never diagnostics, even if it has no observer.
function reportUnrouted(event) {
  if (registeredWindows.has(event.source)) return;
  const type = typeof event.data?.type === "string" ? event.data.type : undefined;
  const reason = event.source ? "unregistered-window" : "no-source-window";
  const info = Object.freeze({ type, origin: event.origin, reason });
  for (const observe of [...observers.keys()]) notifyObserver(observe, info);
}

async function notifyObserver(observe, info) {
  try {
    await observe(info);
  } catch {
    // Diagnostics are independent of routing and of other observers.
  }
}

function registerWindow(source, observe) {
  registeredWindows.add(source);
  if (typeof observe !== "function") return;
  observers.set(observe, (observers.get(observe) ?? 0) + 1);
  window.addEventListener("message", reportUnrouted, true);
}

function unregisterWindow(source, observe) {
  if (!registeredWindows.delete(source) || !observers.has(observe)) return;
  const remaining = observers.get(observe) - 1;
  if (remaining) observers.set(observe, remaining);
  else observers.delete(observe);
  if (!observers.size) window.removeEventListener("message", reportUnrouted, true);
}

/** Inspect head metadata only. CSP response headers are invisible to the DOM. */
export function hasNappletFramePolicy(doc = document) {
  const selector = ':root > head > meta[http-equiv="Content-Security-Policy" i]';
  return [...doc.querySelectorAll(selector)].some(meta => meta.content.split(",").some(policy => {
    // Within a single policy the first occurrence of a directive wins.
    for (const directive of policy.split(";")) {
      const [name, ...sources] = directive.toLowerCase().split(/[\t\n\f\r ]+/).filter(Boolean);
      if (name === "frame-src") return sources.length === 1 && sources[0] === "'none'";
    }
    return false;
  }));
}

/** Require a navigation lock declaration and enforce it on live pages. */
export function assertNappletFramePolicy(doc = document) {
  if (!doc || !hasNappletFramePolicy(doc)) {
    throw new Error("Missing frame-src lock. Call installNappletFramePolicy before creating a frame.");
  }
  if (doc.defaultView) installNappletFramePolicy(doc);
}

/** Preserve unrelated Permissions Policy entries in a host-owned iframe. */
export function denyNappletControllerAccess(frame) {
  const features = ["gamepad", "hid", "usb"];
  const entries = (frame.getAttribute("allow") ?? "").split(";").map(entry => entry.trim());
  const remaining = entries.filter(entry => entry && !features.includes(entry.split(/\s/)[0]));
  frame.setAttribute("allow", remaining.concat(features.map(name => name + " 'none'")).join("; "));
}

/** Set before assigning srcdoc. Also set the host document's referrer policy. */
export function denyNappletReferrer(frame) {
  frame.setAttribute("referrerpolicy", NAPPLET_REFERRER_POLICY);
}

/** Whether the host-owned frame suppresses its referrer. */
export function hasNappletReferrerPolicy(frame) {
  return frame.getAttribute("referrerpolicy")?.trim().toLowerCase() === NAPPLET_REFERRER_POLICY;
}

/** Inspect the referrer meta only. Response headers are invisible to the DOM. */
export function hasNappletReferrerPolicyMeta(doc = document) {
  return [...doc.querySelectorAll('meta[name="referrer" i]')]
    .some(meta => meta.content.trim().toLowerCase() === NAPPLET_REFERRER_POLICY);
}

// Recheck with the exact engine that will render this document. Parse in
// a detached document with no browsing context or custom element registry.
// The fragment is inspected in place and never inserted into a document.
function inspectMarkup(html, doc) {
  const result = { frame: false, hint: false };
  if (typeof html !== "string") return result;
  const inert = doc.implementation.createHTMLDocument("");
  const range = inert.createRange();
  range.selectNodeContents(inert.body);
  const pending = [range.createContextualFragment(html)];
  const selector = "iframe,frame,frameset,object,embed,portal,fencedframe,link,template";
  while (pending.length) {
    for (const node of pending.pop().querySelectorAll(selector)) {
      if (node.localName === "template") {
        if (node.content) pending.push(node.content);
      } else if (node.localName === "link") {
        const rel = node.getAttribute("rel") ?? "";
        if (/(?:^|[\t\n\f\r ])(?:dns-prefetch|preconnect|prerender)(?:[\t\n\f\r ]|$)/i.test(rel)) {
          result.hint = true;
        }
      } else if (node.namespaceURI === "http://www.w3.org/1999/xhtml") {
        result.frame = true;
      }
    }
  }
  return result;
}

function rejectFrame(found) {
  if (found) throw new TypeError("Napplet markup declares a nested browsing context");
}

function rejectHint(found) {
  if (found) throw new TypeError("Napplet markup declares a prohibited resource hint");
}

/** Whether the browser would parse a nested frame in the supplied markup. */
export function nappletMarkupHasFrame(html, doc = document) {
  return inspectMarkup(html, doc).frame;
}

/** Whether a link relation can initiate a request outside the child CSP. */
export function nappletMarkupHasResourceHint(html, doc = document) {
  return inspectMarkup(html, doc).hint;
}

/** Refuse an authored nested browsing context before assigning srcdoc. */
export function assertNappletHasNoFrame(html, doc = document) {
  rejectFrame(nappletMarkupHasFrame(html, doc));
}

/** Refuse a preconnect, prerender or DNS-prefetch link before assigning srcdoc. */
export function assertNappletHasNoResourceHint(html, doc = document) {
  rejectHint(nappletMarkupHasResourceHint(html, doc));
}

/** Enforce the NIP-5D navigation policy on the whole embedding page. */
export function installNappletFramePolicy(doc = document) {
  if (!doc.head || !doc.defaultView) {
    throw new Error("Kehto needs a live host document with a head");
  }
  if (protectedDocuments.has(doc) && hasNappletFramePolicy(doc)) return;

  // A pre-existing meta might have been edited after parsing. Browsers
  // ignore those edits, so append a fresh enforcing policy once.
  const meta = doc.createElement("meta");
  meta.httpEquiv = "Content-Security-Policy";
  meta.content = NAPPLET_FRAME_POLICY;
  doc.head.append(meta);
  if (!meta.isConnected || meta.parentNode !== doc.head || !hasNappletFramePolicy(doc)) {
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

function createFrame(doc, srcdoc) {
  installNappletFramePolicy(doc);
  const scan = inspectMarkup(srcdoc, doc);
  rejectFrame(scan.frame);
  rejectHint(scan.hint);
  const iframe = doc.createElement("iframe");
  iframe.setAttribute("sandbox", "allow-scripts");
  iframe.setAttribute("allow", "serial 'none'; bluetooth 'none'");
  denyNappletControllerAccess(iframe);
  denyNappletReferrer(iframe);
  iframe.title = "Napplet";
  return iframe;
}

/**
 * Mount the exact srcdoc prepared by the Rust shell. The caller must pass
 * the trusted parent a separate set of callbacks for each prepared frame.
 * onHello binds its Rust FrameId. A false result or rejection retires it.
 * onMessage sees only the bound port's envelopes. onClose retires the
 * Rust session once, including on host-initiated destroy or removal.
 * flow optionally binds the local FLOW service to this exact registration.
 * onUnroutedMessage optionally observes type, origin and reason for messages
 * outside all active mounts. A shared observer receives each event once.
 */
export function mountNapplet(container, srcdoc, options) {
  const { onHello, onMessage, onClose, onUnroutedMessage, flow } = options;
  const doc = container.ownerDocument;
  if (!container.isConnected || doc !== document || typeof srcdoc !== "string"
    || !srcdoc || ![onHello, onMessage, onClose].every(fn => typeof fn === "function")) {
    throw new TypeError("Expected a live container, prepared srcdoc and lifecycle callbacks");
  }
  let iframe;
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
    if (admitted) flow?.disconnect(reason === "host-error" || reason === "port-closed" ? "failed" : "revoked");
    waiting.length = 0;
    unregisterWindow(source, onUnroutedMessage);
    removal.disconnect();
    window.removeEventListener("message", handoff);
    window.removeEventListener("pagehide", destroy);
    iframe?.removeEventListener("load", loaded);
    if (port) {
      port.removeEventListener("message", receive);
      port.removeEventListener("messageerror", lost);
      port.removeEventListener("close", lost);
      port.close();
    }
    iframe?.remove();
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
      flow?.connect(sendFlow);
      admitted = true;
      deliver();
    } catch {
      failed();
    }
  }

  function receive(event) {
    const attachments = event.ports.length;
    if (attachments) closeTransferred(event.ports);
    if (!live() || event.currentTarget !== port || !isEnvelope(event.data)) return;
    if (event.data.type.startsWith("flow.")) {
      // FLOW inspects the actual payload. An embedded port is invalid,
      // while unused attachments have already been retired above.
      if (admitted) flow?.receive(event.data);
      return;
    }
    if (attachments) return;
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

  function sendFlow(message, transfer) {
    if (!admitted || !(closed && message.type === "flow.closed") && !live()) return false;
    port.postMessage(message, transfer);
    return true;
  }

  function send(message) {
    if (!admitted || !live() || !isEnvelope(message) || message.type.startsWith("flow.")) return false;
    port.postMessage(message);
    return true;
  }

  try {
    iframe = createFrame(doc, srcdoc);
    window.addEventListener("message", handoff);
    window.addEventListener("pagehide", destroy);
    iframe.addEventListener("load", loaded);
    iframe.srcdoc = srcdoc;
    container.append(iframe);
    source = iframe.contentWindow;
    if (!source) throw new Error("The browser could not create the napplet frame");
    registerWindow(source, onUnroutedMessage);
    // Mutation records stop at shadow boundaries. Observe every containing
    // tree so removing an intermediate web component also retires the port.
    for (let root = container.getRootNode(); ; root = root.host.getRootNode()) {
      removal.observe(root, { childList: true, subtree: true });
      if (root === doc) break;
    }
    return Object.freeze({ iframe, send, destroy });
  } catch (error) {
    failed();
    throw error;
  }
}

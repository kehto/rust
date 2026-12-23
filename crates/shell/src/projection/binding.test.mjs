// Run the same script injected before authored code, on real MessagePorts.
// DOM, navigation and parent-window authority are covered in tests/browser.
import assert from "node:assert/strict";
import { on } from "node:events";
import { readFileSync } from "node:fs";
import test from "node:test";
import { compileFunction } from "node:vm";

const template = readFileSync(new URL("./vendor/prelude.html", import.meta.url), "utf8");
const { bindings } = JSON.parse(readFileSync(new URL("../../tests/projection-vectors.json", import.meta.url)));
const timeout = { timeout: 5000 };

function endpoint(t, domains, options = { intentOverInc: true }, scheduler) {
  const script = template.slice(template.indexOf(">") + 1, template.lastIndexOf("</script>"))
    .replace('["__KEHTO_DOMAINS__"]', JSON.stringify(domains))
    .replace("/*__KEHTO_FLOW__*/null", () => domains.includes("flow")
      ? readFileSync(new URL("./vendor/flow.js", import.meta.url), "utf8") : "null")
    .replace('{"intentOverInc":true}', JSON.stringify(options));
  const warnings = [];
  let port;
  let queue;
  let guestPort;
  function channel() {
    const pair = new MessageChannel();
    guestPort = pair.port1;
    return pair;
  }
  const window = {
    setTimeout, crypto, MessageChannel: channel,
    ...(scheduler ? { scheduler } : {}),
    document: { implementation: { createHTMLDocument: () => ({}) } },
    parent: {
      postMessage(message, origin, ports) {
        assert.equal(port, undefined);
        assert.deepEqual(message, { type: "napplet.hello" });
        assert.equal(origin, "*");
        assert.equal(ports.length, 1);
        [port] = ports;
        queue = on(port, "message");
        t.after(() => {
          queue.return();
          port.close();
        });
      },
    },
  };
  const diagnostics = { warn: line => warnings.push(line), error: assert.fail };
  compileFunction(script, ["window", "console"])(window, diagnostics);
  const api = window.napplet;
  const send = port.postMessage.bind(port);
  async function read(type) {
    const { value: [message] } = await queue.next();
    assert.equal(message.type, type);
    return message;
  }
  // Request a reply so that prior pushes have run before inspecting callbacks.
  async function flush() {
    const pending = api.theme.get();
    const { id } = await read("theme.get");
    send({ type: "theme.get.result", id, theme: { mode: "light" } });
    assert.deepEqual(await pending, { mode: "light" });
  }
  return {
    window, api, read, send, flush, warnings,
    loseFlowPort: () => guestPort.dispatchEvent(new MessageEvent("messageerror")),
    retireFlowPort: type => guestPort.dispatchEvent(new Event(type)),
  };
}

test("all web operations and their arities are present in the shipped binding", timeout, t => {
  const { api, warnings } = endpoint(t, Object.keys(bindings));
  function compare(actual, expected) {
    assert.deepEqual(Object.keys(actual), Object.keys(expected));
    for (const [key, shape] of Object.entries(expected)) {
      const value = actual[key];
      if (typeof shape === "object") compare(value, shape);
      else if (typeof shape === "number") {
        assert.equal(typeof value, "function", key);
        assert.equal(value.length, shape, key);
      } else {
        assert.equal(Array.isArray(value) ? "array" : typeof value, shape, key);
      }
    }
  }
  compare(api, bindings);
  assert.deepEqual(warnings, []);
});

test("supports is local and only the first valid shell.init resolves readiness", timeout, async t => {
  const { window, api, read, send, flush } = endpoint(t, ["shell", "theme"]);
  assert.deepEqual(await read("shell.ready"), { type: "shell.ready" });
  const shell = api.shell;
  assert.equal(shell.supports("theme"), true);
  assert.equal(shell.supports("relay"), false);
  assert.equal(shell.supports("toString"), false);
  window.napplet = { relay: {}, shell: {}, theme: {} };
  assert.equal(window.napplet.shell, shell);
  assert.equal(shell.supports("relay"), false);
  const ready = [];
  shell.onReady(env => ready.push(env));
  send({ type: "shell.init", capabilities: {} });
  await flush();
  assert.deepEqual(ready, []);
  const environment = { capabilities: { domains: ["theme"] }, services: ["theme"] };
  send({ type: "shell.init", ...environment });
  send({ type: "shell.init", capabilities: { domains: ["relay"] } });
  await flush();
  assert.deepEqual(await shell.ready(), environment);
  assert.deepEqual(ready, [environment]);
  assert.equal(Object.isFrozen(shell.services), true);
  assert.equal(shell.supports("relay"), false);
  shell.onReady(env => ready.push(env));
  assert.equal(ready[1], ready[0]);
});

test("a shell-less binding correlates responses and routes a relay hint once", timeout, async t => {
  const { api, read, send, flush } = endpoint(t, ["theme", "relay"]);
  assert.equal(api.shell, undefined);
  const theme = api.theme.get();
  const { id } = await read("theme.get");
  send({ type: "theme.get.result", id: id + "-old", theme: {} });
  send({ type: "theme.get.error", id, error: "permission denied" });
  await assert.rejects(theme, /permission denied/);
  const hints = { relay: "wss://relay.example.test" };
  const eose = [];
  const sub = api.relay.subscribe({ kinds: [1] }, assert.fail, () => eose.push(true), hints);
  const message = await read("relay.subscribe");
  assert.deepEqual(message.filters, [{ kinds: [1] }]);
  assert.equal(message.relay, hints.relay);
  send({ type: "relay.eose", subId: message.subId });
  await flush();
  sub.close();
  sub.close();
  assert.equal((await read("relay.close")).subId, message.subId);
  send({ type: "relay.eose", subId: message.subId });
  await flush();
  assert.deepEqual(eose, [true]);
});

test("binding methods fix their own wire operation and correlation ID", timeout, async t => {
  const { api, send, read } = endpoint(t, ["notify", "config", "dm"]);
  const extra = { type: "theme.get", id: "injected" };
  const pending = api.notify.send({ ...extra, title: "Mail" });
  const notice = await read("notify.send");
  assert.notEqual(notice.id, extra.id);
  assert.equal(notice.title, "Mail");
  send({ type: "notify.send.result", id: notice.id, notificationId: "n1" });
  assert.deepEqual(await pending, { notificationId: "n1" });
  api.notify.registerChannel({ type: extra.type, channelId: "mail", label: "Mail" });
  assert.deepEqual(await read("notify.channel.register"),
    { type: "notify.channel.register", channelId: "mail", label: "Mail" });
  api.config.openSettings({ type: extra.type, section: "notifications" });
  assert.deepEqual(await read("config.openSettings"),
    { type: "config.openSettings", section: "notifications" });
  const conversations = api.dm.conversations(extra);
  const query = await read("dm.conversations");
  assert.notEqual(query.id, extra.id);
  send({ type: "dm.conversations.result", id: query.id, conversations: [] });
  assert.deepEqual(await conversations, { conversations: [] });
});

test("INC transposes convention queries and validates complete payloads before posting", timeout, async t => {
  const { api: { inc }, read, flush } = endpoint(t, ["inc", "theme"]);
  inc.emit("napplet:feed/open?tag=a+b&item=%23hello");
  assert.deepEqual(await read("inc.emit"), {
    type: "inc.emit", topic: "napplet:feed/open", payload: { tag: "a+b", item: "#hello" },
  });
  assert.throws(() => inc.emit("napplet:feed/open#section"), TypeError);
  assert.throws(() => inc.emit("napplet:feed/open?k=1&%6b=2"), TypeError);
  assert.throws(() => inc.emit("napplet:feed/open?k=1", {}), TypeError);
  assert.throws(() => inc.on("napplet:feed/open?k=1", assert.fail), TypeError);
  const cycle = {};
  cycle.self = cycle;
  const sparse = Object.assign(new Array(1), { named: "lost in JSON" });
  let deep = true;
  for (let i = 0; i < 121; i++) deep = [deep];
  for (const value of [
    cycle, NaN, 1n, new Date(), new Array(2), [undefined], { bad: Infinity },
    sparse, deep, "\ud800", { "\udfff": true },
  ]) {
    assert.throws(() => inc.emit("feed", value), TypeError);
  }
  // UTF-8 bytes plus the two JSON quotes, including a multi-byte code point.
  assert.throws(() => inc.emit("feed", "🍎".repeat(262144)), RangeError);
  const limit = "x".repeat(1048574);
  inc.emit("feed", limit);
  assert.equal((await read("inc.emit")).payload, limit);
  const original = { value: [1, null, false, "item"] };
  inc.emit("feed", original);
  original.value.length = 0;
  assert.deepEqual((await read("inc.emit")).payload, { value: [1, null, false, "item"] });
  await flush();
});

test("INC registrations with the same callback close independently", timeout, async t => {
  const { api: { inc }, send, read, flush } = endpoint(t, ["inc", "theme"]);
  const received = [];
  const callback = event => received.push(event);
  const first = inc.on("feed", callback);
  const second = inc.on("feed", callback);
  const { id, topic } = await read("inc.subscribe");
  send({ type: "inc.subscribe.result", id });
  const event = { topic, sender: "writer", payload: [true] };
  send({ type: "inc.event", ...event });
  await flush();
  first.close();
  first.close();
  send({ type: "inc.event", ...event });
  await flush();
  second.close();
  assert.deepEqual(await read("inc.unsubscribe"), { type: "inc.unsubscribe", topic });
  send({ type: "inc.event", ...event });
  await flush();
  assert.deepEqual(received, [event, event, event]);
});

test("INC retains opened, buffered and terminal records and closes an overflowing channel", timeout, async t => {
  const { api: { inc }, send, read, flush } = endpoint(t, ["inc", "theme"]);
  const channelId = "target-1";
  send({ type: "inc.channel.opened", channelId, peer: "writer" });
  for (let payload = 0; payload < 33; payload++) {
    send({ type: "inc.channel.event", channelId, sender: "writer", payload });
  }
  assert.deepEqual(await read("inc.channel.close"), { type: "inc.channel.close", channelId });
  send({ type: "inc.channel.closed", channelId, reason: "closed" });
  await flush();
  const handles = [];
  inc.channel.onOpened(handle => handles.push(handle));
  const [handle] = handles;
  assert.equal(handle.id, channelId);
  assert.equal(handle.peer, "writer");
  const messages = [];
  handle.on(event => messages.push(event.payload));
  assert.deepEqual(messages, Array.from({ length: 32 }, (_, i) => i));
  const closed = [];
  handle.onClosed(record => closed.push(record));
  assert.deepEqual(closed, [{ channelId, reason: "buffer overflow" }]);
  handle.close();
  handle.emit("no late delivery");
  await flush();
});

test("the legacy CVM selector warns once and sends the canonical selector", timeout, async t => {
  const { api, warnings, send, read } = endpoint(t, ["cvm"]);
  const selector = { family: "private-family" };
  for (const input of [selector, selector.family, selector.family]) {
    const pending = api.cvm.registry.has(input);
    const message = await read("cvm.registry.has");
    assert.deepEqual(message.selector, selector);
    send({ type: "cvm.registry.has.result", id: message.id, has: true });
    assert.equal(await pending, true);
    if (input === selector) assert.deepEqual(warnings, []);
  }
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /KEHTO_CVM_FAMILY_SELECTOR.*\{ family \}.*\{ schemaHash \}.*once per iframe/);
  assert.doesNotMatch(warnings[0], /private-family/);
});

const request = { archetype: "feed", action: "open", convention: "napplet:feed/open" };
const payload = { tag: "private+query" };

test("object-form invoke and open normalize to the URI operation and share a warning", timeout, async t => {
  const { api: { intent }, warnings, read, send } = endpoint(t, ["intent"]);
  const invoke = async pending => {
    const message = await read("intent.invoke");
    assert.deepEqual(message.request, { ...request, payload });
    const result = { ok: false, error: "no handler" };
    send({ type: "intent.invoke.result", id: message.id, result });
    assert.deepEqual(await pending, result);
  };
  await invoke(intent.invoke("napplet:feed/open?tag=private+query"));
  await invoke(intent.open(request.convention, { payload }));
  assert.deepEqual(warnings, []);
  await invoke(intent.invoke({ ...request, payload }));
  await invoke(intent.open("feed", payload));
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /KEHTO_COMPAT_INTENT_OBJECT_INVOKE.*intent.invoke\(uri, options\).*once per napplet/);
  assert.doesNotMatch(warnings[0], /private\+query/);
});

test("canonical intent delivery buffers until registration and wins over the legacy listener", timeout, async t => {
  const { api, warnings, read, send, flush } = endpoint(t, ["intent", "inc", "theme"]);
  const delivery = { ...request, sender: "writer", payload };
  const push = { type: "intent.deliver", delivery };
  send(push);
  await flush();
  const canonical = [];
  const subscription = api.intent.onDelivery(item => canonical.push(item));
  assert.deepEqual(canonical, [delivery]);
  const legacy = [];
  const listener = api.inc.on(request.convention, item => legacy.push(item));
  const { id } = await read("inc.subscribe");
  send({ type: "inc.subscribe.result", id });
  send(push);
  await flush();
  assert.deepEqual(canonical, [delivery, delivery]);
  assert.deepEqual(legacy, []);
  assert.deepEqual(warnings, []);
  subscription.close();
  send(push);
  send(push);
  await flush();
  const event = { topic: request.convention, sender: "writer", payload };
  assert.deepEqual(legacy, [event, event]);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /KEHTO_COMPAT_INTENT_INC.*intent.onDelivery.*once per iframe/);
  assert.doesNotMatch(warnings[0], /writer|private\+query/);
  listener.close();
  await read("inc.unsubscribe");
  // A delivery already consumed by the compatibility handler is not replayed.
  api.intent.onDelivery(item => canonical.push(item));
  assert.equal(canonical.length, 2);
});

test("strict intent mode buffers for onDelivery and leaves ordinary INC alone", timeout, async t => {
  const { api, warnings, read, send, flush } =
    endpoint(t, ["inc", "intent", "theme"], { intentOverInc: false });
  const messages = [];
  api.inc.on(request.convention, message => messages.push(message));
  const { id } = await read("inc.subscribe");
  send({ type: "inc.subscribe.result", id });
  const delivery = { ...request, sender: "writer", payload };
  send({ type: "intent.deliver", delivery });
  const event = { topic: request.convention, sender: "writer" };
  send({ type: "inc.event", ...event });
  await flush();
  assert.deepEqual(messages, [event]);
  const canonical = [];
  api.intent.onDelivery(item => canonical.push(item));
  assert.deepEqual(canonical, [delivery]);
  assert.deepEqual(warnings, []);
});

test("media uses object commands and issues one warning per legacy call shape", timeout, async t => {
  const { api: { media }, warnings, read, send, flush } = endpoint(t, ["media", "theme"]);
  const sessionId = "private-session";
  const owner = "napplet";
  const created = media.createSession({ owner });
  const { id } = await read("media.session.create");
  send({ type: "media.session.create.result", id, sessionId, owner });
  assert.deepEqual(await created, { sessionId, owner });
  const command = { action: "seek", value: 42, reason: "user" };
  const message = { type: "media.command", sessionId, ...command };
  const canonical = [];
  media.onCommand(sessionId, item => canonical.push(item));
  media.command(sessionId, command);
  assert.deepEqual(await read("media.command"), message);
  assert.deepEqual(warnings, []);
  const legacy = [];
  for (let i = 0; i < 2; i++) {
    media.sendCommand(sessionId, command.action, command.value, command.reason);
    assert.deepEqual(await read("media.command"), message);
    media.onCommand(sessionId, (action, value, reason) => legacy.push({ action, value, reason }));
  }
  assert.equal(warnings.length, 2);
  assert.match(warnings[0], /KEHTO-MEDIA-SEND-COMMAND.*media.command\(sessionId.*once per endpoint/);
  assert.match(warnings[1], /KEHTO-MEDIA-COMMAND-CALLBACK.*media.onCommand\(sessionId.*once per endpoint/);
  assert.doesNotMatch(warnings.join(" "), /private-session/);
  send(message);
  send({ type: "media.session.ended", sessionId, reason: "destroyed" });
  send(message);
  await flush();
  assert.deepEqual(canonical, [command]);
  assert.deepEqual(legacy, [command, command]);
  const ended = [];
  media.onEnded(sessionId, result => ended.push(result));
  assert.deepEqual(ended, [{ sessionId, reason: "destroyed" }]);
  media.command(sessionId, command);
  await flush();
});

test("only granted FLOW listens on the existing port and moves a typed reply", timeout, async t => {
  assert.equal(endpoint(t, ["theme"]).api.flow, undefined);
  const { api, read, send, flush } = endpoint(t, ["flow", "theme"]);
  assert.deepEqual(Object.keys(api.flow), ["onOpened"]);
  const flowId = "processor";
  const opening = new Promise(resolve => api.flow.onOpened(resolve));
  send({ type: "flow.opened", flowId, format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
  const handle = await opening;
  const work = new Promise(resolve => handle.onPull(resolve));
  const source = new Uint16Array([0xffff, 0x7ffe, 0x88]);
  send({ type: "flow.pull", flowId, id: "p", start: 5, length: 1,
    payload: source.subarray(1, 2) }, [source.buffer]);
  assert.equal(source.byteLength, 0);
  const { id, payload } = await work;
  assert.equal(handle.reply(id, payload, { transfer: [payload.buffer] }), true);
  assert.equal(payload.byteLength, 0);
  const result = await read("flow.pull.result");
  assert.equal(result.flowId, flowId);
  assert.equal(result.payload.byteOffset, 2);
  assert.deepEqual([...new Uint16Array(result.payload.buffer)], [0xffff, 0x7ffe, 0x88]);
  const closed = new Promise(resolve => handle.onClosed(resolve));
  send({ type: "flow.closed", flowId, reason: "revoked" });
  assert.equal(await closed, "revoked");
  await flush();
});

test("a port message error retires FLOW without disturbing another granted domain", timeout, async t => {
  const { api, loseFlowPort, send, flush } = endpoint(t, ["flow", "theme"]);
  const opened = new Promise(resolve => api.flow.onOpened(resolve));
  send({ type: "flow.opened", flowId: "pending", format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
  const handle = await opened;
  const pull = new Promise(resolve => handle.onPull(resolve));
  send({ type: "flow.pull", flowId: "pending", id: "pull", start: 0, length: 1, payload: null });
  assert.equal((await pull).id, "pull");
  const closed = [];
  handle.onClosed(reason => closed.push(reason));
  await flush();
  loseFlowPort();
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.deepEqual(closed, ["failed"]);
  handle.onClosed(reason => closed.push(reason));
  assert.deepEqual(closed, ["failed", "failed"]);
  assert.equal(handle.reply("pull", null), false);
  assert.equal(handle.signal("late"), false);

  const prior = endpoint(t, ["flow"]);
  const priorOpened = new Promise(resolve => prior.api.flow.onOpened(resolve));
  prior.send({ type: "flow.opened", flowId: "prior", format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
  const priorHandle = await priorOpened;
  const reasons = [];
  const priorClosed = new Promise(resolve => priorHandle.onClosed(reason => {
    reasons.push(reason);
    resolve(reason);
  }));
  prior.send({ type: "flow.closed", flowId: "prior", reason: "closed" });
  assert.equal(await priorClosed, "closed");
  assert.deepEqual(reasons, ["closed"]);
  prior.loseFlowPort();
  await new Promise(resolve => setTimeout(resolve, 0));
  priorHandle.onClosed(reason => reasons.push(reason));
  assert.deepEqual(reasons, ["closed", "closed"]);
});

test("FLOW loss blocks queued work before its deferred terminal record", timeout, async t => {
  for (const [event, fallback] of [["messageerror", "failed"], ["close", "revoked"]]) {
    const tasks = [];
    const scheduler = { postTask: task => tasks.push(task) };
    const { api, retireFlowPort, send, flush } = endpoint(t, ["flow", "theme"], { intentOverInc: true }, scheduler);
    const handles = [];
    const closed = [];
    api.flow.onOpened(handle => {
      handles.push(handle);
      handle.onClosed(reason => closed.push([handle.flowId, reason]));
    });
    for (const flowId of ["explicit", "waiting"]) {
      send({ type: "flow.opened", flowId, format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
    }
    await new Promise(setImmediate);
    assert.equal(tasks.length, 1);
    tasks.shift()();
    assert.equal(handles.length, 2);

    send({ type: "flow.closed", flowId: "explicit", reason: "overloaded" });
    send({ type: "flow.signal", flowId: "waiting", payload: 1 });
    send({ type: "flow.opened", flowId: "third", format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
    await new Promise(setImmediate);
    assert.equal(tasks.length, 1);
    retireFlowPort(event);

    const buffer = new ArrayBuffer(8);
    assert.equal(handles[1].signal(buffer, { transfer: [buffer] }), false);
    assert.equal(buffer.byteLength, 8);
    send({ type: "flow.signal", flowId: "waiting", payload: 2 });
    send({ type: "flow.opened", flowId: "fourth", format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
    await new Promise(setImmediate);
    assert.equal(tasks.length, 2);
    tasks.shift()();
    tasks.shift()();
    assert.deepEqual(closed, [["explicit", "overloaded"], ["waiting", fallback]]);
    assert.equal(handles.length, 2);
    await flush();
  }
});

test("the bundled FLOW prelude bounds deferred churn and retains terminal reasons", timeout, async t => {
  const tasks = [];
  const scheduler = { postTask: task => tasks.push(task) };
  const { api, read, send } = endpoint(t, ["flow"], { intentOverInc: true }, scheduler);
  const handles = [];
  const closed = [];
  api.flow.onOpened(handle => {
    handles.push(handle);
    handle.onClosed(reason => closed.push([handle.flowId, reason]));
  });
  for (let index = 0; index <= 256; index++) {
    send({ type: "flow.opened", flowId: String(index), format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
  }
  await new Promise(setImmediate);
  assert.equal(tasks.length, 1);
  tasks.shift()();
  assert.equal(handles.length, 256);
  assert.deepEqual(await read("flow.close"), { type: "flow.close", flowId: "256" });

  for (let index = 0; index < 1024; index++) send({ type: "flow.signal", flowId: "0", payload: index });
  send({ type: "flow.closed", flowId: "0", reason: "overloaded" });
  send({ type: "flow.closed", flowId: "1", reason: "failed" });
  for (let index = 0; index <= 256; index++) {
    send({ type: "flow.opened", flowId: "overflow-" + index, format: "example.thumbnail", ticksPerSecond: 25, capacity: 1 });
  }
  send({ type: "flow.closed", flowId: "overflow-0", reason: "revoked" });
  for (let retry = 0; tasks.length === 0 && retry < 10; retry++) await new Promise(setImmediate);
  assert.equal(tasks.length, 1);
  tasks.shift()();
  assert.deepEqual(closed, [["0", "overloaded"], ["1", "failed"]]);
  const late = [];
  handles[0].onClosed(reason => late.push(reason));
  handles[1].onClosed(reason => late.push(reason));
  assert.deepEqual(late, ["overloaded", "failed"]);
  const retired = [];
  for (let index = 0; index < 255; index++) retired.push((await read("flow.close")).flowId);
  assert.equal(retired.includes("overflow-0"), false);
});

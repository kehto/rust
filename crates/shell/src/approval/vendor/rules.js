// Adapted from kehto/web cce65053597a0145130761c2a3689e3a4649d55d (MIT, see vendor/LICENSE)
// packages/firewall/src/permission-rules.ts
var DOMAIN = /^[a-z][a-z0-9-]*$/;
var OPERATION = /^[a-z][a-z0-9-]*\.[A-Za-z0-9][A-Za-z0-9._-]*$/;
var MAX_RULES = 512;
var MAX_NAPPLETS = 256;
var MAX_SUBJECT_LENGTH = 4096;
var MAX_DOCUMENT_LENGTH = 512 * 1024;
function isAction(value) {
  return value === "allow" || value === "ask" || value === "deny";
}
function actionMap(value, key) {
  if (value === void 0) return Object.freeze({});
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new TypeError("Invalid permission rule map");
  const entries = Object.entries(value);
  if (entries.length > MAX_RULES) throw new RangeError("Permission rule limit exceeded");
  const result = {};
  for (const [name, action] of entries) {
    if (!key.test(name) || name.length > 256 || !isAction(action)) throw new TypeError("Invalid permission rule");
    result[name] = action;
  }
  return Object.freeze(result);
}
function scopeSnapshot(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new TypeError("Invalid napplet permission rules");
  const scope = value;
  if (scope.default !== void 0 && !isAction(scope.default)) throw new TypeError("Invalid permission rule");
  return Object.freeze({
    ...scope.default !== void 0 ? { default: scope.default } : {},
    domains: actionMap(scope.domains, DOMAIN),
    operations: actionMap(scope.operations, OPERATION)
  });
}
function subjectText(value) {
  return value.length > 0 && value.length <= MAX_SUBJECT_LENGTH && !/[\u0000-\u001f\u007f]/.test(value);
}
function createPermissionRules(init = {}) {
  if (init.default !== void 0 && !isAction(init.default)) throw new TypeError("Invalid permission rule");
  const napplets = {};
  const entries = Object.entries(init.napplets ?? {});
  if (entries.length > MAX_NAPPLETS) throw new RangeError("Permission rule limit exceeded");
  for (const [subject, scope] of entries) {
    if (!subjectText(subject)) throw new TypeError("Invalid permission rule subject");
    const snapshot = scopeSnapshot(scope);
    const empty = snapshot.default === void 0 && !Object.keys(snapshot.domains).length && !Object.keys(snapshot.operations).length;
    if (!empty) napplets[subject] = snapshot;
  }
  return Object.freeze({
    version: 1,
    default: init.default ?? "ask",
    domains: actionMap(init.domains, DOMAIN),
    operations: actionMap(init.operations, OPERATION),
    napplets: Object.freeze(napplets)
  });
}
function permissionRuleSubject(principal) {
  return principal.kind === "verified" ? principal.manifestKey : `development:${principal.target}`;
}
function resolvePermissionRule(rules, principal, requirement) {
  const operation = requirement.category === "interface" ? void 0 : requirement.operation;
  const napplet = rules.napplets[permissionRuleSubject(principal)];
  const pick = (scope) => {
    if (!scope) return void 0;
    const byOperation = operation !== void 0 && Object.hasOwn(scope.operations, operation) ? scope.operations[operation] : void 0;
    const byDomain = Object.hasOwn(scope.domains, requirement.domain) ? scope.domains[requirement.domain] : void 0;
    return byOperation ?? byDomain ?? scope.default;
  };
  return pick(napplet) ?? pick(rules) ?? rules.default;
}
function withEntry(map, key, action) {
  const next = { ...map };
  if (action === void 0) delete next[key];
  else next[key] = action;
  return next;
}
function setPermissionRule(rules, target, action) {
  if (target.domain !== void 0 && target.operation !== void 0) throw new TypeError("A rule targets a domain or an operation, not both");
  const apply = (scope) => {
    if (target.operation !== void 0) return { ...scope, operations: withEntry(scope.operations, target.operation, action) };
    if (target.domain !== void 0) return { ...scope, domains: withEntry(scope.domains, target.domain, action) };
    const { default: _removed, ...rest } = scope;
    return action === void 0 ? rest : { ...rest, default: action };
  };
  if (target.napplet === void 0) return createPermissionRules(apply(rules));
  const current = rules.napplets[target.napplet] ?? { domains: {}, operations: {} };
  return createPermissionRules({ ...rules, napplets: { ...rules.napplets, [target.napplet]: apply(current) } });
}

// binding:rules
var DEFAULT_RULE_GRANT_PREFIX = "rule:";

// packages/shell/src/browser-approval-format.ts
var LIFETIME_LABELS = Object.freeze({
  once: "Just this once",
  session: "Until it closes",
  persistent: "Always"
});
var RULE_ACTION_LABELS = Object.freeze({
  allow: "Allow",
  ask: "Ask",
  deny: "Block"
});
var OPERATION_LABELS = Object.freeze({
  "link.open": "Open link",
  "keys.registerAction": "Register shortcut",
  "resource.bytes": "Fetch",
  "upload.upload": "Upload to",
  "intent.invoke": "Invoke intent",
  "serial.open": "Open serial port",
  "serial.write": "Write to serial port",
  "webrtc.open": "Open peer connection"
});
var PROMPT_TITLES = Object.freeze({
  "link.open": "Open an external link?",
  "upload.upload": "Upload a file?",
  "intent.invoke": "Hand off to another napplet?"
});
function principalIdentity(principal) {
  return principal.kind === "verified" ? `Verified manifest ${principal.manifestKey}; artifact SHA-256 ${principal.artifactHash}` : `Development target ${principal.target}; artifact SHA-256 ${principal.artifactHash}`;
}
function shorten(value, head = 8, tail = 6) {
  return value.length > head + tail + 1 ? `${value.slice(0, head)}…${value.slice(-tail)}` : value;
}
function principalSummary(principal) {
  const artifact = `artifact ${shorten(principal.artifactHash)}`;
  if (principal.kind === "development") return `${principal.target} · ${artifact}`;
  const parts = principal.manifestKey.split(":");
  const manifest = parts.length >= 3 ? `${parts[1]}:${shorten(parts[2])}${parts.length > 3 ? `:${parts.slice(3).join(":")}` : ""}` : principal.manifestKey;
  return `${manifest} · ${artifact}`;
}
function describeRequirement(requirement) {
  if (requirement.category === "interface") return { action: `Use the ${requirement.domain} interface` };
  const value = requirement.scope.value;
  if (requirement.category === "network" && requirement.operation.startsWith("network.")) {
    return { action: `Connect directly (${requirement.operation.slice("network.".length)})`, target: value };
  }
  const action = OPERATION_LABELS[requirement.operation] ?? requirement.operation;
  if (requirement.category === "network") return { action: `${action} — contact origin`, target: value };
  if (requirement.scope.kind === "directory") return { action: `${action} — folder`, target: value };
  const prefix = `${requirement.domain}:`;
  return { action, target: value.startsWith(prefix) ? value.slice(prefix.length).replace(":", " ") : value };
}
function distinct(values) {
  return [...new Set(values)];
}
var DIRECT = "network.";
function describeRequirements(missing) {
  const rows = [];
  const direct = /* @__PURE__ */ new Map();
  const mediated = /* @__PURE__ */ new Map();
  for (const item of missing) {
    if (item.category !== "network") {
      rows.push(describeRequirement(item));
      continue;
    }
    const byKey = item.operation.startsWith(DIRECT) ? direct : mediated;
    const key = item.operation.startsWith(DIRECT) ? item.scope.value : item.operation;
    const values = byKey.get(key);
    const value = item.operation.startsWith(DIRECT) ? item.operation.slice(DIRECT.length) : item.scope.value;
    if (values) values.push(value);
    else byKey.set(key, [value]);
  }
  for (const [operation, origins] of mediated) {
    const label = OPERATION_LABELS[operation] ?? operation;
    rows.push(origins.length === 1 ? { action: `${label} — contact origin`, target: origins[0] } : { action: `${label} — contact ${origins.length} origins`, targets: Object.freeze([...origins]) });
  }
  return [...rows, ...[...direct].map(([target, directives]) => ({ action: `Connect directly (${distinct(directives).join(", ")})`, target }))];
}
function promptTitle(missing) {
  const operations = distinct(missing.filter((item) => item.category !== "interface").map((item) => item.operation));
  if (operations.length && operations.every((operation) => operation.startsWith(DIRECT))) return "Allow direct network access?";
  if (operations.length === 1) return PROMPT_TITLES[operations[0]] ?? `Allow ${operations[0]}?`;
  if (operations.length > 1) return `Allow ${operations.length} operations?`;
  const domains = distinct(missing.map((item) => item.domain));
  return domains.length === 1 ? `Allow access to ${domains[0]}?` : `Allow access to ${domains.length} interfaces?`;
}
function ruleTargetFor(missing) {
  const domains = distinct(missing.map((item) => item.domain));
  if (domains.length !== 1) return void 0;
  const operations = distinct(missing.filter((item) => item.category !== "interface").map((item) => item.operation));
  if (operations.length === 1 && missing.every((item) => item.category !== "interface")) return { operation: operations[0] };
  return { domain: domains[0] };
}
function isRuleGrant(grant) {
  return grant.id.startsWith(DEFAULT_RULE_GRANT_PREFIX);
}
function groupGrants(grants) {
  const groups = /* @__PURE__ */ new Map();
  for (const grant of grants) {
    const key = `${permissionRuleSubject(grant.principal)}#${grant.principal.artifactHash}`;
    let group = groups.get(key);
    if (!group) groups.set(key, group = { principal: grant.principal, decided: /* @__PURE__ */ new Map(), byRule: [] });
    if (isRuleGrant(grant)) {
      group.byRule.push(grant);
      continue;
    }
    const domain = group.decided.get(grant.permission.domain);
    if (domain) domain.push(grant);
    else group.decided.set(grant.permission.domain, [grant]);
  }
  return [...groups].map(([key, group]) => ({
    key,
    principal: group.principal,
    byRule: group.byRule,
    decided: [...group.decided].map(([domain, list]) => ({ domain, grants: list }))
  }));
}
function parseCapability(text) {
  const value = text.trim();
  if (/^[a-z][a-z0-9-]*$/.test(value)) return { domain: value };
  if (/^[a-z][a-z0-9-]*\.[A-Za-z0-9][A-Za-z0-9._-]*$/.test(value)) return { operation: value };
  return void 0;
}
var RULE_RANK = { deny: 0, ask: 1, allow: 2 };
function flatRules(rules) {
  const flat = /* @__PURE__ */ new Map([["default", rules.default]]);
  const scope = (prefix, value) => {
    if (value.default !== void 0) flat.set(`${prefix}default`, value.default);
    for (const [name, action] of Object.entries(value.domains)) flat.set(`${prefix}domain:${name}`, action);
    for (const [name, action] of Object.entries(value.operations)) flat.set(`${prefix}operation:${name}`, action);
  };
  scope("global:", { domains: rules.domains, operations: rules.operations });
  for (const [subject, value] of Object.entries(rules.napplets)) scope(`napplet:${subject}:`, value);
  return flat;
}
function rulesOnlyLoosened(previous, next) {
  const before = flatRules(previous);
  const after = flatRules(next);
  for (const key of before.keys()) if (!after.has(key)) return false;
  for (const [key, action] of after) {
    const old = before.get(key);
    if (old === void 0 ? action !== "allow" : RULE_RANK[action] < RULE_RANK[old]) return false;
  }
  return true;
}


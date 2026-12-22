// packages/shell/src/browser-approval-dom.ts
function element(document, tag, text, className) {
  const node = document.createElement(tag);
  if (text !== void 0) node.textContent = text;
  if (className) node.className = className;
  return node;
}
function select(document, label, options, value) {
  const node = element(document, "select");
  node.setAttribute("aria-label", label);
  for (const [optionValue, text] of options) {
    const option = element(document, "option", text);
    option.value = optionValue;
    node.append(option);
  }
  node.value = value;
  return node;
}

// packages/shell/src/browser-approval-prompt.ts
var MAX_PENDING_PROMPTS = 64;
var NETWORK_NOTE = "Direct browser traffic to these origins is outside parent mediation and rate limits. Browser rules may also allow HTTP to HTTPS upgrades and WebSocket origins to match HTTP(S); hosts and port restrictions still apply, but default ports may upgrade with the scheme.";
var DEFAULT_PROMPT_OPEN_ORIGINS = 5;
function openOriginLimit(limit) {
  try {
    const value = typeof limit === "function" ? limit() : limit;
    return Number.isSafeInteger(value) && value >= 0 ? value : DEFAULT_PROMPT_OPEN_ORIGINS;
  } catch {
    return DEFAULT_PROMPT_OPEN_ORIGINS;
  }
}
function originList(document, targets, openLimit) {
  const details = element(document, "details", void 0, "kehto-approval-origins");
  details.open = targets.length <= openLimit;
  const list = element(document, "ul");
  list.append(...targets.map((target) => {
    const item = element(document, "li");
    item.append(element(document, "code", target));
    return item;
  }));
  details.append(element(document, "summary", `Show all ${targets.length}`), list);
  return details;
}
var CANCELLED = Object.freeze({ answer: Object.freeze({ effect: "cancel" }), asRule: false, userGesture: false });
function buildDialog(document) {
  const dialog = element(document, "dialog", void 0, "kehto-approval-dialog");
  dialog.setAttribute("aria-labelledby", "kehto-approval-title");
  dialog.setAttribute("aria-describedby", "kehto-approval-description");
  const eyebrow = element(document, "p", void 0, "kehto-approval-eyebrow");
  const title = element(document, "h2");
  title.id = "kehto-approval-title";
  const description = element(document, "p", void 0, "kehto-approval-who");
  description.id = "kehto-approval-description";
  const requirements = element(document, "ul", void 0, "kehto-approval-scopes");
  const mediation = element(document, "p", void 0, "kehto-approval-note");
  const identity = element(document, "details", void 0, "kehto-approval-identity");
  const identityText = element(document, "p");
  identity.append(element(document, "summary", "Technical identity"), identityText);
  const remember = element(document, "div", void 0, "kehto-approval-remember");
  remember.setAttribute("role", "group");
  remember.setAttribute("aria-label", "Remember this decision");
  const rule = element(document, "label", void 0, "kehto-approval-rule");
  const ruleBox = element(document, "input");
  ruleBox.type = "checkbox";
  const ruleText = element(document, "span");
  rule.append(ruleBox, ruleText);
  const actions = element(document, "div", void 0, "kehto-approval-actions");
  const deny = element(document, "button", "Deny");
  deny.type = "button";
  const allow = element(document, "button", "Allow", "kehto-approval-primary");
  allow.type = "button";
  actions.append(deny, allow);
  dialog.append(eyebrow, title, description, requirements, mediation, identity, remember, rule, actions);
  return { dialog, eyebrow, title, description, requirements, mediation, identityText, remember, rule, ruleBox, ruleText, deny, allow };
}
function createBrowserApprovalPrompt(document, labelForPrincipal, offersRule = () => false, openLimit) {
  const view = buildDialog(document);
  const { dialog, deny, allow } = view;
  const queue = [];
  let finishActive;
  let destroyed = false;
  function showQueue() {
    view.eyebrow.textContent = queue.length ? `Permission request · ${queue.length} more waiting` : "Permission request";
  }
  function fill(request) {
    const principal = request.request.principal;
    view.title.textContent = promptTitle(request.missing);
    view.description.replaceChildren(
      element(document, "strong", labelForPrincipal(principal)),
      element(document, "span", principal.kind === "verified" ? "verified" : "development", "kehto-approval-badge"),
      element(document, "span", " is asking to:")
    );
    view.identityText.textContent = principalIdentity(principal);
    view.requirements.replaceChildren(...describeRequirements(request.missing).map((text) => {
      const row = element(document, "li");
      row.append(element(document, "span", text.action));
      if (text.target !== void 0) row.append(element(document, "code", text.target));
      if (text.targets) row.append(originList(document, text.targets, openOriginLimit(openLimit)));
      return row;
    }));
    view.mediation.textContent = request.missing.some((item) => item.category === "network" && item.operation.startsWith("network.")) ? NETWORK_NOTE : "The parent mediates and limits this operation.";
    const target = offersRule() && request[nativeUi] !== false ? ruleTargetFor(request.missing) : void 0;
    view.rule.hidden = !target;
    view.ruleBox.checked = false;
    view.ruleText.textContent = target ? `Do this for every future ${target.operation ?? `${target.domain} interface`} request from this napplet` : "";
  }
  function present(request) {
    fill(request);
    showQueue();
    let selected = request.allowLifetimes[0];
    const choices = request.allowLifetimes.map((lifetime) => {
      const choice = element(document, "button", LIFETIME_LABELS[lifetime]);
      choice.type = "button";
      choice.value = lifetime;
      return choice;
    });
    const mark = () => {
      for (const choice of choices) {
        choice.setAttribute("aria-pressed", String(choice.value === selected));
        choice.disabled = view.ruleBox.checked;
      }
    };
    view.remember.replaceChildren(element(document, "span", "Remember"), ...choices);
    view.remember.hidden = choices.length === 0;
    allow.disabled = selected === void 0;
    mark();
    const priorFocus = document.activeElement;
    return new Promise((resolve) => {
      let settled = false;
      const listeners = [];
      const listen = (target, type, listener) => {
        target.addEventListener(type, listener);
        listeners.push(() => target.removeEventListener(type, listener));
      };
      const finish = (result) => {
        if (settled) return;
        settled = true;
        finishActive = void 0;
        for (const remove of listeners.splice(0)) remove();
        if (dialog.open) dialog.close();
        if (priorFocus && "focus" in priorFocus && priorFocus.isConnected) {
          priorFocus.focus();
        }
        resolve(result);
      };
      finishActive = finish;
      const onAbort = () => finish(CANCELLED);
      request.signal.addEventListener("abort", onAbort, { once: true });
      listeners.push(() => request.signal.removeEventListener("abort", onAbort));
      listen(deny, "click", (event) => finish({ answer: { effect: "deny", lifetime: "once" }, asRule: view.ruleBox.checked, userGesture: event.isTrusted }));
      listen(allow, "click", (event) => {
        const asRule = view.ruleBox.checked;
        const lifetime = asRule && request.allowLifetimes.includes("session") ? "session" : selected;
        if (lifetime) finish({ answer: { effect: "allow", lifetime }, asRule, userGesture: event.isTrusted });
      });
      for (const choice of choices) listen(choice, "click", () => {
        selected = choice.value;
        mark();
      });
      listen(view.ruleBox, "change", mark);
      listen(dialog, "cancel", (event) => {
        event.preventDefault();
        finish(CANCELLED);
      });
      listen(dialog, "close", () => {
        if (!dialog.open) finish(CANCELLED);
      });
      try {
        dialog.showModal();
        deny.focus();
      } catch {
        finish(CANCELLED);
      }
    });
  }
  function pump() {
    if (destroyed || finishActive) return;
    const next = queue.shift();
    if (!next) return;
    next.request.signal.removeEventListener("abort", next.onAbort);
    if (next.request.signal.aborted) {
      next.resolve(CANCELLED);
      pump();
      return;
    }
    void present(next.request).then((result) => {
      next.resolve(result);
      pump();
    });
  }
  function prompt(request) {
    if (destroyed || request.signal.aborted || queue.length + Number(!!finishActive) >= MAX_PENDING_PROMPTS) {
      return Promise.resolve(CANCELLED);
    }
    return new Promise((resolve) => {
      const queued = {
        request,
        resolve,
        onAbort: () => {
          const index = queue.indexOf(queued);
          if (index < 0) return;
          queue.splice(index, 1);
          showQueue();
          resolve(CANCELLED);
        }
      };
      request.signal.addEventListener("abort", queued.onAbort, { once: true });
      queue.push(queued);
      showQueue();
      pump();
    });
  }
  function destroy() {
    destroyed = true;
    finishActive?.(CANCELLED);
    for (const queued of queue.splice(0)) {
      queued.request.signal.removeEventListener("abort", queued.onAbort);
      queued.resolve(CANCELLED);
    }
  }
  return { dialog, prompt, destroy };
}

// packages/shell/src/browser-approval-grants.ts
var SHORT_LIFETIME = Object.freeze({
  once: "once",
  session: "session",
  persistent: "always"
});
function createGrantList(document, options) {
  const root = element(document, "div", void 0, "kehto-fw-grants");
  const closedNapplets = /* @__PURE__ */ new Set();
  const openRows = /* @__PURE__ */ new Set();
  function icon(glyph, label, grants) {
    const node = element(document, "button", glyph, "kehto-fw-icon");
    node.type = "button";
    node.title = label;
    node.setAttribute("aria-label", label);
    node.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      options.revoke(grants);
    });
    return node;
  }
  function track(details, key, open, invert) {
    details.open = open.has(key) !== invert;
    details.addEventListener("toggle", () => {
      if (details.open !== invert) open.add(key);
      else open.delete(key);
    });
  }
  function dot(effect) {
    const node = element(document, "span", void 0, `kehto-fw-dot kehto-fw-${effect}`);
    node.setAttribute("aria-hidden", "true");
    return node;
  }
  function effectOf(grants) {
    const denied = grants.filter((grant) => grant.effect === "deny").length;
    return denied === 0 ? "allow" : denied === grants.length ? "deny" : "mixed";
  }
  function grantRow(group, grant) {
    const text = describeRequirement(grant.permission);
    const scope = grant.permission.scope;
    const details = element(document, "details", void 0, "kehto-fw-grant");
    track(details, `${group.key}#${grant.id}`, openRows, false);
    const row = element(document, "summary", void 0, "kehto-fw-row");
    row.append(dot(grant.effect), element(document, "span", text.action, "kehto-fw-name"));
    if (text.target !== void 0) row.append(element(document, "code", text.target));
    row.append(
      element(document, "small", SHORT_LIFETIME[grant.lifetime]),
      icon("×", `Revoke ${grant.permission.operation} ${scope.kind}:${scope.value}`, [grant])
    );
    const more = element(document, "p", void 0, "kehto-fw-more");
    more.append(
      element(document, "span", `${grant.effect === "allow" ? "Allowed" : "Blocked"} · ${LIFETIME_LABELS[grant.lifetime]}`),
      element(document, "code", `${grant.permission.operation} ${scope.kind}:${scope.value}`)
    );
    details.append(row, more);
    return details;
  }
  function nappletGroup(group) {
    const label = options.labelForPrincipal(group.principal);
    const all = [...group.decided.flatMap((domain) => domain.grants), ...group.byRule];
    const details = element(document, "details", void 0, "kehto-fw-napplet");
    track(details, group.key, closedNapplets, true);
    const summary = element(document, "summary", void 0, "kehto-fw-row");
    summary.append(
      dot(effectOf(all)),
      element(document, "strong", label, "kehto-fw-name"),
      element(document, "span", group.principal.kind === "verified" ? "verified" : "dev", "kehto-approval-badge"),
      element(document, "small", String(all.length)),
      icon("×", `Revoke every grant for ${label}`, all)
    );
    const identity = element(document, "p", principalSummary(group.principal), "kehto-fw-identity");
    identity.title = principalIdentity(group.principal);
    details.append(summary, identity);
    if (group.byRule.length) {
      const byRule = element(document, "div", void 0, "kehto-fw-row kehto-fw-by-rule");
      byRule.append(
        dot("allow"),
        element(document, "span", `${group.byRule.length} allowed by default rules`, "kehto-fw-name"),
        element(document, "small", "session"),
        icon("↺", `Reset default-rule grants for ${label}`, group.byRule)
      );
      details.append(byRule);
    }
    for (const domain of group.decided) {
      const section = element(document, "details", void 0, "kehto-fw-domain");
      track(section, `${group.key}#${domain.domain}`, openRows, false);
      const heading = element(document, "summary", void 0, "kehto-fw-row");
      heading.append(
        dot(effectOf(domain.grants)),
        element(document, "code", domain.domain, "kehto-fw-name"),
        element(document, "small", String(domain.grants.length)),
        icon("×", `Revoke all ${domain.domain} decisions for ${label}`, domain.grants)
      );
      section.append(heading, ...domain.grants.map((grant) => grantRow(group, grant)));
      details.append(section);
    }
    return details;
  }
  function render(grants) {
    const groups = groupGrants(grants);
    root.replaceChildren(...groups.length ? groups.map(nappletGroup) : [element(document, "p", "No grants yet.", "kehto-fw-hint")]);
  }
  return { root, render };
}

// packages/shell/src/browser-approval-rules.ts
var ACTIONS = ["allow", "ask", "deny"].map((action) => [action, RULE_ACTION_LABELS[action]]);
var EVERY_NAPPLET = "";
function scopeRows(scope, napplet) {
  const base = napplet === void 0 ? {} : { napplet };
  return [
    ...napplet !== void 0 && scope.default !== void 0 ? [{ target: base, action: scope.default }] : [],
    ...Object.entries(scope.domains).map(([domain, action]) => ({ target: { ...base, domain }, action })),
    ...Object.entries(scope.operations).map(([operation, action]) => ({ target: { ...base, operation }, action }))
  ];
}
function capabilityText(target) {
  return target.operation ?? (target.domain !== void 0 ? `${target.domain}.*` : "Everything");
}
function createRulesEditor(document, options) {
  const root = element(document, "section", void 0, "kehto-fw-rules");
  root.setAttribute("aria-label", "Default rules");
  const head = element(document, "div", void 0, "kehto-fw-head");
  const title = element(document, "h3", "Default rules");
  title.title = "Used when no grant covers a request. The most specific rule wins. Tightening a rule stops napplets that relied on it.";
  const list = element(document, "ul", void 0, "kehto-fw-rule-list");
  const form = element(document, "form", void 0, "kehto-fw-rule-add");
  const scope = element(document, "select");
  scope.setAttribute("aria-label", "Rule applies to");
  const capability = element(document, "input");
  capability.type = "text";
  capability.setAttribute("aria-label", "Interface or operation");
  capability.setAttribute("placeholder", "link or link.open");
  capability.setAttribute("list", "kehto-fw-capabilities");
  capability.setAttribute("autocomplete", "off");
  capability.setAttribute("spellcheck", "false");
  const suggestions = element(document, "datalist");
  suggestions.id = "kehto-fw-capabilities";
  const action = select(document, "Rule action", ACTIONS, "ask");
  const add = element(document, "button", "+", "kehto-fw-icon");
  add.type = "submit";
  add.title = "Add rule";
  add.setAttribute("aria-label", "Add rule");
  form.append(capability, suggestions, scope, action, add);
  const error = element(document, "p", void 0, "kehto-fw-error");
  error.setAttribute("role", "alert");
  const restore = element(document, "button", "↺", "kehto-fw-icon");
  restore.type = "button";
  restore.title = "Restore defaults";
  restore.setAttribute("aria-label", "Restore defaults");
  head.append(title, restore);
  root.append(head, list, form, error);
  function apply(next) {
    try {
      options.rules.set(next());
      error.textContent = "";
    } catch {
      error.textContent = "That rule could not be saved.";
    }
    options.onChange();
  }
  function row(label, capabilityLabel, entry, removable) {
    const item = element(document, "li", void 0, "kehto-fw-row");
    const state = element(document, "span", void 0, `kehto-fw-dot kehto-fw-${entry.action}`);
    state.setAttribute("aria-hidden", "true");
    const name = element(document, "span", void 0, "kehto-fw-name");
    name.append(element(document, "code", capabilityLabel), element(document, "small", label));
    const choice = select(document, `Action for ${capabilityLabel}, ${label}`, ACTIONS, entry.action);
    choice.addEventListener("change", () => {
      apply(() => setPermissionRule(options.rules.get(), entry.target, choice.value));
    });
    item.append(state, name, choice);
    if (removable) {
      const remove = element(document, "button", "×", "kehto-fw-icon");
      remove.type = "button";
      remove.title = "Remove rule";
      remove.setAttribute("aria-label", `Remove rule for ${capabilityLabel}, ${label}`);
      remove.addEventListener("click", () => apply(() => setPermissionRule(options.rules.get(), entry.target, void 0)));
      item.append(remove);
    }
    return item;
  }
  function refresh() {
    const rules = options.rules.get();
    const subjects = options.subjects();
    const labelFor = (subject) => subjects.find((item) => item.subject === subject)?.label ?? subject;
    list.replaceChildren(
      row("all", "Everything else", { target: {}, action: rules.default }, false),
      ...scopeRows(rules).map((entry) => row("all", capabilityText(entry.target), entry, true)),
      ...Object.entries(rules.napplets).flatMap(([subject, napplet]) => scopeRows(napplet, subject).map((entry) => row(labelFor(subject), capabilityText(entry.target), entry, true)))
    );
    const chosen = scope.value;
    const known = new Map([...subjects, ...Object.keys(rules.napplets).map((subject) => ({ subject, label: labelFor(subject) }))].map((item) => [item.subject, item.label]));
    scope.replaceChildren(...[[EVERY_NAPPLET, "All napplets"], ...known].map(([value, text]) => {
      const option = element(document, "option", text);
      option.value = value;
      return option;
    }));
    scope.value = known.has(chosen) ? chosen : EVERY_NAPPLET;
    suggestions.replaceChildren(...[...new Set(options.suggestions())].sort().map((value) => {
      const option = element(document, "option");
      option.value = value;
      return option;
    }));
    restore.hidden = !options.rules.defaults;
  }
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const target = parseCapability(capability.value);
    if (!target) {
      error.textContent = "Enter an interface such as link, or an operation such as link.open.";
      return;
    }
    const napplet = scope.value === EVERY_NAPPLET ? {} : { napplet: scope.value };
    apply(() => setPermissionRule(options.rules.get(), { ...napplet, ...target }, action.value));
    if (!error.textContent) capability.value = "";
  });
  restore.addEventListener("click", () => {
    const defaults = options.rules.defaults;
    if (defaults) apply(() => defaults());
  });
  return { root, refresh };
}

// packages/shell/src/browser-approval-ui.ts
function createBrowserApprovalUi(options) {
  const document = options.mount.ownerDocument;
  const root = element(document, "section", void 0, "kehto-approval-ui");
  const promptRoot = options.promptMount ? element(document, "section", void 0, "kehto-approval-ui") : root;
  const presenter = createBrowserApprovalPrompt(document, options.labelForPrincipal, options.rules ? () => true : undefined, options.openOriginLimit);
  let destroyed = false;
  const management = element(document, "section", void 0, "kehto-fw-management");
  management.setAttribute("aria-label", "Firewall grants");
  const status = element(document, "p", void 0, "kehto-fw-error");
  status.setAttribute("role", "alert");
  status.setAttribute("aria-live", "assertive");
  const clear = element(document, "button", "×", "kehto-fw-icon");
  clear.type = "button";
  clear.title = "Clear all grants";
  clear.setAttribute("aria-label", "Clear all grants");
  const retry = element(document, "button", "Retry permission storage");
  retry.type = "button";
  const head = element(document, "div", void 0, "kehto-fw-head");
  head.append(element(document, "h3", "Firewall grants"), clear);
  function revoke(grants) {
    if (options[nativeUi]) return options[nativeUi].submit("revoke", { ids: grants.map(grant => grant.id) });
    const live = options.getPermissions();
    if (!live) return;
    const results = grants.map((grant) => [grant, live.revoke(grant.id)]);
    for (const [grant, durable] of results) options.onGrantRevoked?.(grant, durable);
    if (results.some(([, durable]) => !durable)) reportStorageError("save-failed");
    refresh();
  }
  function subjects() {
    const seen = /* @__PURE__ */ new Map();
    const live = options.getPermissions();
    for (const principal of [...live?.principals ?? [], ...(live?.grants ?? []).map((grant) => grant.principal)]) {
      const subject = permissionRuleSubject(principal);
      if (!seen.has(subject)) seen.set(subject, options.labelForPrincipal(principal));
    }
    return [...seen].map(([subject, label]) => ({ subject, label }));
  }
  let lastRules = options.rules?.get();
  function resetStaleRuleGrants() {
    if (options[nativeUi]) return;
    const rules = options.rules?.get();
    const live = options.getPermissions();
    const grants = live?.grants ?? [];
    if (!rules) return;
    const tightened = !lastRules || !rulesOnlyLoosened(lastRules, rules);
    lastRules = rules;
    if (tightened) live?.rulesChanged?.();
    try {
      options.onRulesChanged?.();
    } catch {
    }
    const stale = grants.filter((grant) => isRuleGrant(grant) && resolvePermissionRule(rules, grant.principal, grant.permission) !== "allow");
    if (stale.length) revoke(stale);
    else refresh();
  }
  const grantList = createGrantList(document, { labelForPrincipal: options.labelForPrincipal, revoke });
  const rulesEditor = options.rules ? createRulesEditor(document, {
    rules: options.rules,
    subjects,
    onChange: resetStaleRuleGrants,
    suggestions: () => (options.getPermissions()?.grants ?? []).flatMap((grant) => [
      grant.permission.domain,
      ...grant.permission.category === "interface" ? [] : [grant.permission.operation]
    ])
  }) : void 0;
  management.append(head, status, retry, grantList.root);
  promptRoot.append(presenter.dialog);
  if (rulesEditor) root.append(rulesEditor.root);
  root.append(management);
  options.mount.append(root);
    if (options[nativeUi]) options[nativeUi].bind(root, status);
  options.promptMount?.append(promptRoot);
  function refresh() {
    if (destroyed) return;
    rulesEditor?.refresh();
    const permissions = options.getPermissions();
    if (!permissions) {
      grantList.render([]);
      status.textContent = "Firewall permission runtime is unavailable.";
      clear.disabled = true;
      retry.disabled = true;
      retry.hidden = true;
      options.onStorageStateChanged?.(false);
      return;
    }
    clear.disabled = permissions.grants.length === 0;
    retry.disabled = permissions.available;
    retry.hidden = permissions.available;
    if (permissions.available && !status.dataset.storageFailure) status.textContent = "";
    if (!permissions.available) status.textContent ||= "Permission storage is unavailable; new grants are blocked. Retry storage.";
    warnRuleGrants(root, permissions.grants);
    grantList.render(permissions.grants);
    options.onStorageStateChanged?.(permissions.available);
  }
  function reportStorageError(failure) {
    if (destroyed) return;
    status.dataset.storageFailure = failure;
    status.textContent = failure === "storage-unavailable" ? "Persistent permission storage is unavailable; only session and once approvals can be offered." : `Permission storage ${failure}. New approvals are blocked until storage succeeds; use Retry permission storage.`;
    refresh();
  }
  clear.addEventListener("click", () => {
    if (options[nativeUi]) return options[nativeUi].submit("clear");
    const permissions = options.getPermissions();
    if (!permissions) return;
    const grants = [...permissions.grants];
    const durable = permissions.clear();
    for (const grant of grants) options.onGrantRevoked?.(grant, durable);
    if (!durable) reportStorageError("save-failed");
    refresh();
  });
  retry.addEventListener("click", () => {
    if (options[nativeUi]) return options[nativeUi].submit("retry");
    const permissions = options.getPermissions();
    if (!permissions) return;
    if (permissions.retryPersistence()) {
      delete status.dataset.storageFailure;
      status.textContent = "";
    } else reportStorageError("save-failed");
    refresh();
  });
  function rememberAsRule(request, effect) {
    const target = ruleTargetFor(request.missing);
    if (!options.rules || !target) return;
    try {
      const napplet = permissionRuleSubject(request.request.principal);
      options.rules.set(setPermissionRule(options.rules.get(), { napplet, ...target }, effect));
    } catch {
    }
  }
  async function prompt(request) {
    const { answer, asRule, userGesture } = await presenter.prompt(request);
    if (options[nativeUi]) return options[nativeUi].reply(request, answer, asRule, userGesture);
    try {
      options.onAnswer?.(Object.freeze({ ...answer }), userGesture);
    } catch {
    }
    if (asRule && answer.effect !== "cancel") rememberAsRule(request, answer.effect);
    queueMicrotask(() => queueMicrotask(refresh));
    return answer;
  }
  function destroy() {
    destroyed = true;
    presenter.destroy();
    if (promptRoot !== root) promptRoot.remove();
    root.remove();
  }
  refresh();
  return { prompt, refresh, reportStorageError, destroy };
}
export {
  DEFAULT_PROMPT_OPEN_ORIGINS,
  createBrowserApprovalUi
};
export const BROWSER_APPROVAL_UI_STYLES = "\n.kehto-approval-ui { --fw-bg: var(--kehto-fw-bg, #181b19); --fw-inset: var(--kehto-fw-inset, #0b0d0b); --fw-line: var(--kehto-fw-line, #30352f); --fw-text: var(--kehto-fw-text, #f4f0df); --fw-muted: var(--kehto-fw-muted, #a9ad9f); --fw-accent: var(--kehto-fw-accent, #d8c36a); --fw-allow: var(--kehto-fw-allow, #9fce7c); --fw-deny: var(--kehto-fw-deny, #f08a7b); min-width: 0; max-width: 100%; color: var(--fw-text); display: grid; gap: 14px; }\n.kehto-approval-ui * { box-sizing: border-box; min-width: 0; }\n.kehto-approval-ui h2, .kehto-approval-ui h3, .kehto-approval-ui p, .kehto-approval-ui ul { margin: 0; padding: 0; }\n.kehto-approval-ui ul { list-style: none; display: grid; gap: 4px; }\n.kehto-approval-ui h3 { font-size: 11px; font-weight: 700; text-transform: uppercase; color: var(--fw-muted); }\n.kehto-approval-ui code { font: 12px/1.4 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; overflow-wrap: anywhere; }\n.kehto-approval-ui small { color: var(--fw-muted); font-size: 11px; }\n.kehto-approval-ui button { white-space: nowrap; }\n.kehto-approval-ui [hidden] { display: none !important; }\n.kehto-approval-badge { margin: 0 6px; padding: 1px 6px; border: 1px solid var(--fw-line); border-radius: 999px; color: var(--fw-muted); font-size: 10px; text-transform: uppercase; }\n.kehto-fw-hint { color: var(--fw-muted); font-size: 11px; }\n.kehto-fw-error { color: var(--fw-deny); font-size: 11px; }\n.kehto-fw-error:empty { display: none; }\n.kehto-fw-rules, .kehto-fw-management { display: grid; gap: 4px; }\n.kehto-fw-head { display: flex; align-items: center; justify-content: space-between; height: 22px; }\n.kehto-fw-row { display: flex; align-items: center; gap: 6px; height: 24px; padding: 0 4px; border-radius: 4px; font-size: 12px; list-style: none; white-space: nowrap; }\n.kehto-fw-row::-webkit-details-marker { display: none; }\nsummary.kehto-fw-row { cursor: pointer; }\n.kehto-fw-row:hover { background: color-mix(in srgb, var(--fw-text) 7%, transparent); }\nsummary.kehto-fw-row::before { content: '›'; width: 8px; color: var(--fw-muted); transition: transform 120ms; }\ndetails[open] > summary.kehto-fw-row::before { transform: rotate(90deg); }\n.kehto-fw-row > * { flex: none; }\n.kehto-fw-row > .kehto-fw-name { flex: 0 1 auto; overflow: hidden; text-overflow: ellipsis; }\n.kehto-fw-row > .kehto-fw-name small { margin-left: 6px; }\n.kehto-fw-row > code:not(.kehto-fw-name) { flex: 1 1 0; overflow: hidden; text-overflow: ellipsis; color: var(--fw-muted); }\n.kehto-fw-row > small, .kehto-fw-row > select { margin-left: auto; }\n.kehto-fw-row > code:not(.kehto-fw-name) + small { margin-left: 0; }\n.kehto-fw-row > small { font-variant-numeric: tabular-nums; }\n.kehto-fw-row .kehto-approval-badge { margin: 0; padding: 0 5px; font-size: 9px; }\n.kehto-fw-row select { height: 20px; min-height: 0; padding: 0 2px; font-size: 11px; }\n.kehto-fw-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--fw-muted); }\n.kehto-fw-dot.kehto-fw-allow { background: var(--fw-allow); }\n.kehto-fw-dot.kehto-fw-deny { background: var(--fw-deny); }\n.kehto-fw-dot.kehto-fw-ask, .kehto-fw-dot.kehto-fw-mixed { background: var(--fw-accent); }\n.kehto-approval-ui button.kehto-fw-icon { width: 20px; height: 20px; min-height: 0; padding: 0; border-color: transparent; background: transparent; color: var(--fw-muted); font-size: 14px; line-height: 1; }\n.kehto-approval-ui button.kehto-fw-icon:hover:not(:disabled), .kehto-approval-ui button.kehto-fw-icon:focus-visible { color: var(--fw-text); border-color: var(--fw-line); }\n.kehto-approval-ui button.kehto-fw-icon:disabled { opacity: 0.3; cursor: default; }\n.kehto-fw-row > .kehto-fw-icon { opacity: 0.35; }\n.kehto-fw-row:hover > .kehto-fw-icon, .kehto-fw-row > .kehto-fw-icon:focus-visible { opacity: 1; }\n.kehto-fw-rule-list { gap: 0 !important; }\n.kehto-fw-rule-list li.kehto-fw-row { padding-right: 0; }\n.kehto-fw-rule-list li.kehto-fw-row > select + .kehto-fw-icon { margin-left: 0; }\n.kehto-fw-rule-list li.kehto-fw-row > select:last-child { margin-right: 26px; }\n.kehto-fw-rule-add { display: flex; gap: 4px; align-items: center; margin-top: 2px; }\n.kehto-fw-rule-add input { flex: 1 1 0; height: 22px; min-height: 0; padding: 0 6px; font-size: 11px; }\n.kehto-fw-rule-add select { flex: 0 1 auto; max-width: 96px; height: 22px; min-height: 0; padding: 0 2px; font-size: 11px; }\n.kehto-fw-grants { display: grid; }\n.kehto-fw-napplet > :not(summary) { margin-left: 14px; }\n.kehto-fw-domain > :not(summary) { margin-left: 14px; }\n.kehto-fw-identity, .kehto-fw-more { padding: 0 4px 4px 18px; color: var(--fw-muted); font-size: 11px; overflow-wrap: anywhere; }\n.kehto-fw-more { display: grid; gap: 2px; }\n.kehto-fw-grant > summary.kehto-fw-row::before, .kehto-fw-by-rule::before { content: ''; width: 8px; transform: none; }\n.kehto-fw-more code { font-size: 11px; }\n.kehto-fw-grant[open] > summary.kehto-fw-row > code { color: var(--fw-text); }\n.kehto-approval-dialog { width: min(480px, calc(100% - 32px)); max-height: calc(100% - 32px); overflow: auto; padding: 20px; border: 1px solid var(--fw-line); border-radius: 8px; background: var(--fw-bg); color: var(--fw-text); box-shadow: 0 18px 60px rgb(0 0 0 / 0.45); }\n.kehto-approval-dialog[open] { display: grid; gap: 12px; }\n.kehto-approval-dialog::backdrop { background: rgb(0 0 0 / 0.68); }\n.kehto-approval-eyebrow { color: var(--fw-accent); font-size: 11px; font-weight: 700; text-transform: uppercase; }\n.kehto-approval-dialog h2 { font-size: 18px; line-height: 1.25; }\n.kehto-approval-scopes li { display: grid; gap: 2px; padding: 8px 10px; border: 1px solid var(--fw-line); border-radius: 4px; background: var(--fw-inset); }\n.kehto-approval-scopes li span { color: var(--fw-muted); font-size: 11px; }\n.kehto-approval-scopes { max-height: 220px; overflow: auto; }\n.kehto-approval-origins summary { cursor: pointer; font-size: 11px; }\n.kehto-approval-origins ul { display: grid; gap: 2px; margin: 4px 0 0; padding: 0; list-style: none; max-height: 160px; overflow: auto; }\n.kehto-approval-scopes .kehto-approval-origins li { padding: 0; border: 0; background: none; }\n.kehto-approval-note, .kehto-approval-identity { color: var(--fw-muted); font-size: 11px; overflow-wrap: anywhere; }\n.kehto-approval-identity summary { cursor: pointer; }\n.kehto-approval-remember { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; }\n.kehto-approval-remember span { color: var(--fw-muted); font-size: 11px; margin-right: 2px; }\n.kehto-approval-remember button[aria-pressed=\"true\"] { border-color: var(--fw-accent); color: var(--fw-accent); }\n.kehto-approval-remember button:disabled { opacity: 0.45; cursor: default; }\n.kehto-approval-rule { display: flex; align-items: center; gap: 8px; font-size: 12px; }\n.kehto-approval-rule input { margin: 0; flex: none; }\n.kehto-approval-actions { display: flex; justify-content: flex-end; gap: 8px; }\n.kehto-approval-actions button { min-width: 88px; }\n.kehto-approval-primary { border-color: var(--fw-accent); color: var(--fw-accent); font-weight: 700; }\n";

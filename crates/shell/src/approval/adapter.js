// Private to this ES module. No parent command is installed on window or sent
// through the applet transport.
const nativeUi = Symbol("Kehto browser approval host");
const warned = new WeakSet();
function warnRuleGrants(root, grants) {
  if (!warned.has(root) && grants.some(isRuleGrant)) {
    warned.add(root);
    console.warn("DEFAULT_RULE_GRANTS: replace rule: grants with live PermissionAdapter.default_decision. Warned once per approval UI.");
  }
}

async function notify(observer, ...args) {
  try {
    await observer?.(...args);
  } catch {
    // Observer failures cannot replace decisions or hide committed revocations.
  }
}

/**
 * Bind the Web controls to a Rust BrowserApprovalUi over a trusted callback.
 * Use only in a host-owned document. Never forward a child's messages here.
 *
 * @param {object} options UI mounts, callbacks, labelForPrincipal and exchange
 * @param {Function} options.exchange Sends one management command to Rust
 * @returns {Promise<object>} prompt, refresh, reportStorageError and destroy
 * @example
 * const ui = await connectBrowserApprovalUi({ mount, labelForPrincipal, exchange });
 * const reply = await ui.prompt(nativePrompt, controller.signal);
 */
export async function connectBrowserApprovalUi({
  mount, promptMount, labelForPrincipal, openOriginLimit, exchange,
  onGrantRevoked, onRulesChanged, onStorageStateChanged, onAnswer,
}) {
  let state = await exchange({ action: "refresh" });
  let root, status;
  let closed = false;
  let queued = 0;
  let pending = Promise.resolve();

  // Every mutation uses the revision actually rendered when the user clicked.
  // Never upgrade a stale click to the newest grant list or rule document.
  function submit(action, detail) {
    const command = action === "refresh" ? { action } : { action, revision: state.revision, ...detail };
    queued++;
    root.inert = true;
    pending = pending.then(async () => {
      if (closed) return;
      let next;
      try {
        next = await exchange(command);
      } catch {
        if (!closed) {
          ui.refresh();
          status.textContent = "Could not refresh permissions. Reconnect to the host and try again.";
        }
        return;
      }
      if (closed) return;
      if (next.available && (!state.available || action === "retry")) delete status.dataset.storageFailure;
      state = next;
      ui.refresh();
      if (next.error === "save-failed") ui.reportStorageError(next.error);
      else if (next.error === "stale") status.textContent = "Permissions changed. Review the current list and try again.";
      else if (next.error) status.textContent = "That rule could not be saved.";
      for (const { grant, durable } of next.revoked) notify(onGrantRevoked, grant, durable);
      if (next.rulesChanged) notify(onRulesChanged);
    }).finally(() => {
      root.inert = --queued > 0;
    });
    return pending;
  }

  const ui = createBrowserApprovalUi({
    mount, promptMount, labelForPrincipal, openOriginLimit,
    onStorageStateChanged: available => notify(onStorageStateChanged, available),
    getPermissions: () => state,
    rules: state.rules && {
      get: () => state.rules,
      set: rules => submit("setRules", { rules }),
      defaults: state.defaults && (() => state.defaults),
    },
    [nativeUi]: {
      bind(section, alert) {
        root = section;
        status = alert;
      },
      submit,
      reply({ request }, answer, asRule, userGesture) {
        const reply = { requestId: request.requestId, answer: Object.freeze({ ...answer }), asRule };
        notify(onAnswer, reply.answer, userGesture);
        return reply;
      },
    },
  });
  return {
    prompt: (request, signal = new AbortController().signal) =>
      ui.prompt({ ...structuredClone(request), signal, [nativeUi]: request.allowLifetimes.includes("once") }),
    refresh: () => submit("refresh"),
    reportStorageError: ui.reportStorageError,
    destroy() {
      closed = true;
      ui.destroy();
    },
  };
}

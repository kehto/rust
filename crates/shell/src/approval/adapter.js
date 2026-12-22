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
  let pending = Promise.resolve();

  // Every mutation uses the revision actually rendered when the user clicked.
  // Never upgrade a stale click to the newest grant list or rule document.
  function submit(action, detail) {
    const command = action === "refresh" ? { action } : { action, revision: state.revision, ...detail };
    root.inert = true;
    pending = pending.then(async () => {
      if (closed) return;
      try {
        const next = await exchange(command);
        if (closed) return;
        state = next;
        if (action === "retry" && next.available) delete status.dataset.storageFailure;
        ui.refresh();
        if (next.error === "save-failed") ui.reportStorageError(next.error);
        else if (next.error === "stale") status.textContent = "Permissions changed. Review the current list and try again.";
        else if (next.error) status.textContent = "That rule could not be saved.";
        for (const { grant, durable } of next.revoked) onGrantRevoked?.(grant, durable);
        if (next.rulesChanged) onRulesChanged?.();
      } catch {
        if (!closed) status.textContent = "Could not refresh permissions. Reconnect to the host and try again.";
      } finally {
        root.inert = false;
      }
    });
    return pending;
  }

  const ui = createBrowserApprovalUi({
    mount, promptMount, labelForPrincipal, openOriginLimit, onStorageStateChanged,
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
        try {
          onAnswer?.(reply.answer, userGesture);
        } catch {
          // Observer failures cannot replace or mutate a decision.
        }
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

# Show approvals in a trusted browser parent

Use this adapter when your shell has a [trusted parent document](./webviews.md) and you want Kehto Web’s permission dialog, grant list and rule editor. Native shells can use [the same permission manager](../firewall-approvals.md) with their own controls.

**Keep the control channel private to the parent.** A rule edit can authorize future operations. Check the source document and frame in your native messaging handler. Never route applet messages to the handler, expose it to subframes or accept an approval over an unauthenticated HTTP endpoint. Request IDs and revision strings detect stale replies. They cannot authenticate a sender.

## 1. Choose who can edit policy

Create one UI adapter per permission manager. This example lets the parent edit rules in memory and restore the initial policy. Omit `rules` to offer only individual decisions and revocation.

```rust
use kehto_runtime::{PermissionAdapter, Runtime, RuntimeAdapter, RuntimePermissions};
use kehto_shell::{
    BrowserApprovalCommand, BrowserApprovalRules, BrowserApprovalUiOptions,
    create_browser_approval_ui, create_shell_bridge,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut ui = create_browser_approval_ui(BrowserApprovalUiOptions {
        rules: Some(BrowserApprovalRules {
            defaults: Some(Default::default()),
            ..Default::default()
        }),
    });
    let permissions = RuntimePermissions::new(PermissionAdapter {
        default_decision: ui.default_decision(),
        ..Default::default()
    })?;
    let mut bridge = create_shell_bridge(Runtime::new(RuntimeAdapter {
        permissions: Some(permissions),
        ..Default::default()
    }));

    // Run this for each decoded command from the trusted parent.
    let command = BrowserApprovalCommand::Refresh;
    let state = bridge.runtime_mut()
        .with_permissions(|live| ui.manage(live, command))
        .ok_or("permission adapter unavailable")?;
    if !bridge.sync_host_state() {
        return Err("bridge unavailable".into());
    }
    let response = serde_json::to_value(&state)?;
    assert_eq!(response["grants"], serde_json::json!([]));
    Ok(())
}
```

Deserialize each command as `BrowserApprovalCommand` and return the serialized state. Run it through `Runtime::with_permissions` so live subscriptions and services see revocations. Then call `bridge.sync_host_state()` to recheck prepared and running documents. Destroy any mounted frame whose binding was retired. Release the runtime lock before displaying or awaiting a dialog.

For durable decisions supply `PermissionAdapter.persistence`. For durable rules load the validated policy into `BrowserApprovalRules.current` and supply a `persist` callback that atomically saves the proposed document. Return false on failure to keep the previous rules. If a rule write fails after an individual decision, that decision still applies. These stores have separate lifetimes. A persistent grant binds to the verified artifact hash. A per-napplet rule applies across versions of the same manifest.

## 2. Mount the controls

Serve `kehto_shell::WEB_APPROVAL_JS` as an ES module in the parent and optionally serve `BROWSER_APPROVAL_UI_STYLES` as CSS. Keep both out of the signed HTML and its injected prelude. In this example `host` is your private parent adapter. The two mount points belong to the parent.

```js
import { connectBrowserApprovalUi } from './approval.js'

export async function approvals(host, settings, dialogs) {
  const ui = await connectBrowserApprovalUi({
    mount: settings,
    promptMount: dialogs,
    labelForPrincipal: principal => host.labelFor(principal),
    exchange: command => host.manage(command),
  })
  return {
    async present(snapshot, signal, answer) {
      const reply = await ui.prompt(snapshot, signal)
      try {
        return await answer(reply)
      } finally {
        await ui.refresh()
      }
    },
    refresh: ui.refresh,
    storageError: ui.reportStorageError,
    destroy: ui.destroy,
  }
}
```

`host.manage` returns the decoded state from step 1. Use a host-owned name for each principal. The dialog also exposes its technical identity. Omit `promptMount` to use the settings container for both views. The default `openOriginLimit` expands up to five origins. Pass a number or a function to change it.

## 3. Bind each answer to its native ticket

Serialize `BrowserApprovalPrompt::from(&prompt)` for the parent. Keep the original prompt, cancellation signal and ticket in Rust. Bind the example’s `answer` callback to that ticket and deserialize the reply as `BrowserApprovalReply`.

| When | How to continue |
| --- | --- |
| `ShellBridge::begin_browser_admission` returns `Prompt` | Check `reply.answer_for(&prompt)` and pass the result to `bridge.answer_browser_admission(ticket, answer)`. Repeat for optional domains. Mount the document only when the bridge returns `Prepared`. |
| `RuntimePermissions::poll_approval` returns `Prompt` | Call `ui.answer_approval(live, &ticket, &reply)` through `with_permissions`. Check the returned signal before each deferred effect. A denial or cancellation stops the operation. |
| A ticket waits behind another decision | Poll again after that decision. Keep waiting tickets out of the dialog queue. |
| The host withdraws the request, replaces a document or expires a ticket | Cancel or retire the native ticket and abort the parent’s `AbortSignal`. Destroy the UI when its parent closes. |

Startup grants must last at least a session. The connected UI reserves **Just this once** and the option to remember a standing rule for operation prompts. **Always** needs a verified principal and durable storage. Deny refuses the current request. Escape dismisses it without creating a decision. A remembered denial also installs a rule. A remembered allow grants the displayed scopes for the session and sets a rule for future gaps in coverage.

## 4. Refresh after changes

The adapter refreshes its own management actions. Call `ui.refresh()` after host-side edits or an answer, even on denial. A stale action reloads current state. The user can then review it before trying again.

`onGrantRevoked(grant, durable)` runs after the complete group is removed locally. A false durability result means the permission gate remains closed until the host can save the revocation. Select **Retry permission storage** once the store is writable. An unreadable policy needs explicit recovery. **Clear all grants** removes every decision and cancels outstanding work. It leaves standing rules in place.

`onAnswer(answer, userGesture)`, `onRulesChanged()` and `onStorageStateChanged(available)` notify the host. A gesture flag is only an observation. For a synchronous Web permission adapter, the same module exports `createBrowserApprovalUi(options)` with `getPermissions` and optional `rules` callbacks. Older imported `rule:` records trigger [`DEFAULT_RULE_GRANTS`](../compatibility.md) once per mounted UI. Use `ui.default_decision()` for live rules.

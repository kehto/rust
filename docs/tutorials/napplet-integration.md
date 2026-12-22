# Connect a napplet

A web napplet receives an object called `window.napplet` before its own scripts run. The runtime injects one property for each domain the host exposes to this document. The applet can start using a property as soon as it exists.

## Read and follow the theme

Subscribe before requesting the initial snapshot. A change can arrive while `get()` is in flight. Keep a newer update if it wins the race.

```js
const theme = window.napplet?.theme
if (theme) {
  let changed = false
  const paint = ({ colors }) => {
    document.body.style.backgroundColor = colors.background
    document.body.style.color = colors.text
  }
  const subscription = theme.onChanged(next => {
    changed = true
    paint(next)
  })
  window.addEventListener('pagehide', () => subscription.close(), { once: true })
  theme.get().then(first => {
    if (!changed) paint(first)
  }).catch(() => {
    // The document's own stylesheet already supplies readable defaults.
  })
}
```

There is no subscribe message for this event. The binding dispatches `theme.changed` locally. The shell can expose `theme` alone. Await `shell.ready()` only when you need the optional shell environment. Use `shell.supports("theme")` if you already have the shell object, or check the property directly.

## Save a preference

Storage is optional in Trail kit. Keep the current value in memory and make the result visible if a write fails. The default namespace is shared by instances of the same verified publication and build. Use `storage.instance` for per-window data.

```js
async function rememberView(view) {
  const storage = window.napplet?.storage
  if (!storage) return 'This window only'
  try {
    await storage.instance.setItem('view', view)
    return 'Saved'
  } catch {
    return 'Could not save this view'
  }
}
```

The applet never supplies a storage namespace, publication identity or frame ID. Calls stay on the private channel. When the parent reopens the applet it can make a different grant decision. Test both outcomes in [Field desk](./minimal-host-shell.md).

## Publish the requirements

Use an `R` tag for each domain essential to the applet and an `O` tag for each enhancement. Use bare domain names. The manifest describes what the applet needs. The host decides access at launch. Check [missing domains](../how-tos/unsupported-requires.md) and the [pinned revisions](../reference/protocols.md) before changing a binding.

For applet authoring tools, use [napplet/web](https://github.com/napplet/web). The [example HTML](https://github.com/kehto/rust/blob/main/examples/host-shell/applet/index.html) uses the injected objects directly.

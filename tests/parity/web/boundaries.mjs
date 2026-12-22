import { strictEqual } from 'node:assert'
import { session } from './host.mjs'

// The old web factory is an alias. Exercise the canonical registry with two
// live windows that share a signed manifest and therefore the same d tag.
export function registryTrace(runtime, artifacts) {
  strictEqual(runtime.createNappKeyRegistry, runtime.createSessionRegistry)
  const registry = runtime.createSessionRegistry()
  const transitions = [
    { register: 'first', artifact: 'named' },
    { register: 'copy', artifact: 'named' },
    { unregister: 'first' },
    { register: 'root', artifact: 'root' },
    { unregister: 'missing' },
    { clear: true },
  ]
  return transitions.map(change => {
    if (change.register) {
      const { register, artifact } = change
      registry.register(register, session(register, artifacts[artifact]))
    } else if (change.unregister) {
      registry.unregister(change.unregister)
    } else {
      registry.clear()
    }
    return {
      ...change,
      named: registry.getWindowIdByDTag(artifacts.named.dTag) ?? null,
      root: registry.getWindowIdByDTag(artifacts.root.dTag) ?? null,
      latest: registry.getWindowId('') ?? null,
      entries: registry.getAllEntries().map(({ windowId }) => ({
        windowId,
        pubkey: registry.getPubkey(windowId),
        instance: registry.getEntryByWindowId(windowId).instanceId,
        instanceByKey: registry.getInstanceId(windowId) ?? null,
      })),
    }
  })
}

// Check what the duck-typing guard actually permits on a planning service and
// an ordinary service. Planning must not execute a network request.
export function plannerTrace(runtime, services, mocks) {
  const message = {
    type: 'relay.subscribe', id: 'open', subId: 'live',
    filters: [{ kinds: [1] }], relay: 'wss://relay.example.org',
  }
  const inspect = service => {
    const planning = runtime.isRelayPlanningServiceHandler(service)
    return { planning, plan: planning ? service.planRelayOperation('main', message) : null }
  }
  return {
    message,
    relay: inspect(mocks.createMockRelayService()),
    theme: inspect(services.createThemeService().handler),
  }
}

export function realmTrace(shell) {
  const defaults = shell.resolveNappletRealmLocks(undefined)
  const documents = [
    '<article>Notes</article>',
    '<iframe srcdoc="nested"></iframe>',
    '<link rel="preconnect" href="https://example.org/">',
    '<link rel="dns-prefetch" href="//example.org"><object></object>',
  ]
  return {
    defaults,
    documents: documents.map(html => ({
      html,
      frame: shell.nappletMarkupHasFrame(html),
      hint: shell.nappletMarkupHasResourceHint(html),
    })),
  }
}

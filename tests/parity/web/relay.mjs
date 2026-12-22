// Keep the raw event out of repeated expected outputs. Rust separately checks
// event equality on every result before comparing the sidecar.
export function relayTrace(runtime, event) {
  const a = 'wss://a.example'
  const b = 'wss://b.example'
  const filters = [
    {}, { kinds: [] }, { kinds: [event.kind] }, { kinds: [1, 7] },
    { authors: [event.pubkey.slice(0, 7)] }, { authors: [] },
    { ids: [event.id] }, { ids: ['f', event.id.slice(0, 8)] },
    { since: event.created_at }, { since: event.created_at + 1 },
    { until: event.created_at }, { until: event.created_at - 1 },
    { '#d': ['verified'] }, { '#d': [] }, { '#R': ['relay'], '#O': ['theme'] },
    { '#z': ['feed'], '#R': ['theme'] }, { '#d': ['unknown', 'verified'], limit: 1 },
    { '#i': ['napplet:feed/open'], authors: [event.pubkey], kinds: [event.kind] },
  ]
  const groups = [[], [1, 2], [6, 8, 12], [1, 3, 5], [9, 11], [14, 15, 16]]
  const sidecars = [null, {}, { relayHints: [] }, { resources: [] },
    { relayHints: [a, a, '', b, a] }, { relayHints: ['', '', ''] }]
  const hints = [[], [a], [b, a, b], ['', a, '']]
  const envelopes = [
    {}, { result: {} },
    { result: { event, sidecar: { relayHints: [a, a, b] } } },
    { result: { event }, relay: b },
  ]
  const errors = ['too many relays', 'invalid relay destination', 'relay gone', '', 'approval busy']
  return {
    filters: filters.map(input => [input, runtime.matchesFilter(event, input)]),
    groups: groups.map(indices => [indices, runtime.matchesAnyFilter(event, indices.map(i => filters[i]))]),
    sidecars: sidecars.map(input => [input, runtime.createRelayEventResult(event, input).sidecar ?? null]),
    hints: hints.map(input => [input, runtime.createRelayEventResultWithHints(event, input).sidecar ?? null]),
    carriers: envelopes.map(input => [input, runtime.relayEventResultFromCarrier(input)]),
    failures: errors.map(message => [message, runtime.relayPlanFailureReason(new Error(message))]),
  }
}

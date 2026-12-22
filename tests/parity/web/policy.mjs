// Feed the same principal through the pure ACL and the runtime. Never derive
// expected states in Rust or duplicate the implementation of a permission check.
export function aclTrace(acl, principal, policy) {
  const identities = [principal, { ...principal, dTag: '' }]
  let state = acl.createState(policy)
  const read = acl.CAP_RELAY_READ
  const write = acl.CAP_RELAY_WRITE
  const masks = [read, write, read | write, acl.CAP_STATE_WRITE]
  const steps = []
  for (const [operation, index, argument] of [
    ['initial', 0],
    ['grant', 0, read],
    ['grant', 0, write],
    ['setQuota', 0, 0],
    ['block', 0],
    ['revoke', 0, read],
    ['grant', 1, read],
    ['setQuota', 1, 8192],
    ['reload', 0],
    ['unblock', 0],
    ['revoke', 0, write],
    ['block', 1],
    ['grant', 1, write],
    ['unblock', 1],
    ['reload', 1],
  ]) {
    if (operation === 'reload') state = acl.deserialize(acl.serialize(state))
    else if (operation !== 'initial') state = acl[operation](state, identities[index], argument)
    const checks = identities.map(id => ({
      allowed: masks.map(mask => acl.check(state, id, mask)),
      quota: acl.getQuota(state, id),
    }))
    steps.push({ operation, index, argument, checks })
  }
  return { policy, identities, masks, steps, persisted: JSON.parse(acl.serialize(state)) }
}

export function replayTrace(runtime, event) {
  // Pin web's clock to the signed event. Rust accepts the timestamp explicitly.
  const detector = runtime.createReplayDetector()
  const realNow = Date.now
  const steps = []
  try {
    for (const [operation, now] of [
      ['reserve', 1], ['reserve', 1], ['check', 2], ['release', 2],
      ['reserve', 2], ['commit', 3], ['release', 3], ['check', 3],
      ['clear', 4], ['check', 31], ['check', 32], ['clear', 32],
      ['reserve', 31], ['reserve', 32], ['release', 33], ['check', 33],
    ]) {
      Date.now = () => now * 1000
      const input = ['reserve', 'check'].includes(operation) ? event : event.id
      const result = detector[operation](input) ?? null
      steps.push({ operation, now, result })
    }
  } finally {
    Date.now = realNow
  }
  return steps
}

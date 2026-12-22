// Group functions by migration path. Only show a row when its web export
// is present and the current Rust documentation offers no direct match.
const groups = [
  ['cli', ['isDirectCli'],
    'Node detects its entry script by filename. Rust separates the kehto executable from the importable run_kehto_cli function. See crates/cli/tests/cli.rs.'],
  ['runtime', ['createNappKeyRegistry'],
    'Deprecated web alias for createSessionRegistry. Use kehto_runtime::create_session_registry.'],
  ['runtime', ['isRelayPlanningServiceHandler'],
    'The web guard tests methods at runtime. ServiceHandler returns an optional plan or poller from plan_relay_operation or plan_relay_operation_async.'],
  ['shell', ['createBrowserApprovalUi'],
    'The optional parent module WEB_APPROVAL_JS exposes the web controls. Use connectBrowserApprovalUi to connect an asynchronous Rust host.'],
  ['shell', ['dedicatedWorkerScope'],
    'The web function returns a worker global. Native hosts use start_runtime_worker and start_service_worker with channels. See tests/parity/tests/placement_services.rs.'],
  ['shell', ['resolveNappletRealmLocks'],
    'Rust always enforces the default nested-context and resource-hint protections. It exposes no switch to turn them off.'],
  ['mocks', ['createMockClassService'],
    'CLASS has no contract in the pinned NAP registry. Rust omits the mock and its wire routes.'],
  ['mocks', ['createMockConnectGate', 'connectOriginsFold', 'isCanonicalConnectOrigin', 'normalizeConnectOrigin'],
    'CONNECT has no pinned contract. Rust omits the grant gate and origin helpers. create_mock_loopback_network is a standalone in-memory transport.'],
  ['mocks', ['createMockLlmService', 'deriveAnswer', 'estimateTokens', 'requestInputText', 'splitDeltas'],
    'LLM has no pinned contract. Rust omits the model mock and its scripted answers, token estimates and streaming fixtures.'],
  ['mocks', ['meetsRequirements', 'mockToolChoiceMode', 'unsupportedInput', 'validateGenerationRequest', 'validateRequirements'],
    'These helpers validate the untracked web LLM mock request and connection formats. Rust has no matching mock.'],
  ['services', ['createLlmService', 'isLlmGeneration', 'isLlmGenerationRequest', 'isLlmRequirements'],
    'Rust omits the LLM wire handler and its request guards. Host-side model providers have separate comparisons in crates/services/tests/llm.'],
]

export function differences(unmatched) {
  const rows = []
  for (const [entry, functions] of unmatched) {
    const reasons = new Map()
    for (const name of functions) {
      const group = groups.find(([pkg, names]) => pkg === entry && names.includes(name))
      const reason = group?.[2] ?? 'Needs review. No Rust or browser candidate was found.'
      if (!reasons.has(reason)) reasons.set(reason, [])
      reasons.get(reason).push(name)
    }
    for (const [disposition, names] of reasons) rows.push({ entry, names, disposition })
  }
  return rows
}

export const packages = [
  'acl', 'cli', 'conformance', 'firewall', 'mocks', 'nip',
  'rate-limit', 'runtime', 'services', 'shell', 'wm',
]

function section(text, links, collapsed = false) {
  return { text, collapsed, items: links.map(([text, link]) => ({ text, link })) }
}

export const navigation = [
  section('Start', [
    ['Overview', '/'],
    ['Alpha status', '/alpha-status'],
    ['Web and Rust parity', '/parity'],
  ]),
  section('Tutorials', [
    ['Choose a tutorial', '/tutorials/'],
    ['Minimal host shell', '/tutorials/minimal-host-shell'],
    ['Runtime implementation', '/tutorials/runtime-implementation'],
    ['Napplet integration', '/tutorials/napplet-integration'],
  ]),
  section('Concepts', [
    ['Architecture', '/concepts/architecture'],
    ['Runtime and shell boundaries', '/concepts/runtime-shell-boundaries'],
    ['Domain discovery and grants', '/concepts/capability-negotiation'],
    ['Gateway artifacts', '/concepts/gateway-artifacts'],
    ['Artifact cache', '/concepts/napplet-web-cache-strategy'],
    ['Firewall approvals', '/firewall-approvals'],
  ]),
  section('How-tos', [
    ['Choose a task', '/how-tos/'],
    ['Use your own webview', '/how-tos/webviews'],
    ['Grant a capability', '/how-tos/grant-capability'],
    ['Browser approval UI', '/how-tos/browser-approvals'],
    ['Register a service', '/how-tos/register-service'],
    ['Run a local FLOW processor', '/how-tos/flow'],
    ['Hand off an intent', '/how-tos/intent-handoff'],
    ['Add a reference service', '/how-tos/add-reference-service'],
    ['Handle missing domains', '/how-tos/unsupported-requires'],
    ['Debug the port handoff', '/how-tos/debug-postmessage'],
    ['Verify an artifact', '/how-tos/verify-gateway-artifact'],
    ['Cache verified bytes', '/how-tos/implement-napplet-artifact-cache'],
    ['Place services on workers', '/how-tos/worker-placement'],
  ], true),
  section('Packages', [
    ['Choose crates', '/packages/'],
    ...packages.map(name => ['kehto-' + name, '/packages/' + name]),
  ]),
  section('Reference', [
    ['Rust API', '/reference/api'],
    ['Web to Rust lookup', '/reference/lookup'],
    ['Protocol revisions', '/reference/protocols'],
    ['Compatibility register', '/compatibility'],
    ['Media playback', '/media'],
    ['Gamepads', '/gamepad'],
    ['Model providers', '/llm'],
  ], true),
  section('Migration', [
    ['Moving a host from web', '/migrations/'],
    ['Event schema', '/migrations/NIP-5D-EVENT-SCHEMA'],
    ['ACL and saved state', '/migrations/ACL-MIGRATION'],
    ['Runtime', '/migrations/RUNTIME-MIGRATION'],
    ['Service handlers', '/migrations/SERVICES-MIGRATION'],
    ['Shell integration', '/migrations/SHELL-MIGRATION'],
  ], true),
  section('Policies', [
    ['Host responsibilities', '/policies/'],
    ['NIP-5D conformance', '/policies/NIP-5D-CONFORMANCE'],
    ['Shell resource policy', '/policies/SHELL-RESOURCE-POLICY'],
    ['Resource proxy', '/policies/RESOURCE-PROXY'],
    ['Draft contracts', '/policies/EXPERIMENTAL'],
  ], true),
  section('Maintainers', [
    ['Verification', '/guides/'],
    ['Troubleshooting', '/guides/troubleshooting'],
    ['Documentation site', '/guides/docs-site-runbook'],
    ['Release crates', '/maintainers/releasing'],
  ], true),
]

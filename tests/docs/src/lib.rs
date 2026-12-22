//! Compile and run the examples that developers copy from the manual.
//! The documentation gate checks that every Rust block is included here.

#[doc = include_str!("../../../README.md")]
pub mod readme {}

#[doc = include_str!("../../../crates/acl/README.md")]
pub mod crates_acl {}

#[doc = include_str!("../../../crates/conformance/README.md")]
pub mod crates_conformance {}

#[doc = include_str!("../../../crates/firewall/README.md")]
pub mod crates_firewall {}

#[doc = include_str!("../../../crates/mocks/README.md")]
pub mod crates_mocks {}

#[doc = include_str!("../../../crates/nip/README.md")]
pub mod crates_nip {}

#[doc = include_str!("../../../crates/rate-limit/README.md")]
pub mod crates_rate_limit {}

#[doc = include_str!("../../../crates/runtime/README.md")]
pub mod crates_runtime {}

#[doc = include_str!("../../../crates/services/README.md")]
pub mod crates_services {}

#[doc = include_str!("../../../crates/shell/README.md")]
pub mod crates_shell {}

#[doc = include_str!("../../../crates/wm/README.md")]
pub mod crates_wm {}

#[doc = include_str!("../../../docs/firewall-approvals.md")]
pub mod docs_firewall_approvals {}

#[doc = include_str!("../../../docs/gamepad.md")]
pub mod docs_gamepad {}

#[doc = include_str!("../../../docs/how-tos/add-reference-service.md")]
pub mod docs_how_tos_add_reference_service {}

#[doc = include_str!("../../../docs/how-tos/browser-approvals.md")]
pub mod docs_how_tos_browser_approvals {}

#[doc = include_str!("../../../docs/how-tos/grant-capability.md")]
pub mod docs_how_tos_grant_capability {}

#[doc = include_str!("../../../docs/how-tos/implement-napplet-artifact-cache.md")]
pub mod docs_how_tos_implement_napplet_artifact_cache {}

#[doc = include_str!("../../../docs/how-tos/intent-handoff.md")]
pub mod docs_how_tos_intent_handoff {}

#[doc = include_str!("../../../docs/how-tos/register-service.md")]
pub mod docs_how_tos_register_service {}

#[doc = include_str!("../../../docs/how-tos/unsupported-requires.md")]
pub mod docs_how_tos_unsupported_requires {}

#[doc = include_str!("../../../docs/how-tos/verify-gateway-artifact.md")]
pub mod docs_how_tos_verify_gateway_artifact {}

#[doc = include_str!("../../../docs/how-tos/worker-placement.md")]
pub mod docs_how_tos_worker_placement {}

#[doc = include_str!("../../../docs/llm.md")]
pub mod docs_llm {}

#[doc = include_str!("../../../docs/media.md")]
pub mod docs_media {}

#[doc = include_str!("../../../docs/migrations/ACL-MIGRATION.md")]
pub mod docs_migrations_acl_migration {}

#[doc = include_str!("../../../docs/migrations/RUNTIME-MIGRATION.md")]
pub mod docs_migrations_runtime_migration {}

#[doc = include_str!("../../../docs/migrations/SERVICES-MIGRATION.md")]
pub mod docs_migrations_services_migration {}

#[doc = include_str!("../../../docs/migrations/SHELL-MIGRATION.md")]
pub mod docs_migrations_shell_migration {}

#[doc = include_str!("../../../docs/packages/acl.md")]
pub mod docs_packages_acl {}

#[doc = include_str!("../../../docs/packages/conformance.md")]
pub mod docs_packages_conformance {}

#[doc = include_str!("../../../docs/packages/mocks.md")]
pub mod docs_packages_mocks {}

#[doc = include_str!("../../../docs/packages/wm.md")]
pub mod docs_packages_wm {}

#[doc = include_str!("../../../docs/tutorials/minimal-host-shell.md")]
pub mod docs_tutorials_minimal_host_shell {}

#[doc = include_str!("../../../docs/tutorials/runtime-implementation.md")]
pub mod docs_tutorials_runtime_implementation {}

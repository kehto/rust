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

#[doc = include_str!("../../../crates/nip/README.md")]
pub mod crates_nip {}

#[doc = include_str!("../../../crates/rate-limit/README.md")]
pub mod crates_rate_limit {}

#[doc = include_str!("../../../crates/wm/README.md")]
pub mod crates_wm {}

#[doc = include_str!("../../../docs/firewall-approvals.md")]
pub mod docs_firewall_approvals {}

#[doc = include_str!("../../../docs/gamepad.md")]
pub mod docs_gamepad {}

#[doc = include_str!("../../../docs/tutorials/minimal-host-shell.md")]
pub mod docs_tutorials_minimal_host_shell {}

#[doc = include_str!("../../../docs/tutorials/runtime-implementation.md")]
pub mod docs_tutorials_runtime_implementation {}

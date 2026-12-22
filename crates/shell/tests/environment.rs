//! Capability snapshots compared with the built JavaScript package.

use kehto_nip::verify_artifact;
use kehto_shell::{
    CapabilityHooks, OriginIdentity, ShellCapabilities, ShellDomainState, ShellEnvironment,
    build_shell_capabilities, get_shell_domain_state, resolve_shell_environment,
};
use serde_json::{Value, to_value};

fn identity() -> OriginIdentity {
    let event = serde_json::from_str(include_str!("fixtures/theme.json")).unwrap();
    let artifact = verify_artifact(&event, include_bytes!("fixtures/artifact.html")).unwrap();
    OriginIdentity::from(&artifact)
}

fn names<const N: usize>(values: [&str; N]) -> Vec<String> {
    values.map(str::to_owned).into()
}

#[test]
fn web_defaults_and_host_policy_intersection() {
    let web: Value = serde_json::from_str(include_str!("fixtures/web-shell.json")).unwrap();
    let native = build_shell_capabilities(&CapabilityHooks::default(), &[]);
    assert_eq!(to_value(native).unwrap(), web["capabilities"]);

    let hooks = CapabilityHooks {
        disabled_domains: names(["notify"]),
        resolve_environment: Some(Box::new(|id, available| {
            assert_eq!(id.d_tag, "theme");
            assert!(!available.capabilities.supports("notify"));
            ShellEnvironment {
                capabilities: ShellCapabilities {
                    domains: names(["count", "shell", "notify", "theme", "unknown", "storage"]),
                },
                services: names(["count", "theme", "private"]),
            }
        })),
        ..Default::default()
    };
    let services = names(["theme", "config", "count", "private"]);
    let grants = names(["count", "shell", "theme", "notify", "config"]);
    let env = resolve_shell_environment(&hooks, &services, &identity(), &grants);
    assert_eq!(to_value(env).unwrap(), web["custom"]);
}

#[test]
fn unavailable_or_disabled_domains_are_distinct_from_missing_configuration() {
    let hooks = CapabilityHooks {
        disabled_domains: names(["notify"]),
        unconfigured_domains: names(["identity", "notify"]),
        ..Default::default()
    };
    assert_eq!(
        get_shell_domain_state(&hooks, &[], "identity"),
        ShellDomainState::Unconfigured
    );
    assert_eq!(
        get_shell_domain_state(&hooks, &[], "notify"),
        ShellDomainState::Disabled
    );
    assert_eq!(
        get_shell_domain_state(&hooks, &[], "config"),
        ShellDomainState::Disabled
    );
    assert_eq!(
        get_shell_domain_state(&hooks, &names(["config"]), "config"),
        ShellDomainState::Supported
    );
    let env = resolve_shell_environment(&hooks, &[], &identity(), &[]);
    assert!(env.capabilities.domains.is_empty());
    assert!(env.services.is_empty());
}

#[test]
fn dynamic_backend_probes_influence_discovery_and_host_configuration_independently() {
    let services = names(["upload", "serial", "webrtc", "link", "config"]);
    let hooks = CapabilityHooks {
        is_available: Some(Box::new(|d| match d {
            "upload" | "serial" => false,
            "webrtc" => panic!("device detached"),
            _ => true,
        })),
        is_configured: Some(Box::new(|d| d != "config")),
        ..Default::default()
    };
    let env = resolve_shell_environment(&hooks, &services, &identity(), &services);
    assert_eq!(env.capabilities.domains, ["config", "link"]);
    assert_eq!(env.services, ["link", "config"]);
    assert_eq!(
        get_shell_domain_state(&hooks, &services, "upload"),
        ShellDomainState::Disabled
    );
    assert_eq!(
        get_shell_domain_state(&hooks, &services, "config"),
        ShellDomainState::Unconfigured
    );
    assert_eq!(
        get_shell_domain_state(&hooks, &services, "link"),
        ShellDomainState::Supported
    );
    let broken = CapabilityHooks {
        resolve_environment: Some(Box::new(|_, _| panic!("policy unavailable"))),
        ..Default::default()
    };
    assert_eq!(
        resolve_shell_environment(&broken, &services, &identity(), &services),
        ShellEnvironment::default()
    );
}

use crate::{
    PermissionCategory, PermissionError, PermissionPolicyOptions, PermissionRequirement,
    PermissionScope, PermissionScopeKind,
};
use url::{Host, Url};

// JavaScript string limits are measured in UTF-16 code units.
pub(crate) fn valid_text(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.encode_utf16().take(max + 1).count() <= max
        && !value.bytes().any(|byte| byte.is_ascii_control())
}

pub(crate) fn valid_domain(value: &str) -> bool {
    value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn virtual_path(value: &str) -> Result<(), PermissionError> {
    if !value.starts_with('/') || value.contains(['\\', '%', '?', '#']) {
        return Err(PermissionError::InvalidPath);
    }
    if value != "/"
        && value[1..]
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(PermissionError::InvalidSegment);
    }
    Ok(())
}

fn origin(value: &str) -> Result<String, PermissionError> {
    let url = Url::parse(value).map_err(|_| PermissionError::InvalidOrigin)?;
    if !matches!(url.scheme(), "https" | "http" | "wss" | "ws")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || !url.query().unwrap_or_default().is_empty()
        || !url.fragment().unwrap_or_default().is_empty()
        || url.host_str().unwrap_or_default().contains('*')
    {
        return Err(PermissionError::InvalidOrigin);
    }
    Ok(url.origin().ascii_serialization())
}

fn ice_host(value: &str) -> Option<Host<String>> {
    let valid = if let Some(address) = value.strip_prefix('[') {
        address
            .strip_suffix(']')?
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b':')
    } else {
        // The web binding uses Unicode simple case folding for [a-z].
        // Kelvin sign and long s fold to ASCII letters in DNS names.
        value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | 'K' | 'ſ'))
    };
    if !valid {
        return None;
    }
    Host::parse(value).ok()
}

// Accept the web host's restricted ICE URI grammar before canonicalizing the host.
// Using an unrestricted URL parser first could erase credentials or path syntax.
fn ice_endpoint(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let (scheme, address) = lower.split_once(':')?;
    let default_port = match scheme {
        "stun" | "turn" => 3478,
        "stuns" | "turns" => 5349,
        _ => return None,
    };
    let (authority, transport) = match address.split_once('?') {
        None => (address, ""),
        Some((host, "transport=udp")) if scheme.starts_with("turn") => (host, "?transport=udp"),
        Some((host, "transport=tcp")) if scheme.starts_with("turn") => (host, "?transport=tcp"),
        _ => return None,
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, digits)) if !authority.ends_with(']') => {
            if digits.len() > 5 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (host, digits.parse::<u16>().ok().filter(|n| *n != 0)?)
        }
        _ => (authority, default_port),
    };
    let host = ice_host(host)?;
    Some(format!("{scheme}:{host}:{port}{transport}"))
}

/// Normalize a scope for policy comparison without changing the service payload.
///
/// ```
/// use kehto_firewall::{normalize_permission_scope, PermissionScope};
/// let input = PermissionScope::origin("HTTPS://EXAMPLE.COM:443");
/// assert_eq!(normalize_permission_scope(&input)?.value, "https://example.com");
/// # Ok::<(), kehto_firewall::PermissionError>(())
/// ```
pub fn normalize_permission_scope(
    scope: &PermissionScope,
) -> Result<PermissionScope, PermissionError> {
    if !valid_text(&scope.value, 4096) {
        return Err(PermissionError::InvalidScope);
    }
    let value = match scope.kind {
        PermissionScopeKind::Origin => origin(&scope.value)?,
        PermissionScopeKind::Ice => {
            ice_endpoint(&scope.value).ok_or(PermissionError::InvalidIceEndpoint)?
        }
        PermissionScopeKind::Directory | PermissionScopeKind::Exact => {
            if scope.kind == PermissionScopeKind::Directory || scope.value.starts_with('/') {
                virtual_path(&scope.value)?;
            }
            scope.value.clone()
        }
    };
    Ok(PermissionScope {
        kind: scope.kind,
        value,
    })
}

/// Validate a requirement's domain, operation, scope and host category registration.
///
/// Only interface access uses the bare operation `access`. All other operations
/// begin with the domain and a dot, for example `fs.read`.
pub fn normalize_requirement(
    value: &PermissionRequirement,
    options: &PermissionPolicyOptions,
) -> Result<PermissionRequirement, PermissionError> {
    if !valid_domain(&value.domain) || !valid_text(&value.operation, 128) {
        return Err(PermissionError::InvalidOperation);
    }
    let scope = normalize_permission_scope(&value.scope)?;
    if value.category == PermissionCategory::Interface {
        if value.operation != "access"
            || scope.kind != PermissionScopeKind::Exact
            || scope.value != value.domain
        {
            return Err(PermissionError::InvalidInterface);
        }
    } else {
        if !matches!(value.operation.split_once('.'), Some((prefix, suffix)) if prefix == value.domain && !suffix.is_empty())
        {
            return Err(PermissionError::OperationMismatch);
        }
        let network = matches!(
            scope.kind,
            PermissionScopeKind::Origin | PermissionScopeKind::Ice
        );
        match &value.category {
            PermissionCategory::Network if !network => return Err(PermissionError::InvalidNetwork),
            PermissionCategory::Resource if network => {
                return Err(PermissionError::InvalidResource);
            }
            PermissionCategory::Extension(name)
                if scope.kind != PermissionScopeKind::Exact
                    || !options.extensions.contains(&format!("extension:{name}")) =>
            {
                return Err(PermissionError::UnknownCategory);
            }
            _ => {}
        }
    }
    Ok(PermissionRequirement {
        scope,
        ..value.clone()
    })
}

pub(crate) fn matches_scope(granted: &PermissionScope, requested: &PermissionScope) -> bool {
    granted == requested
        || (granted.kind == PermissionScopeKind::Directory
            && requested.value.starts_with('/')
            && (granted.value == "/"
                || requested
                    .value
                    .strip_prefix(&granted.value)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))))
}

//! Read-only account queries. Only the host knows how to reach a signer.

use crate::approval::{approval_failure, resource};
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Access flags published for an account relay.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelayPermission {
    /// Whether this account reads from the relay.
    pub read: bool,
    /// Whether this account publishes to the relay.
    pub write: bool,
}

/// Only NAP-IDENTITY profile fields cross the service boundary.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileData {
    /// Short account name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Account display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Plain text biography.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// Avatar URL, subject to resource policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// Banner URL, subject to resource policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    /// NIP-05 identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nip05: Option<String>,
    /// Lightning address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lud16: Option<String>,
    /// Website URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
}

/// A receipt shared by the shell user.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZapReceipt {
    /// Receipt event identifier.
    pub event_id: String,
    /// Sender public key.
    pub sender: String,
    /// Millisatoshis received.
    pub amount: u64,
    /// Optional message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Public badge metadata selected by the host.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Badge {
    /// Badge definition identifier.
    pub id: String,
    /// Public key of the issuer.
    pub awarded_by: String,
    /// Badge name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Plain text description.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Badge image URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Smaller image URLs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbs: Option<Vec<String>>,
}

/// Read account data using the current public key and the original request.
/// Errors are private to the host. The wire exposes only an operation name.
pub type IdentityQuery<T> = Box<dyn FnMut(&str, &Value) -> Result<T, String> + Send>;

/// Look up a list by list type, account public key and request.
pub type ListQuery = Box<dyn FnMut(&str, &str, &Value) -> Result<Vec<String>, String> + Send>;

/// Optional read providers. Missing providers return the corresponding empty
/// list, map or nullable profile. The API accepts no signing key.
#[derive(Default)]
pub struct IdentityServiceOptions {
    /// Fetch the connected signer's public key. An absent signer returns `""`.
    pub get_public_key: Option<Box<dyn FnMut() -> Result<String, String> + Send>>,
    /// Current relay read/write preferences.
    pub get_relays: Option<IdentityQuery<BTreeMap<String, RelayPermission>>>,
    /// Kind 0 metadata.
    pub get_profile: Option<IdentityQuery<Option<ProfileData>>>,
    /// Followed accounts.
    pub get_follows: Option<IdentityQuery<Vec<String>>>,
    /// Entries from an explicitly named list.
    pub get_list: Option<ListQuery>,
    /// Selected receipts.
    pub get_zaps: Option<IdentityQuery<Vec<ZapReceipt>>>,
    /// Muted accounts.
    pub get_mutes: Option<IdentityQuery<Vec<String>>>,
    /// Blocked accounts.
    pub get_blocked: Option<IdentityQuery<Vec<String>>>,
    /// Badges awarded to this account.
    pub get_badges: Option<IdentityQuery<Vec<Badge>>>,
}

impl IdentityServiceOptions {
    /// Start with a public key provider. All other reads return empty snapshots.
    pub fn new(get_public_key: impl FnMut() -> Result<String, String> + Send + 'static) -> Self {
        Self {
            get_public_key: Some(Box::new(get_public_key)),
            ..Self::default()
        }
    }

    fn pubkey(&mut self) -> String {
        self.get_public_key
            .as_mut()
            .and_then(|get| get().ok())
            .unwrap_or_default()
    }

    fn read(&mut self, operation: &str, key: &str, msg: &Value) -> Result<Value, String> {
        fn query<T: Serialize + Default>(
            source: &mut Option<IdentityQuery<T>>,
            key: &str,
            msg: &Value,
        ) -> Result<Value, String> {
            let data = source
                .as_mut()
                .map(|get| get(key, msg))
                .transpose()?
                .unwrap_or_default();
            Ok(json!(data))
        }
        match operation {
            "identity.getPublicKey" => Ok(json!(key)),
            "identity.getRelays" => query(&mut self.get_relays, key, msg),
            "identity.getProfile" => query(&mut self.get_profile, key, msg),
            "identity.getFollows" => query(&mut self.get_follows, key, msg),
            "identity.getMutes" => query(&mut self.get_mutes, key, msg),
            "identity.getBlocked" => query(&mut self.get_blocked, key, msg),
            "identity.getZaps" => query(&mut self.get_zaps, key, msg),
            "identity.getBadges" => query(&mut self.get_badges, key, msg),
            _ => {
                let list_type = msg["listType"].as_str().unwrap_or_default();
                let entries = self
                    .get_list
                    .as_mut()
                    .map(|get| get(list_type, key, msg))
                    .transpose()?
                    .unwrap_or_default();
                Ok(json!(entries))
            }
        }
    }
}

/// A NAP-IDENTITY handler. The shell reports sign-in and sign-out changes to
/// the runtime separately from these request-scoped snapshots.
pub struct IdentityService {
    options: IdentityServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
}

/// Create a service exposing only read methods for the shell user's account.
///
/// ```
/// use kehto_services::{IdentityServiceOptions, create_identity_service};
/// use kehto_runtime::ServiceHandler;
/// use serde_json::json;
///
/// let mut identity = create_identity_service(IdentityServiceOptions::default());
/// identity.handle_message("feed", &json!({"type":"identity.getPublicKey","id":"q1"}),
///     &mut |reply| assert_eq!(reply["pubkey"], ""));
/// ```
pub fn create_identity_service(options: IdentityServiceOptions) -> IdentityService {
    IdentityService {
        options,
        runtime: None,
    }
}

fn fallback(operation: &str) -> Option<(&'static str, Value)> {
    Some(match operation {
        "identity.getPublicKey" => ("pubkey", json!("")),
        "identity.getRelays" => ("relays", json!({})),
        "identity.getProfile" => ("profile", Value::Null),
        "identity.getFollows" | "identity.getMutes" | "identity.getBlocked" => {
            ("pubkeys", json!([]))
        }
        "identity.getList" => ("entries", json!([])),
        "identity.getZaps" => ("zaps", json!([])),
        "identity.getBadges" => ("badges", json!([])),
        _ => return None,
    })
}

impl ServiceHandler for IdentityService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("identity", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }

    fn on_unregistered(&mut self) {
        self.runtime = None;
    }

    fn handle_message(&mut self, window_id: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let operation = message["type"].as_str().unwrap_or_default();
        let Some((field, empty)) = fallback(operation) else {
            return;
        };
        let mut reply = json!({
            "type":format!("{operation}.result"),
            "id":message["id"].as_str().unwrap_or_default(),
            (field):empty,
        });
        let requirements = [
            PermissionRequirement::interface("identity"),
            resource("identity", operation, "identity:current-account"),
        ];
        if let Some(context) = &self.runtime
            && let Err(reason) = context.authorize_operation(window_id, operation, &requirements)
        {
            if field != "pubkey" {
                reply["error"] = approval_failure(reason, "policy denied").into();
            }
            send(reply);
            return;
        }

        let key = self.options.pubkey();
        match self.options.read(operation, &key, message) {
            Ok(data) => reply[field] = data,
            Err(_) => reply["error"] = format!("{operation} failed").into(),
        }
        // A host provider can change the active account while resolving a query.
        if self.runtime.is_none() || self.options.pubkey() == key {
            send(reply);
        }
    }
}

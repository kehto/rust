//! NAP-INTENT. Only the authenticated host lookup supplies a delivery's sender.
//! Contract checked against napplet/naps master at 005a70f.

mod catalog;
mod types;

pub use catalog::*;
pub use types::*;

use crate::{approval::resource, approval_failure};
use kehto_firewall::PermissionRequirement;
use kehto_runtime::{ServiceDescriptor, ServiceHandler, ServiceRuntimeContext};
use serde_json::{Value, json};
use std::sync::Arc;

/// Resolve the verified source's catalog ID by authenticated window ID.
pub type ResolveIntentSender = dyn Fn(&str) -> Option<String> + Send;

/// Dependencies for a NAP-INTENT service.
pub struct IntentServiceOptions<R> {
    /// Installed catalog and host selection policy.
    pub resolver: R,
    /// Resolve the endpoint to its verified manifest identity.
    pub resolve_sender: Box<ResolveIntentSender>,
}

impl<R> IntentServiceOptions<R> {
    /// Pair an installed catalog resolver with a verified sender lookup.
    pub fn new(
        resolver: R,
        resolve_sender: impl Fn(&str) -> Option<String> + Send + 'static,
    ) -> Self {
        Self {
            resolver,
            resolve_sender: Box::new(resolve_sender),
        }
    }
}

/// A registered NAP-INTENT service.
pub struct IntentService<R> {
    options: IntentServiceOptions<R>,
    runtime: Option<ServiceRuntimeContext>,
    unsubscribe: Option<IntentUnsubscribe>,
}

impl<R> Drop for IntentService<R> {
    fn drop(&mut self) {
        if let Some(unsubscribe) = self.unsubscribe.take() {
            unsubscribe();
        }
    }
}

/// Construct a handler for `intent.invoke`, `intent.available` and `intent.handlers`.
/// The resolver owns accepted work, which survives the source closing.
///
/// ```
/// use kehto_services::{CatalogIntentResolverOptions, create_catalog_intent_resolver,
///     IntentServiceOptions, create_intent_service, IntentError};
/// let resolver = create_catalog_intent_resolver(CatalogIntentResolverOptions::new(
///     || Ok(vec![]), |_| Err(IntentError::Rejected)
/// ));
/// let catalog_ids = std::collections::BTreeMap::from([("w", "catalog-reader")]);
/// let _service = create_intent_service(IntentServiceOptions::new(resolver,
///     move |id| catalog_ids.get(id).map(|name| name.to_string())));
/// ```
pub fn create_intent_service<R: IntentResolver>(
    options: IntentServiceOptions<R>,
) -> IntentService<R> {
    IntentService {
        options,
        runtime: None,
        unsubscribe: None,
    }
}

impl<R: IntentResolver> IntentService<R> {
    fn invoke(&self, window: &str, input: &Value) -> Result<Value, String> {
        let request: IntentRequest =
            serde_json::from_value(input.clone()).map_err(|_| "invalid convention")?;
        request.validate().map_err(|error| error.to_string())?;
        let sender = (self.options.resolve_sender)(window)
            .filter(|s| !s.is_empty())
            .ok_or("invoke rejected")?;
        let target = request.handler.as_deref().unwrap_or(&request.archetype);
        let scope = format!("intent:target:{target}:action:{}", request.action);
        let requirements = [
            PermissionRequirement::interface("intent"),
            resource("intent", "intent.invoke", &scope),
        ];
        let signal = match &self.runtime {
            Some(runtime) => runtime
                .authorize_with_signal(window, "intent.invoke", &requirements)
                .map_err(|status| approval_failure(status, "invoke rejected"))?,
            None => Default::default(),
        };
        if (self.options.resolve_sender)(window).as_ref() != Some(&sender) {
            return Err("invoke rejected".into());
        }
        let context = IntentResolverContext {
            sender,
            source_window_id: Some(window.into()),
            signal,
        };
        let accepted =
            self.options
                .resolver
                .invoke(&request, &context)
                .map_err(|error| match error {
                    IntentError::CatalogUnavailable => "invoke rejected".into(),
                    other => other.to_string(),
                })?;
        Ok(
            json!({"ok":true,"archetype":accepted.archetype,"action":accepted.action,
                  "handler":accepted.handler,"convention":accepted.convention}),
        )
    }

    fn available(&self, id: &str, archetype: &str) -> Value {
        let result = if archetype.is_empty() {
            Err("invalid archetype")
        } else {
            self.options
                .resolver
                .available(archetype)
                .map_err(|_| "catalog unavailable")
        };
        match result {
            Ok(availability) => {
                json!({"type":"intent.available.result","id":id,"availability":availability})
            }
            Err(error) => {
                let empty = IntentAvailability {
                    archetype: archetype.into(),
                    ..Default::default()
                };
                json!({"type":"intent.available.result","id":id,"availability":empty,"error":error})
            }
        }
    }
}

impl<R: IntentResolver> ServiceHandler for IntentService<R> {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("intent", "1.0.0")
    }

    fn handle_message(&mut self, window: &str, message: &Value, send: &mut dyn FnMut(Value)) {
        let id = message["id"].as_str().unwrap_or_default();
        match message["type"].as_str() {
            Some("intent.invoke") => {
                let result = self
                    .invoke(window, &message["request"])
                    .unwrap_or_else(|error| json!({"ok":false,"error":error}));
                send(json!({"type":"intent.invoke.result","id":id,"result":result}));
            }
            Some("intent.available") => {
                send(self.available(id, message["archetype"].as_str().unwrap_or_default()))
            }
            Some("intent.handlers") => send(match self.options.resolver.handlers() {
                Ok(handlers) => {
                    json!({"type":"intent.handlers.result","id":id,"handlers":handlers})
                }
                Err(_) => {
                    json!({"type":"intent.handlers.result","id":id,"handlers":[],"error":"catalog unavailable"})
                }
            }),
            _ => {}
        }
    }

    fn on_registered(&mut self, runtime: ServiceRuntimeContext) {
        self.on_unregistered();
        self.runtime = Some(runtime.clone());
        self.unsubscribe = self
            .options
            .resolver
            .on_changed(Arc::new(move |availability| {
                let change = json!({"type":"intent.changed","availability":availability});
                for window in runtime.list_window_ids() {
                    runtime.send_to_eligible_napplet(&window, change.clone());
                }
            }));
    }

    fn on_unregistered(&mut self) {
        if let Some(unsubscribe) = self.unsubscribe.take() {
            unsubscribe();
        }
        self.runtime = None;
    }
}

//! NAP-LISTS, napplet/naps #68 at 7cf00cd.

mod rules;
mod types;

pub use rules::mutate_nip65;
pub use types::*;

use crate::permissions_enabled;
use kehto_runtime::{
    ServiceDescriptor, ServiceHandler, ServiceRuntimeContext, UnrecognizedTypeDiagnostic,
};
use serde_json::{Value, json};

const LEGACY: &str = "[FW-LISTS-LEGACY-001] Configure immutable LISTS mutation planning for approval-aware list changes. Warning once per service instance.";

/// A NAP-LISTS handler using host-authorized read-modify-sign-publish hooks.
pub struct ListsService {
    options: ListsServiceOptions,
    runtime: Option<ServiceRuntimeContext>,
    ignored: UnrecognizedTypeDiagnostic,
}

/// Install only the list operations your host can perform safely. Expose the
/// same support registry to the planner and to `supported`.
///
/// ```
/// use kehto_services::{ListsServiceOptions,create_lists_service,ListSupport,ListItemType};
/// let relay_list = ListSupport{kind:10002,name:"relay-list-metadata".into(),addressable:false,
///     supported_item_types:Some(vec![ListItemType::Relay]),private_items:Some(false)};
/// let _service = create_lists_service(ListsServiceOptions{
///     supported:Some(Box::new(move |_| Ok(vec![relay_list.clone()]))),
///     ..Default::default()
/// });
/// ```
pub fn create_lists_service(options: ListsServiceOptions) -> ListsService {
    ListsService {
        options,
        runtime: None,
        ignored: Default::default(),
    }
}

struct Mutation {
    list: ListRef,
    items: Vec<ListItem>,
    options: Option<ListOptions>,
}

impl Mutation {
    fn parse(message: &Value) -> Result<Self, &'static str> {
        let list: ListRef =
            serde_json::from_value(message["list"].clone()).map_err(|_| "invalid-list-ref")?;
        let items: Vec<ListItem> =
            serde_json::from_value(message["items"].clone()).map_err(|_| "invalid-item")?;
        let options = message
            .get("options")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()
            .map_err(|_| "invalid-list-ref")?;
        list.check(&items)?;
        Ok(Self {
            list,
            items,
            options,
        })
    }
}

impl ListsService {
    fn supported(&mut self, window: &str) -> Value {
        let empty = json!({"lists":[]});
        let Some(lookup) = &mut self.options.supported else {
            return empty;
        };
        let Ok(context) =
            ListsServiceContext::local(self.runtime.as_ref(), window, "lists", "lists.supported")
                .and_then(|ctx| {
                    ctx.check()?;
                    Ok(ctx)
                })
        else {
            return empty;
        };
        let result = lookup(&context);
        if context.signal.aborted() {
            return empty;
        }
        match result {
            Ok(lists) => json!({"lists":lists}),
            Err(error) => json!({"error":error}),
        }
    }

    fn mutate(
        &mut self,
        window: &str,
        kind: &str,
        message: &Value,
    ) -> Result<ListMutationResult, &'static str> {
        let hook = if kind == "lists.add" {
            &mut self.options.add
        } else {
            &mut self.options.remove
        };
        let Some(hook) = hook else {
            // A missing operation is distinct from an installed hook rejecting
            // an unsupported kind, for which ListRef::resolve emits unsupported-list.
            return Ok(ListMutationResult {
                supported: Some(vec![]),
                ..ListMutationResult::failure("unsupported", &format!("{kind} unavailable"))
            });
        };
        let request = match Mutation::parse(message) {
            Ok(input) => input,
            Err(error) => return Ok(ListMutationResult::failure(error, error)),
        };
        let options = request.options.as_ref();
        let plan;
        let context = if let Some(runtime) = self
            .runtime
            .as_ref()
            .filter(|r| permissions_enabled(Some(r)))
        {
            let planner = self
                .options
                .plan_mutation
                .as_ref()
                .ok_or("list-unavailable")?;
            plan = match planner(&request.list, &request.items, options) {
                Ok(plan) => plan,
                Err(result) => return Ok(*result),
            };
            if plan.resource.is_empty() || plan.relays.is_empty() {
                return Err("list-unavailable");
            }
            ListsServiceContext::authorized(
                runtime,
                window,
                "lists",
                kind,
                &[&plan.resource],
                Some(&plan.relays),
            )?
        } else {
            self.options.warning.warn_once(LEGACY);
            ListsServiceContext::host_only(window)
        };
        context.check()?;
        let result = hook(&request.list, &request.items, options, &context);
        context.check()?;
        Ok(result)
    }
}

impl ServiceHandler for ListsService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor::new("lists", "1.0.0")
    }

    fn on_registered(&mut self, context: ServiceRuntimeContext) {
        self.runtime = Some(context);
    }
    fn on_unregistered(&mut self) {
        self.runtime = None;
    }

    fn handle_message(&mut self, window: &str, input: &Value, send: &mut dyn FnMut(Value)) {
        let kind = input["type"].as_str().unwrap_or_default();
        let mut reply = match kind {
            "lists.supported" => self.supported(window),
            "lists.add" | "lists.remove" => {
                let result = self.mutate(window, kind, input).unwrap_or_else(|reason| {
                    ListMutationResult::failure("list-unavailable", reason)
                });
                json!(result)
            }
            _ => {
                if let Some(warning) = self.ignored.report("lists", kind) {
                    eprintln!("{warning}");
                }
                return;
            }
        };
        reply["id"] = input["id"].as_str().unwrap_or_default().into();
        reply["type"] = format!("{kind}.result").into();
        send(reply);
    }
}

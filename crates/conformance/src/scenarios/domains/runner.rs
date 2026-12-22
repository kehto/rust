//! Drive requests, bind opaque results, trigger backend events and judge responses.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::semantics;
use crate::{
    CASES, CheckStatus, CollectContext, ConformanceProfile, DomainCoverage, DomainInventory,
    OperationCase, OperationCoverage, OperationResult, ProbeMessage, ProbeSpec, PushCase,
    WireDirection, domain_cases, domain_pushes,
};

#[derive(Default)]
pub(super) struct DomainRun {
    pub(super) replies: BTreeMap<String, Value>,
    pub(super) wire: Vec<Value>,
    pub(super) semantic: Vec<Value>,
    pub(super) push: Vec<Value>,
    pub(super) rules: Vec<String>,
    pub(super) deliveries: usize,
    outcomes: BTreeMap<String, (bool, bool)>,
}

pub(super) fn case(id: &str) -> &'static OperationCase {
    CASES
        .iter()
        .find(|row| row.id == id)
        .expect("known reference case")
}

fn correlated<'a>(
    name: &str,
    item: &OperationCase,
    messages: &'a [ProbeMessage],
) -> Result<Option<&'a Value>, String> {
    let own = messages.iter().filter(|message| message.endpoint == name);
    let Some(expected) = &item.reply else {
        let prefix = format!("{}.", item.message_type());
        if let Some(stray) = own.map(|m| &m.envelope).find(|e| {
            e["type"]
                .as_str()
                .is_some_and(|kind| kind.starts_with(&prefix))
        }) {
            return Err(format!("One-way operation received {}", stray["type"]));
        }
        return Ok(None);
    };
    let mut matching = own.filter(|message| message.envelope["id"] == item.envelope["id"]);
    let reply = &matching.next().ok_or("Missing correlated reply")?.envelope;
    if matching.next().is_some() {
        return Err("Duplicate reply to a single request".into());
    }
    if reply["type"] != *expected {
        return Err(format!("Expected {expected}, received {}", reply["type"]));
    }
    if reply.get("error").is_some() && !item.allow_error {
        return Err(format!("Unexpected error {}", reply["error"]));
    }
    Ok(Some(reply))
}

impl DomainRun {
    pub(super) fn collect(ctx: &mut CollectContext<'_>, domain: &str) -> Result<Self, String> {
        let endpoint = format!("domain-{domain}");
        ctx.bind(&ProbeSpec::new(&endpoint, [domain]))?;
        let mut run = Self::default();
        for item in
            domain_cases(domain).filter(|item| !domain_pushes(domain).any(|p| p.uses(&item.id)))
        {
            run.send(ctx, &endpoint, item);
        }
        for push in domain_pushes(domain) {
            run.observe(ctx, &endpoint, push);
        }
        ctx.destroy_endpoint(&endpoint);
        Ok(run)
    }

    fn send(
        &mut self,
        ctx: &mut CollectContext<'_>,
        endpoint: &str,
        item: &OperationCase,
    ) -> Vec<ProbeMessage> {
        let request = ctx.prepare_request(item, &self.replies);
        let messages = ctx.send(endpoint, &request);
        let response = correlated(endpoint, item, &messages);
        let mut valid = response.is_ok();
        if let Err(problem) = &response {
            self.wire.push(json!({"case":item.id,"problem":problem}));
        }
        let reply = response.ok().flatten();
        if let Some(record) = reply {
            self.replies.insert(item.id.clone(), record.clone());
        }
        if let Some(rule) = item.semantic_rule() {
            self.rules.push(rule.to_owned());
            valid &= reply
                .is_some_and(|reply| semantics::operation(item, &request, reply, &self.replies));
            if !valid {
                self.semantic
                    .push(json!({"case":item.id,"rule":rule,"observed":reply}));
            }
        }
        self.outcomes
            .insert(item.id.clone(), (valid, item.semantic_rule().is_some()));
        messages
    }

    fn observe(&mut self, ctx: &mut CollectContext<'_>, endpoint: &str, push: &PushCase) {
        let subscribed = push
            .subscribe
            .as_ref()
            .map(|id| self.send(ctx, endpoint, case(id)));
        let trigger = |ctx: &mut CollectContext<'_>, replies: &BTreeMap<String, Value>| {
            let action = push.trigger.as_ref()?;
            ctx.trigger(
                &action.control,
                &json!({
                    "endpoint":endpoint, "payload":action.payload,
                    "subscription":push.subscribe.as_ref().and_then(|id| replies.get(id)),
                    "replies":replies
                }),
            )
        };
        let observed = if push.trigger.is_some() {
            trigger(ctx, &self.replies)
        } else {
            subscribed
        };
        if observed.is_none() && ctx.variant.profile == ConformanceProfile::Minimal {
            // A minimal backend may offer no push driver. The subscription
            // still needs its real teardown, including a one-way close.
            if let Some(id) = &push.unsubscribe {
                self.send(ctx, endpoint, case(id));
            }
            return;
        }
        self.deliveries += 1;
        let mut fields = push.fields.clone();
        if push.message_type == "cvm.event" {
            // The test server and MCP server-request id belong to the target.
            let request = ctx.prepare_request(case("cvm/request-session"), &self.replies);
            fields.insert("server".into(), request["server"].clone());
        }
        let matching = observed.as_deref().unwrap_or_default().iter().find(|msg| {
            msg.endpoint == endpoint
                && msg.envelope["type"] == push.message_type
                && fields.iter().all(|(key, value)| {
                    if push.id == "cvm/server-request" && key == "message" {
                        let rpc = &msg.envelope[key];
                        rpc["jsonrpc"] == value["jsonrpc"]
                            && rpc["method"] == value["method"]
                            && (rpc["id"].is_string() || rpc["id"].is_i64())
                    } else {
                        msg.envelope.get(key) == Some(value)
                    }
                })
        });
        let event = matching.map(|message| &message.envelope);
        if let Some(message) = event {
            self.replies.insert(push.id.clone(), message.clone());
        } else {
            self.push.push(json!({
                "push":push.id, "problem":if observed.is_none() {"Host control unavailable"} else {"No matching event"}
            }));
        }
        for id in &push.then {
            self.send(ctx, endpoint, case(id));
        }
        if let Some(rule) = &push.rule {
            self.rules.push(rule.clone());
            if !event.is_some_and(|message| semantics::push(push, message, &self.replies)) {
                self.semantic
                    .push(json!({"push":push.id,"rule":rule,"observed":event}));
            }
        }
        if let Some(id) = &push.unsubscribe {
            self.send(ctx, endpoint, case(id));
            if trigger(ctx, &self.replies).is_some_and(|messages| {
                messages
                    .iter()
                    .any(|m| m.endpoint == endpoint && m.envelope["type"] == push.message_type)
            }) {
                self.push
                    .push(json!({"push":push.id,"problem":"Event delivered after unsubscribe"}));
            }
        }
    }

    pub(super) fn coverage(&self, inventory: &DomainInventory) -> DomainCoverage {
        let domain = &inventory.domain;
        let mut drift = inventory.drift.clone();
        let mut operations = Vec::new();
        for operation in &inventory.operations {
            let mut cases = Vec::new();
            let mut coverage = OperationCoverage::Uncovered;
            let mut passed = true;
            for probe in
                domain_cases(domain).filter(|case| case.message_type() == operation.message_type)
            {
                if let Some(&(valid, semantic)) = self.outcomes.get(&probe.id) {
                    cases.push(probe.id.clone());
                    passed &= valid;
                    coverage = coverage.max(if semantic {
                        OperationCoverage::NapSpec
                    } else {
                        OperationCoverage::WireContract
                    });
                }
            }
            let status = if cases.is_empty() {
                drift.push(format!("{} has no runnable case", operation.message_type));
                CheckStatus::Skip
            } else if passed {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            };
            operations.push(OperationResult {
                message_type: operation.message_type.clone(),
                direction: WireDirection::ToRuntime,
                sources: operation.sources.clone(),
                coverage,
                cases,
                status,
                note: None,
            });
        }
        DomainCoverage {
            domain: domain.clone(),
            advertised: true,
            tested: operations.iter().any(|op| op.status == CheckStatus::Pass),
            authority_class: operations
                .iter()
                .map(|op| op.coverage)
                .max()
                .unwrap_or(OperationCoverage::Uncovered),
            authority: Some(format!("nap-{domain}")),
            operations,
            drift,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::INVENTORY;

    #[test]
    fn one_failed_case_marks_the_entire_operation_failed() {
        let inventory = INVENTORY.iter().find(|row| row.domain == "theme").unwrap();
        let mut run = DomainRun::default();
        run.outcomes.insert("theme/get".into(), (true, true));
        run.outcomes
            .insert("theme/get-after-change".into(), (false, false));
        let coverage = run.coverage(inventory);
        assert_eq!(coverage.operations[0].status, CheckStatus::Fail);
        assert_eq!(coverage.operations[0].cases.len(), 2);
        assert_eq!(coverage.authority_class, OperationCoverage::NapSpec);
        assert!(!coverage.tested);
    }
}

//! Golden replies from the built kehto/web modules. Regenerate with relay_web.mjs.

use kehto_runtime::{RelaySubscriptionHandle, ServiceHandler};
use kehto_services::{
    CacheServiceOptions, CoordinatedRelayOptions, CountRequest, RelayCallback, RelayDelivery,
    RelayPoolServiceOptions, create_coordinated_relay, create_count_service,
    create_relay_pool_service,
};
use serde_json::{Value, json};

struct Pool(Value);

impl RelayPoolServiceOptions for Pool {
    fn subscribe(
        &mut self,
        _: &[Value],
        callback: RelayCallback,
        _: &[String],
        _: bool,
    ) -> Result<RelaySubscriptionHandle, String> {
        callback(RelayDelivery::event(self.0["event"].clone()));
        callback(RelayDelivery::Eose);
        Ok(RelaySubscriptionHandle::new(|| {}))
    }
    fn publish_to_relays(&mut self, urls: &[String], event: &Value) -> Result<(), String> {
        assert_eq!(json!(urls), json!([self.0["urls"]["inbox"]]));
        assert_eq!(event, &self.0["event"]);
        Ok(())
    }
    fn select_relay_tier(&mut self, _: &[Value]) -> Vec<String> {
        vec![self.0["urls"]["relay"].as_str().unwrap().into(); 2]
    }
    fn select_publish_relay_tier(&mut self) -> Vec<String> {
        vec![self.0["urls"]["inbox"].as_str().unwrap().into()]
    }
    fn is_available(&self) -> bool {
        true
    }
}

struct Offline;
impl CacheServiceOptions for Offline {
    fn query(&mut self, _: &[Value]) -> Result<Vec<Value>, String> {
        panic!("cache unavailable")
    }
    fn store(&mut self, _: &Value) -> Result<(), String> {
        panic!("cache unavailable")
    }
    fn is_available(&self) -> bool {
        false
    }
}

fn replay_direct(mut service: impl ServiceHandler, vectors: &Value) {
    for case in vectors.as_array().unwrap() {
        let request = &case["request"];
        if let Some(expected) = case.get("plan") {
            let plan = service
                .plan_relay_operation("feed", request)
                .unwrap()
                .unwrap();
            assert_eq!(json!(plan), *expected, "{}", request["type"]);
        }
        let mut replies = vec![];
        service.handle_message("feed", request, &mut |v| replies.push(v));
        assert_eq!(json!(replies), case["replies"], "{}", request["type"]);
    }
}

#[test]
fn web_plans_hints_eose_publish_and_count_match() {
    let tape: Value = serde_json::from_str(include_str!("relay_web.json")).unwrap();
    replay_direct(
        create_relay_pool_service(Pool(tape.clone())),
        &tape["relay"],
    );
    replay_direct(
        create_coordinated_relay(CoordinatedRelayOptions::new(Pool(tape.clone()), Offline)),
        &tape["coordinated"],
    );
    replay_direct(
        create_count_service(|r: &CountRequest<'_>| Ok((r.filters.len() as u64).into())),
        &tape["count"],
    );
}

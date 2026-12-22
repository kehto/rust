//! NAP-VALUE #30 e468764d9f8a. A simulated balance and synthetic receipts only.
//! As in the draft's error handling section, a pre-admission failure has no
//! transfer ID. Only a created transfer can be cancelled, settled, or failed.

use super::{config, fields, next, ordered_keys, uint};
use crate::{
    FIXTURES, MockRouteContext, MockService, build_mock_event,
    handler::Engine,
    mock_hex,
    store::{items, strings, text},
};
use serde_json::{Value, json};

fn policy(request: &Value, options: &Value, amount: u64) -> Result<(), &'static str> {
    let rail = text(&request["rail"]);
    let allowed = if options["rails"].is_array() {
        strings(&options["rails"]).any(|r| r == rail)
    } else {
        matches!(rail, "zap" | "lnurl")
    };
    if !allowed {
        return Err("unsupported rail");
    }
    let target = &request["target"];
    let valid = match rail {
        "zap" => {
            target["type"] == "zap"
                && ["pubkey", "eventId", "address"]
                    .iter()
                    .any(|key| target[key].is_string())
        }
        "lnurl" => target["type"] == "lnurl" && !text(&target["lnurl"]).is_empty(),
        _ => true,
    };
    if !valid {
        return Err("invalid target");
    }
    if amount == 0 || amount > options["maxAmountMsat"].as_u64().unwrap_or(100_000_000) {
        return Err("amount out of policy");
    }
    Ok(())
}

pub(super) fn handle(c: &mut MockRouteContext<'_>, state: &mut Value) {
    if c.route == "value.status" {
        let transfer = &state["transfers"][text(&c.message["transferId"])];
        if transfer["windowId"] == c.window_id {
            c.reply(json!({"status":public_status(transfer)}));
        } else {
            c.fail("transfer not found");
        }
        return;
    }
    let request = &c.message["request"];
    let Some(amount) = request["amountMsat"]
        .as_u64()
        .filter(|_| request["rail"].is_string() && request["target"]["type"].is_string())
    else {
        return c.fail("invalid target");
    };
    let options = config(c.options, "value");
    let policy = policy(request, options, amount);
    let fees = (amount / 1000 + u64::from(amount % 1000 >= 500)).max(1);
    if c.route == "value.quote" {
        let mut quote = json!({"ok":policy.is_ok(),"rail": request["rail"], "amountMsat": amount});
        if let Err(error) = policy {
            quote["error"] = json!(error);
            c.reply(json!({"quote":quote, "error":error}));
        } else {
            quote["feesMsat"] = json!(fees);
            quote["expiresAt"] = json!(c.now_ms / 1000 + 600);
            c.reply(json!({"quote":quote}));
        }
    } else if let Err(error) = policy {
        c.fail(error);
    } else {
        admit(c, state, amount, fees);
    }
}

fn admit(c: &mut MockRouteContext<'_>, state: &mut Value, amount: u64, fees: u64) {
    let options = config(c.options, "value");
    let request = &c.message["request"];
    let id = format!("value-{}", next(&mut state["nextSeq"]));
    let now = c.now_ms / 1000;
    let queue = state["consentQueue"].as_array_mut().expect("consent queue");
    let approved = if queue.is_empty() {
        options["autoApprove"] != false
    } else {
        queue.remove(0) == true
    };
    let mut transfer = json!({"ok":true,"transferId":id,"status":"pending","rail":request["rail"],"amountMsat":amount,
        "updatedAt":now,"windowId":c.window_id,"feesMsat":fees,"request":request});
    if !approved {
        fail(&mut transfer, "cancelled", "user cancelled");
    } else if amount
        .checked_add(fees)
        .is_none_or(|cost| cost > uint(&state["balanceMsat"]))
    {
        fail(&mut transfer, "failed", "insufficient funds");
    } else {
        if request["rail"] == "zap" {
            transfer["event"] = zap_request(&id, request, now);
        }
        if let Some(delay) = options["settleMs"].as_u64() {
            state["timers"][&id] = json!(c.now_ms.saturating_add(delay));
        }
    }
    let mut result = public_status(&transfer);
    result.as_object_mut().expect("status").remove("updatedAt");
    state["transfers"][&id] = transfer;
    c.reply(json!({"result":result}));
}

fn public_status(transfer: &Value) -> Value {
    fields(
        transfer,
        &[
            "ok",
            "transferId",
            "status",
            "rail",
            "amountMsat",
            "updatedAt",
            "event",
            "preimage",
            "error",
        ],
    )
}

fn fail(transfer: &mut Value, status: &str, error: &str) {
    transfer["ok"] = json!(false);
    transfer["status"] = json!(status);
    transfer["error"] = json!(error);
}

fn zap_request(id: &str, request: &Value, now: u64) -> Value {
    let target = &request["target"];
    let mut tags = Vec::new();
    for (name, key) in [("p", "pubkey"), ("e", "eventId"), ("a", "address")] {
        if let Some(s) = target[key].as_str() {
            tags.push(json!([name, s]));
        }
    }
    tags.push(json!(["amount", request["amountMsat"].to_string()]));
    if target["relays"].is_array() {
        let relays = std::iter::once("relays")
            .chain(strings(&target["relays"]))
            .collect::<Vec<_>>();
        tags.push(json!(relays));
    }
    build_mock_event(
        &format!("zap-request:{id}"),
        &json!({"pubkey":FIXTURES["MOCK_ACCOUNTS"][0]["pubkey"],"created_at":now,
        "kind":9734,"tags":tags,"content":request["comment"]}),
    )
}

fn zap_receipt(id: &str, transfer: &Value, now: u64) -> Value {
    let request = &transfer["event"];
    let mut tags = items(&request["tags"])
        .iter()
        .filter(|tag| matches!(text(&tag[0]), "p" | "e" | "a"))
        .cloned()
        .collect::<Vec<_>>();
    let sats = uint(&transfer["amountMsat"]).div_ceil(1000);
    let suffix = mock_hex(&format!("bolt11:{id}"), 16);
    tags.push(json!(["bolt11", format!("lnbc{sats}n1mock{suffix}")]));
    tags.push(json!(["preimage", transfer["preimage"]]));
    // This tag contains JSON text. Preserve the web event's field order even
    // when the application's serde_json maps sort keys alphabetically.
    let fields = [
        "id",
        "pubkey",
        "created_at",
        "kind",
        "tags",
        "content",
        "sig",
    ]
    .map(|field| format!("\"{field}\":{}", request[field]))
    .join(",");
    tags.push(json!(["description", format!("{{{fields}}}")]));
    build_mock_event(
        &format!("zap-receipt:{id}"),
        &json!({"pubkey":mock_hex("pubkey:zap-provider",64),
        "created_at":now,"kind":9735,"tags":tags,"content":""}),
    )
}

fn finish(engine: &mut Engine, id: &str, error: Option<&str>, now: u64) -> bool {
    let state = &mut engine.data;
    if state["transfers"][id]["status"] != "pending" {
        return false;
    }
    state["timers"].as_object_mut().expect("timers").remove(id);
    let mut transfer = state["transfers"][id].take();
    if let Some(error) = error {
        fail(&mut transfer, "failed", error);
    } else {
        // Match the web wallet's admission policy. Multiple pending sends
        // can draw on the same initial balance before any debit settles.
        let balance = state["balanceMsat"].as_i64().expect("signed test balance");
        let cost = uint(&transfer["amountMsat"]) + uint(&transfer["feesMsat"]);
        state["balanceMsat"] = json!(balance.saturating_sub(cost as i64));
        transfer["status"] = json!("settled");
        transfer["preimage"] = json!(mock_hex(&format!("preimage:{id}"), 64));
        if transfer["rail"] == "zap" {
            transfer["event"] = zap_receipt(id, &transfer, now);
        }
    }
    transfer["updatedAt"] = json!(now);
    engine.mailbox.push(
        text(&transfer["windowId"]),
        json!({"type":"value.status.changed","status":public_status(&transfer)}),
    );
    state["transfers"][id] = transfer;
    true
}

pub(super) fn advance_clock(engine: &mut Engine) {
    let timers = &engine.data["timers"];
    let mut ids = ordered_keys(timers);
    ids.sort_by_key(|id| uint(&timers[id]));
    for id in ids {
        let deadline = uint(&engine.data["timers"][&id]);
        if deadline > engine.now_ms {
            break;
        }
        finish(engine, &id, None, deadline / 1000);
    }
}

pub(super) fn destroy(state: &mut Value, window: &str) {
    for id in ordered_keys(&state["transfers"]) {
        if state["transfers"][&id]["windowId"] == window {
            for key in ["transfers", "timers"] {
                state[key]
                    .as_object_mut()
                    .expect("transfer map")
                    .remove(&id);
            }
        }
    }
}

impl MockService {
    /// Queue the user's decision for the next valid value transfer.
    pub fn approve_next(&self, approved: bool) {
        if self.domain() == "value" {
            self.mock.lock().data["consentQueue"]
                .as_array_mut()
                .expect("consent queue")
                .push(json!(approved));
        }
    }

    /// Settle one pending payment or all pending payments in admission order.
    /// Returns only IDs whose status changed.
    ///
    /// ```
    /// use kehto_mocks::{MockOptions, create_mock_value_service};
    /// use serde_json::json;
    ///
    /// let wallet = create_mock_value_service(MockOptions::default());
    /// wallet.approve_next(true);
    /// wallet.dispatch("shop", &json!({
    ///     "type":"value.send","id":"pay",
    ///     "request":{"rail":"lnurl","amountMsat":21_000,
    ///                "target":{"type":"lnurl","lnurl":"mock:coffee"}}
    /// }));
    /// assert_eq!(wallet.settle(None), ["value-1"]);
    /// assert!(wallet.settle(None).is_empty());
    /// assert_eq!(wallet.mock.sent()[1].message["status"]["status"], "settled");
    /// ```
    pub fn settle(&self, transfer_id: Option<&str>) -> Vec<String> {
        if self.domain() != "value" {
            return vec![];
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms / 1000;
        let ids = match transfer_id {
            Some(id) => vec![id.to_owned()],
            None => ordered_keys(&engine.data["transfers"]),
        };
        ids.into_iter()
            .filter(|id| finish(&mut engine, id, None, now))
            .collect()
    }

    /// Fail a pending payment and cancel its scheduled settlement.
    pub fn fail_transfer(&self, transfer_id: &str, error: Option<&str>) -> bool {
        if self.domain() != "value" {
            return false;
        }
        let mut engine = self.mock.lock();
        let now = engine.now_ms / 1000;
        finish(
            &mut engine,
            transfer_id,
            Some(error.unwrap_or("payment failed")),
            now,
        )
    }
}

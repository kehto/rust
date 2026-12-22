//! NAP-SOULSEEK #135 892ed8d4909c requires unique request IDs, strict
//! request fields, and endpoint-scoped handles even for incomplete queries.
use kehto_mocks::{MockOptions, create_mock_soulseek_service};
use kehto_runtime::ServiceHandler;
use serde_json::json;

#[test]
fn file_handles_require_disclosed_results_and_unique_wire_ids() {
    let mut service = create_mock_soulseek_service(MockOptions::default());
    let search = json!({"type":"soulseek.search","id":"search","request":{"text":"debian"}});
    assert_eq!(
        service.dispatch("one", &search)[0]["value"]["queryId"],
        "s1"
    );
    assert!(service.dispatch("one", &search).is_empty());
    assert_eq!(
        service.dispatch("two", &search)[0]["value"]["queryId"],
        "s2"
    );
    let mut download = json!({"type":"soulseek.download","id":"guess","fileId":"f1"});
    assert_eq!(
        service.dispatch("one", &download)[0]["error"]["code"],
        "not_found"
    );
    service.advance(1);
    assert!(service.dispatch("one", &download).is_empty());
    download["id"] = json!("admit");
    assert_eq!(
        service.dispatch("one", &download)[0]["value"]["transferId"],
        "t1"
    );
    service.on_capability_revoked("one", None);
    assert!(service.dispatch("one", &search).is_empty());
    service.on_window_destroyed("one");
    assert_eq!(
        service.dispatch("one", &search)[0]["value"]["queryId"],
        "s3"
    );
    assert!(service.set_account_state("unconfigured"));
    assert_eq!(
        service.dispatch(
            "two",
            &json!({"type":"soulseek.results","id":"check","queryId":"s2"})
        )[0]["error"]["code"],
        "not_found"
    );
    assert!(!service.set_account_state("invalid"));
}

#[test]
fn invalid_requests_cannot_allocate_work() {
    let mock = create_mock_soulseek_service(MockOptions::default());
    for req in [
        json!({"type":"soulseek.browse","id":"x","username":"peer","extra":true}),
        json!({"type":"soulseek.results","id":"y","queryId":null}),
        json!({"type":"soulseek.status","id":"missing"}),
        json!({"type":"soulseek.release","id":"bad","kind":"transfer","handle":null}),
        json!({"type":"soulseek.search","id":"z","request":{"text":"é".repeat(513)}}),
        json!({"type":"soulseek.search","id":"nul","request":{"text":"No\0"}}),
    ] {
        assert_eq!(
            mock.dispatch("one", &req)[0]["error"]["code"],
            "invalid_request"
        );
    }
    assert!(
        mock.dispatch(
            "one",
            &json!({"type":"soulseek.browse","id":"","username":"peer"})
        )
        .is_empty()
    );
    assert_eq!(mock.mock.state()["nextQuery"], 1);
}

#[test]
fn delayed_soulseek_responses_respect_disclosure_endpoint_and_account_revocation() {
    let mut mock = create_mock_soulseek_service(
        MockOptions::default()
            .with_override("soulseek", json!({"latencyMs":20,"readsAuthorized":true})),
    );
    let search = json!({"type":"soulseek.search","id":"search","request":{"text":"debian"}});
    mock.dispatch("one", &search);
    mock.advance(1);
    mock.dispatch(
        "one",
        &json!({"type":"soulseek.download","id":"admit","fileId":"f1"}),
    );
    mock.advance(4);
    assert_eq!(
        mock.mock.advance_by(20)[1].message["value"]["transferId"],
        "t1"
    );
    mock.dispatch(
        "one",
        &json!({"type":"soulseek.read","id":"file","transferId":"t1","offset":"0","length":1}),
    );
    mock.dispatch(
        "one",
        &json!({"type":"soulseek.status","id":"state","transferId":"t1"}),
    );
    mock.dispatch("two", &search);
    mock.set_read_authorization(false);
    let replies = mock.mock.sent();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[2].message["id"], "file");
    assert_eq!(replies[2].message["error"]["code"], "revoked");
    assert!(replies[2].message.get("value").is_none());
    mock.on_permission_revoked("one");
    let replies = mock.mock.sent();
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[3].message["id"], "state");
    assert_eq!(replies[3].message["error"]["code"], "revoked");
    assert!(mock.set_account_state("unconfigured"));
    let replies = mock.mock.sent();
    assert_eq!(replies[4].window_id, "two");
    assert_eq!(replies[4].message["error"]["code"], "revoked");
    assert!(mock.mock.advance_by(20).is_empty());
}

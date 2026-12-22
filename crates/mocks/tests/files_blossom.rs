//! Exercise the offline Blossom server partitions and BUD-03 preferences.
use kehto_mocks::{
    MockOptions, MockService, create_mock_blossom_service, linux_distros, mock_pubkey,
    placeholder_sha256,
};
use serde_json::{Value, json};

const SERVER: &str = "https://blossom.example.org";
const OTHER: &str = "https://cdn.example.net";

fn service(options: Value) -> MockService {
    create_mock_blossom_service(MockOptions::default().with_override("blossom", options))
}

fn call(s: &MockService, method: &str, mut fields: Value) -> Value {
    fields["type"] = json!(format!("blossom.{method}"));
    fields["id"] = json!("q");
    let reply = s.dispatch("owner", &fields).remove(0);
    assert_eq!(reply["type"], format!("blossom.{method}.result"));
    assert_eq!(reply["id"], "q");
    reply
}

fn request(s: &MockService, method: &str, mut request: Value) -> Value {
    if request.get("server").is_none() {
        request["server"] = json!(SERVER);
    }
    call(s, method, json!({"request":request}))["result"].clone()
}

#[test]
fn invalid_requests_leave_the_fixture_store_intact() {
    let s = service(json!({"maxBytes":4}));
    let hash = &linux_distros()[0]["sha256"];
    let initial = s.mock.state();
    assert_eq!(call(&s, "check", json!({}))["error"], "invalid-request");
    for server in ["ftp://host", "bad", "https://user:token@example.org"] {
        assert_eq!(
            request(&s, "get", json!({"server":server,"sha256":hash}))["error"],
            "invalid-server"
        );
    }
    for method in ["check", "checkUpload", "checkMedia", "delete"] {
        assert_eq!(
            request(&s, method, json!({"sha256":"AA"}))["error"],
            "invalid-hash"
        );
    }
    for req in [
        json!({"data":[1],"size":2}),
        json!({"data":"AQ=="}),
        json!({"data":[-1]}),
    ] {
        assert_eq!(request(&s, "upload", req)["error"], "invalid-request");
    }
    assert_eq!(
        request(&s, "upload", json!({"data":[1],"sha256":hash}))["error"],
        "hash-mismatch"
    );
    assert_eq!(
        request(&s, "upload", json!({"data":[1,2,3,4,5]}))["status"],
        413
    );
    assert_eq!(
        request(&s, "checkUpload", json!({"sha256":hash}))["error"],
        "invalid-request"
    );
    let response = request(
        &s,
        "checkUpload",
        json!({"sha256":hash,"type":"image/png","size":5}),
    );
    assert_eq!(response["headers"]["reason"], "max 4 bytes");
    assert_eq!(response["status"], 413);
    assert_eq!(
        request(
            &s,
            "checkMedia",
            json!({"sha256":hash,"type":"video/webm","size":2})
        )["status"],
        200
    );
    assert_eq!(
        request(&s, "list", json!({"pubkey":"nobody"})),
        json!({"ok":false,"status":0,"error":"invalid-request","blobs":[]})
    );
    assert_eq!(s.mock.state(), initial);
}

#[test]
fn full_and_partial_reads_return_exact_native_bytes() {
    let s = service(json!({}));
    let data = [0, 255, 1, 2];
    let hash = placeholder_sha256(&data);
    let response = request(&s, "upload", json!({"sha256":hash,"size":4,"data":data}));
    assert_eq!(response["descriptor"]["size"], 4);
    let full = request(&s, "get", json!({"sha256":hash}));
    assert_eq!(full["blob"], json!(data));
    for (range, expected) in [
        ("bytes=1-", vec![255, 1, 2]),
        ("bytes=-99", data.to_vec()),
        ("bytes=0-1", vec![0, 255]),
        ("bytes=3-20", vec![2]),
    ] {
        let reply = request(&s, "get", json!({"sha256":hash,"range":range}));
        assert_eq!(reply["status"], 206);
        assert_eq!(reply["blob"], json!(expected));
        assert_eq!(reply["headers"]["contentLength"], expected.len());
    }
    for range in [
        "bytes=-",
        "bytes=-0",
        "bytes=1",
        "bytes=2-1",
        "bytes=4-",
        "invalid",
        "bytes=+1-3",
        "bytes=0-1,2-3",
    ] {
        let reply = request(&s, "get", json!({"sha256":hash,"range":range}));
        assert_eq!(reply["status"], 416);
        assert!(reply.get("blob").is_none());
    }
    assert_eq!(request(&s, "delete", json!({"sha256":hash}))["ok"], true);
    assert!(s.mock.state()["blobs"].get(&hash).is_none());
    let missing = request(&s, "delete", json!({"sha256":hash}));
    assert_eq!(
        missing,
        json!({"ok":false,"error":"not-found","status":404})
    );
}

#[test]
fn mirrors_and_preferences_are_separate_from_blob_ownership() {
    let user = mock_pubkey("custom");
    let s = service(json!({"servers":[SERVER],"userPubkey":user}));
    let hash = linux_distros()[0]["sha256"].as_str().unwrap();
    let url = format!("{SERVER}/{hash}.iso");
    assert_eq!(
        request(&s, "mirror", json!({"url":"bad"}))["error"],
        "invalid-request"
    );
    assert_eq!(
        request(&s, "mirror", json!({"url":url,"sha256":"incorrect"}))["error"],
        "hash-mismatch"
    );
    assert_eq!(
        request(
            &s,
            "mirror",
            json!({"url":format!("{SERVER}/{}","0".repeat(64))})
        )["status"],
        404
    );
    request(&s, "addServer", json!({"server":OTHER}));
    let missing = request(&s, "check", json!({"server":OTHER,"sha256":hash}));
    assert_eq!(missing["status"], 404);
    for expected in [201, 200] {
        let mirrored = request(
            &s,
            "mirror",
            json!({"server":OTHER,"url":url,"sha256":hash}),
        );
        assert_eq!(mirrored["status"], expected);
    }
    call(&s, "removeServer", json!({"server":OTHER}));
    assert_eq!(
        request(&s, "check", json!({"server":OTHER,"sha256":hash}))["status"],
        200
    );
    let page = request(&s, "list", json!({"server":OTHER,"pubkey":user}));
    assert_eq!(page["blobs"][0]["sha256"], hash);
    assert!(page.get("cursor").is_none());
    assert_eq!(
        request(&s, "list", json!({"pubkey":mock_pubkey("alice")}))["blobs"],
        json!([])
    );
    s.mock.reset();
    assert_eq!(
        request(&s, "check", json!({"server":OTHER,"sha256":hash}))["status"],
        404
    );
    assert_eq!(s.mock.state()["serverListEvent"]["pubkey"], user);
}

#[test]
fn invalid_mutations_and_absent_removals_never_publish_events() {
    let s = service(json!({}));
    let seeded = call(&s, "servers", json!({}))["result"].clone();
    assert_eq!(
        request(&s, "addServer", json!({"server":"bad"}))["error"],
        "invalid-server"
    );
    assert_eq!(
        call(&s, "removeServer", json!({}))["result"]["error"],
        "invalid-server"
    );
    let unchanged = call(
        &s,
        "removeServer",
        json!({"server":"https://missing.example.net"}),
    );
    assert_eq!(unchanged["result"], seeded);
    for (servers, error) in [
        (json!([false]), "invalid-request"),
        (json!([]), "empty-server-list"),
        (json!([SERVER, SERVER]), "invalid-server-list"),
        (json!([OTHER]), "invalid-server-list"),
        (
            json!([SERVER, "https://other.example.net"]),
            "invalid-server-list",
        ),
    ] {
        let result = call(&s, "reorderServers", json!({"servers":servers}));
        assert_eq!(result["result"]["error"], error);
        assert_eq!(result["result"]["servers"], seeded["servers"]);
    }
    assert_eq!(s.mock.state()["serial"], 1);
    let added = request(&s, "addServer", json!({"server":SERVER}));
    assert_eq!(added["servers"], json!([OTHER, SERVER]));
    assert_eq!(added["result"]["event"]["kind"], 10063);
    assert_eq!(
        added["result"]["event"]["tags"],
        json!([["server", OTHER], ["server", SERVER]])
    );
    call(&s, "removeServer", json!({"server":SERVER}));
    let result = call(&s, "removeServer", json!({"server":OTHER}));
    assert_eq!(
        result["result"],
        json!({"ok":false,"servers":[OTHER],"error":"empty-server-list"})
    );
    assert_eq!(s.mock.state()["serial"], 3);
}

#[test]
fn required_auth_and_server_authenticated_operations_respect_sign_out() {
    let s = service(json!({"signedIn":false}));
    for method in ["upload", "mirror", "media", "delete"] {
        assert_eq!(request(&s, method, json!({}))["error"], "not-signed-in");
    }
    let hash = &linux_distros()[0]["sha256"];
    let req = json!({"auth":"required","sha256":hash});
    assert_eq!(request(&s, "check", req)["error"], "not-signed-in");
    assert_eq!(
        request(&s, "check", json!({"auth":"none","sha256":hash}))["ok"],
        true
    );
    assert_eq!(
        call(&s, "removeServer", json!({"server":OTHER}))["result"]["error"],
        "not-signed-in"
    );
}

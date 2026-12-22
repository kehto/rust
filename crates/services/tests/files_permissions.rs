//! Real permission decisions and deferred delivery through the source-bound runtime.
use kehto_runtime::{
    PermissionAdapter, PermissionCategory, PermissionRequirement, PermissionRuleAction as Action,
    PermissionScope, Runtime, RuntimeAdapter, RuntimePermissions, SessionEntry,
};
use kehto_services::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, mpsc};

const URL: &str = "https://example.com/image.png";
const HOST: &str = "https://blob.example/upload";
const PUBKEY: &str = "1b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f";

fn source(domain: &str) -> SessionEntry {
    SessionEntry::new("tab", "editor", "a".repeat(64))
        .with_domains([domain])
        .with_manifest_key(format!("nip5d:15129:{PUBKEY}"))
}

fn runtime(
    domain: &str,
    authorize: impl Fn(&str) -> Action + Send + 'static,
) -> (Runtime, mpsc::Receiver<Vec<PermissionRequirement>>) {
    let (writer, reader) = mpsc::channel();
    // Live default rules run again before executing the same operation.
    let observed = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let adapter = PermissionAdapter {
        default_decision: Some(Box::new(move |request, _| {
            if let Some(scope) = request
                .requirements
                .iter()
                .find(|r| r.category != PermissionCategory::Interface)
            {
                if observed.borrow_mut().insert(request.request_id.clone()) {
                    writer.send(request.requirements.clone()).unwrap();
                }
                authorize(&scope.operation)
            } else {
                Action::Allow
            }
        })),
        ..Default::default()
    };
    let mut runtime = Runtime::new(RuntimeAdapter {
        permissions: Some(RuntimePermissions::new(adapter).unwrap()),
        ..Default::default()
    });
    let token = runtime.register_session(source(domain));
    assert!(runtime.is_current(&token));
    (runtime, reader)
}

fn send(runtime: &mut Runtime, request: Value) -> Value {
    let replies = runtime.handle_message("tab", &request);
    assert_eq!(replies.len(), 1, "{request}");
    assert_eq!(replies[0].window_id, "tab");
    assert_eq!(replies[0].message["id"], request["id"]);
    replies[0].message.clone()
}

struct WatchBackend;
impl FsBackend for WatchBackend {
    fn info(&mut self, window: &str) -> FsResult<FsInfo> {
        assert_eq!(window, "tab");
        Ok(FsInfo::default())
    }
    fn watch(
        &mut self,
        window: &str,
        path: &str,
        _: FsWatchOptions,
        _: FsChangeSink,
    ) -> FsResult<Box<dyn FsBackendWatch>> {
        assert_eq!((window, path), ("tab", "/private"));
        Ok(Box::new(|| {}))
    }
    fn move_path(&mut self, _: &str, _: &str, _: &str) -> FsResult<()> {
        panic!("no writes before authorization")
    }
    fn pick_file(&mut self, _: &str, _: FsPickOptions) -> FsResult<FsPickResult> {
        panic!("no UI before authorization")
    }
}

#[test]
fn fs_permissions_distinguish_approval_failures_and_cover_both_move_scopes() {
    let (mut rt, scopes) = runtime("fs", |operation| match operation {
        "fs.watch" => Action::Allow,
        "fs.info" => Action::Ask,
        _ => Action::Deny,
    });
    let service = create_fs_service(FsServiceOptions {
        backend: WatchBackend,
    })
    .with_warning_sink(|_| panic!("legacy"));
    rt.register_service("fs", service);
    let watch = send(
        &mut rt,
        json!({"type":"fs.watch","id":"w","path":"/private"}),
    );
    assert_eq!(watch["watchId"], "fs-watch-1");
    let requested = scopes.try_recv().unwrap();
    assert!(
        requested
            .iter()
            .any(|r| r.scope == PermissionScope::directory("/private"))
    );
    assert!(requested.contains(&PermissionRequirement::interface("fs")));
    for request in [
        json!({"type":"fs.unwatch","id":"u","watchId":watch["watchId"]}),
        json!({"type":"fs.pickFile","id":"p"}),
        json!({"type":"fs.move","id":"m","fromPath":"/private/file","toPath":"/"}),
        json!({"type":"fs.move","id":"n","fromPath":"/private/file","toPath":"/shared/name"}),
    ] {
        let response = send(&mut rt, request);
        assert_eq!(response["error"], "policy-denied", "{response}");
    }
    let requests: Vec<_> = scopes.try_iter().flatten().map(|r| r.scope).collect();
    for scope in [
        PermissionScope::exact("watch:fs-watch-1"),
        PermissionScope::exact("picker:pickFile"),
        PermissionScope::exact("/private/file"),
        PermissionScope::exact("/"),
        PermissionScope::directory("/shared"),
    ] {
        assert!(requests.contains(&scope), "{requests:?}");
    }
    assert_eq!(
        send(&mut rt, json!({"type":"fs.info","id":"i"}))["error"],
        "io-error"
    );
}

fn resource(id: &str) -> Value {
    json!({"type":"resource.bytes","id":id,"url":URL,"windowId":"spoof","identity":{"manifestKey":"fake"}})
}

#[test]
fn resource_identity_and_each_origin_are_bound_to_the_verified_source() {
    let (mut rt, scopes) = runtime("resource", |_| Action::Allow);
    let service = create_resource_service(ResourceServiceOptions::new(|url, init| {
        assert_eq!(url, URL);
        assert_eq!(init.window_id(), "tab");
        assert_eq!(
            init.identity(),
            Some(&ResourceIdentity {
                manifest_key: format!("nip5d:15129:{PUBKEY}"),
                artifact_hash: "a".repeat(64)
            })
        );
        let addresses = ["93.184.216.34".parse().unwrap()];
        init.authorize_network(URL, &addresses)?;
        init.authorize_network("https://example.com/path", &addresses)?;
        init.authorize_network("https://cdn.example.com/p", &addresses)?;
        Ok(ResourceResponse::classified(b"hello", "text/plain"))
    }))
    .with_warning_sink(|_| panic!("legacy"));
    rt.register_service("resource", service);
    assert_eq!(send(&mut rt, resource("a"))["blob"], "aGVsbG8=");
    let approved: Vec<_> = scopes
        .try_iter()
        .flatten()
        .filter(|r| r.category != PermissionCategory::Interface)
        .collect();
    assert_eq!(approved.len(), 3);
    assert_eq!(approved[0].scope, PermissionScope::exact(URL));
    assert_eq!(
        approved[1].scope,
        PermissionScope::origin("https://example.com")
    );
    assert_eq!(
        approved[2].scope,
        PermissionScope::origin("https://cdn.example.com")
    );
}

#[test]
fn resource_permissions_fail_closed_before_fetch_and_before_each_hop() {
    for (operation, rule, error) in [
        ("resource.bytes", Action::Deny, "blocked-by-policy"),
        ("resource.bytes", Action::Ask, "network-error"),
        ("resource.network", Action::Deny, "blocked-by-policy"),
    ] {
        let (mut rt, _scopes) = runtime("resource", move |candidate| {
            if candidate == operation {
                rule
            } else {
                Action::Allow
            }
        });
        rt.register_service(
            "resource",
            create_resource_service(ResourceServiceOptions::new(move |url, init| {
                assert_eq!(operation, "resource.network");
                init.authorize_network(url, &["93.184.216.34".parse().unwrap()])?;
                panic!("must not reach transport")
            })),
        );
        let reply = send(&mut rt, resource("r"));
        assert_eq!(reply["error"], error, "{reply}");
        assert!(reply.get("blob").is_none());
    }
}

#[test]
fn deferred_resources_only_reply_to_the_original_registration() {
    let (mut rt, _scopes) = runtime("resource", |_| Action::Allow);
    let (publish, tasks) = mpsc::channel::<ResourceTask>();
    let mut options =
        ResourceServiceOptions::new(|_, _| Ok(ResourceResponse::classified("done", "text/plain")));
    options.executor = Some(Box::new(move |task| publish.send(task).unwrap()));
    rt.register_service("resource", create_resource_service(options));
    assert!(rt.handle_message("tab", &resource("first")).is_empty());
    tasks.try_recv().unwrap()();
    let responses = rt.drain_deliveries();
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].message["blob"], "ZG9uZQ==");
    assert!(rt.handle_message("tab", &resource("second")).is_empty());
    tasks.try_recv().unwrap()();
    assert!(
        rt.handle_message("tab", &json!({"type":"resource.cancel","id":"second"}))
            .is_empty()
    );
    assert!(rt.handle_message("tab", &resource("third")).is_empty());
    let old = tasks.try_recv().unwrap();
    rt.register_session(source("resource"));
    old();
    assert!(rt.drain_deliveries().is_empty());
}

struct Unplanned;

impl Uploader for Unplanned {
    fn upload(
        &mut self,
        _: &UploadRequest,
        _: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        panic!("host-only backend used with permissions enabled")
    }
}

fn upload(id: &str) -> Value {
    json!({"type":"upload.upload","id":id,"request":{"data":[0,1,2,255],"filename":"sample.bin",
        "mimeType":"application/octet-stream","metadata":{"server":"https://untrusted.example"}}})
}

#[test]
fn upload_without_plan_warns_once_and_never_uses_legacy_authority() {
    let (mut rt, scopes) = runtime("upload", |_| Action::Allow);
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let log = warnings.clone();
    rt.register_service(
        "upload",
        create_upload_service(UploadServiceOptions::new(Unplanned))
            .with_warning_sink(move |m| log.lock().unwrap().push(m.to_string())),
    );
    for id in ["one", "two"] {
        assert_eq!(send(&mut rt, upload(id))["error"], "policy denied");
    }
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("FW-UPLOAD-LEGACY-001"));
    assert!(scopes.try_recv().is_err());
}

struct Planned;

impl Uploader for Planned {
    fn plan_upload(
        &mut self,
        _: &UploadRequest,
        _: &UploaderContext,
    ) -> Result<Option<UploadExecutionPlan>, String> {
        Ok(Some(UploadExecutionPlan {
            rail: "blossom".into(),
            destination: HOST.into(),
            signing_pubkey: Some(PUBKEY.into()),
            execute: Box::new(|req, ctx| {
                assert!(!ctx.signal.aborted());
                assert_eq!(ctx.window_id, "tab");
                Ok(UploadResult::complete(
                    "blossom",
                    format!("{HOST}/confirmed"),
                    &req.data,
                ))
            }),
        }))
    }
    fn upload(
        &mut self,
        _: &UploadRequest,
        _: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        panic!("legacy execution")
    }
}

#[test]
fn upload_approval_binds_exact_endpoint_content_metadata_and_signer() {
    for decision in [Action::Allow, Action::Deny, Action::Ask] {
        let (mut rt, scopes) = runtime("upload", move |_| decision);
        rt.register_service(
            "upload",
            create_upload_service(UploadServiceOptions::new(Planned))
                .with_warning_sink(|_| panic!("legacy")),
        );
        let response = send(&mut rt, upload("u"));
        match decision {
            Action::Allow => assert_eq!(response["result"]["status"], "complete", "{response}"),
            Action::Deny => assert_eq!(response["error"], "policy denied"),
            Action::Ask => assert_eq!(response["error"], "approval unavailable"),
        }
        let requirements = scopes.try_recv().unwrap();
        let scope = &requirements
            .iter()
            .find(|r| r.category == PermissionCategory::Resource)
            .unwrap()
            .scope;
        let expected = format!(
            r#"{{"rail":"blossom","origin":"https://blob.example","endpointHash":"{}","contentHash":"{}","size":4,"mimeType":"application/octet-stream","filename":"sample.bin","signingPubkey":"{PUBKEY}"}}"#,
            hex::encode(Sha256::digest(HOST)),
            hex::encode(Sha256::digest([0, 1, 2, 255]))
        );
        assert_eq!(*scope, PermissionScope::exact(expected));
        assert!(
            requirements
                .iter()
                .any(|r| r.scope == PermissionScope::origin("https://blob.example"))
        );
    }
}

struct FaultyPlan(&'static str);

impl Uploader for FaultyPlan {
    fn plan_upload(
        &mut self,
        request: &UploadRequest,
        ctx: &UploaderContext,
    ) -> Result<Option<UploadExecutionPlan>, String> {
        let mut plan = Planned.plan_upload(request, ctx)?.unwrap();
        match self.0 {
            "target" => plan.destination = "https://user@example.com/upload".into(),
            "key" => plan.signing_pubkey = None,
            "rail" => plan.rail = "nip96".into(),
            _ => panic!("unexpected case"),
        }
        Ok(Some(plan))
    }
    fn upload(
        &mut self,
        _: &UploadRequest,
        _: &mut UploaderContext,
    ) -> Result<UploadResult, String> {
        panic!("no unplanned execution")
    }
}

#[test]
fn malformed_plans_are_rejected_before_prompt_and_results_must_match_the_selected_rail() {
    for (condition, error) in [
        ("target", "upload destination unavailable"),
        ("key", "upload signing identity unavailable"),
        ("rail", "server returned invalid upload result"),
    ] {
        let (mut rt, scopes) = runtime("upload", |_| Action::Allow);
        rt.register_service(
            "upload",
            create_upload_service(UploadServiceOptions::new(FaultyPlan(condition))),
        );
        assert_eq!(send(&mut rt, upload("u"))["error"], error);
        assert_eq!(scopes.try_recv().is_ok(), condition == "rail");
    }
}

#[test]
fn network_denial_prevents_http_signing_and_transfer() {
    let (mut rt, scopes) = runtime("upload", |_| Action::Deny);
    let mut config = HttpUploaderOptions::new(
        HttpUploaderRails {
            nip96: Some(RailServerConfig {
                servers: vec![HOST.into()],
            }),
            ..Default::default()
        },
        |_| panic!("must not sign a denied operation"),
        |_| panic!("must not transmit a denied operation"),
    );
    config.signing_pubkey = Some(PUBKEY.into());
    let backend = create_http_uploader(config);
    rt.register_service(
        "upload",
        create_upload_service(UploadServiceOptions::new(backend)),
    );
    assert_eq!(send(&mut rt, upload("a"))["error"], "policy denied");
    assert!(
        scopes
            .try_recv()
            .unwrap()
            .iter()
            .any(|r| r.category == PermissionCategory::Network)
    );
}

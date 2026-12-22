//! Host provider conversions captured with tests/llm/web.mjs from cce65053.
use LlmProviderProtocol::*;
use kehto_services::llm::*;
use serde_json::{Value, json};

#[test]
fn host_image_budgets_and_json_checks_follow_the_web_provider_helpers() {
    let mut checked = 0;
    for line in include_str!("llm/web.jsonl").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let actual = match row["kind"].as_str() {
            Some("images") => {
                let turns: Vec<LlmMessage> =
                    serde_json::from_value(row["messages"].clone()).unwrap();
                json!(count_llm_images(&turns))
            }
            Some("object") => json!(is_json_object_text(row["value"].as_str().unwrap())),
            _ => continue,
        };
        assert_eq!(actual, row["expected"]);
        checked += 1;
    }
    assert_eq!(checked, 9);
}

#[test]
fn web_provider_requests_match_the_same_credentials_parts_histories_and_options() {
    let mut count = 0;
    for line in include_str!("llm/web.jsonl").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["kind"] != "request" {
            continue;
        }
        let endpoint = serde_json::from_value(row["endpoint"].clone()).unwrap();
        let request = serde_json::from_value(row["request"].clone()).unwrap();
        let stream = row["stream"].as_bool().unwrap();
        let http =
            build_llm_provider_request(&endpoint, &request, LlmProviderRequestOptions { stream })
                .unwrap();
        let body: Value = serde_json::from_str(&http.body).unwrap();
        assert_eq!(
            json!({"url":http.url,"method":http.method,"headers":http.headers,"body":body}),
            row["expected"]
        );
        assert!(!http.body.contains("fixture-key"));
        assert!(!http.body.contains("omit"));
        count += 1;
    }
    assert_eq!(count, 18);
}

#[test]
fn presets_and_header_precedence() {
    assert_eq!(LLM_PROVIDER_PRESETS.len(), 19);
    let azure = LLM_PROVIDER_PRESETS
        .iter()
        .find(|p| p.id == "azure-openai")
        .unwrap();
    assert_eq!(azure.credential_header, Some(LlmCredentialHeader::ApiKey));
    let local = LLM_PROVIDER_PRESETS
        .iter()
        .find(|p| p.id == "routstr")
        .unwrap();
    assert!(local.local && !local.requires_credential);
    assert_eq!(local.models_path.as_deref(), Some("/models"));
    let mut endpoint = LlmProviderEndpoint::new(local.protocol, &local.base_url, "local");
    let request = LlmGenerationRequest {
        messages: vec![LlmMessage::text(LlmRole::User, "hi")],
        ..Default::default()
    };
    let http = build_llm_provider_request(&endpoint, &request, Default::default()).unwrap();
    assert_eq!(http.headers.len(), 1);
    endpoint
        .headers
        .insert("Authorization".into(), "obsolete".into());
    endpoint.credential = Some("host-secret".into());
    let http = build_llm_provider_request(&endpoint, &request, Default::default()).unwrap();
    assert_eq!(http.headers.len(), 2);
    assert_eq!(http.headers["authorization"], "Bearer host-secret");
}

#[test]
fn unsupported_combinations_fail_before_building_http() {
    let text = json!({"type":"text","text":"weather"});
    let ask = json!({"role":"user","content":[text]});
    let system = json!({"role":"system","content":[text]});
    let thinking = json!({"type":"thinking","text":"summary"});
    let picture = json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="});
    let call = json!({"type":"toolCall","toolCallId":"1","name":"read","arguments":{}});
    let called = json!({"role":"assistant","content":[call]});
    let invalid_user = json!({"role":"user","content":[call]});
    let history = json!({"messages":[ask,called]});
    let signin = json!({"profile":"chatgpt-sign-in"});
    for (protocol, request, options) in [
        (
            OpenaiChat,
            json!({"messages":[{"role":"assistant","content":[thinking]}]}),
            json!({}),
        ),
        (
            OpenaiChat,
            json!({"messages":[ask],"temperature":2.5}),
            json!({}),
        ),
        (
            AnthropicMessages,
            json!({"messages":[ask],"temperature":1.1}),
            json!({}),
        ),
        (OpenaiChat, json!({"messages":[invalid_user]}), json!({})),
        (
            OpenaiChat,
            json!({"messages":[{"role":"toolResult","content":[picture]}]}),
            json!({}),
        ),
        (Gemini, json!({"messages":[system]}), json!({})),
        (Gemini, json!({"messages":[invalid_user]}), json!({})),
        (
            Gemini,
            json!({"messages":[ask],"tools":[{"name":"read"}],"format":"json"}),
            json!({}),
        ),
        (
            Gemini,
            history.clone(),
            json!({"model":"models/gemini-3.1"}),
        ),
        (
            OpenaiChat,
            history.clone(),
            json!({"requiresOpaqueReasoning":true}),
        ),
        (AnthropicMessages, history.clone(), json!({})),
        (
            AnthropicMessages,
            json!({"messages":[{"role":"assistant","content":[text]}]}),
            json!({}),
        ),
        (
            AnthropicMessages,
            json!({"messages":[ask,{"role":"toolResult","content":[call]}],"tools":[{"name":"read"}]}),
            json!({}),
        ),
        (
            OpenaiResponses,
            json!({"messages":[{"role":"system","content":[picture]}]}),
            json!({}),
        ),
        (
            OpenaiResponses,
            json!({"messages":[{"role":"assistant","content":[picture]}]}),
            json!({}),
        ),
        (OpenaiResponses, json!({"messages":[system]}), json!({})),
        (
            OpenaiResponses,
            json!({"messages":[invalid_user]}),
            json!({}),
        ),
        (
            OpenaiResponses,
            json!({"messages":[ask],"temperature":0.5}),
            json!({"responses":signin}),
        ),
        (
            OpenaiResponses,
            json!({"messages":[ask],"maxTokens":32}),
            json!({"responses":signin}),
        ),
        (
            OpenaiResponses,
            json!({"messages":[ask],"toolChoice":{"name":"read","type":"tool"}}),
            json!({"responses":signin}),
        ),
        (OpenaiResponses, history, json!({"responses":signin})),
        (
            OpenaiResponses,
            json!({"messages":[{"role":"system","content":[call]}]}),
            json!({}),
        ),
    ] {
        let mut endpoint = options;
        endpoint["protocol"] = json!(protocol);
        endpoint["baseUrl"] = json!("https://example.test");
        if !endpoint["model"].is_string() {
            endpoint["model"] = json!("m-1");
        }
        let endpoint = serde_json::from_value(endpoint).unwrap();
        let request = serde_json::from_value(request).unwrap();
        let error = build_llm_provider_request(&endpoint, &request, Default::default())
            .err()
            .unwrap();
        assert_eq!(error.code(), "unsupported");
    }
}

//! Schema and RPC vectors from @kehto/services at cce65053.
use kehto_services::{
    CvmTransportError::SchemaMismatch, McpMessageForm::*, compute_cvm_tool_schema_hash,
    mcp_message_form,
};
use serde_json::{Value, json};

#[test]
fn web_jcs_vectors_preserve_numbers_utf16_order_and_schema_identity() {
    // The first vector is shared with CEP-15 and cvm-registry.test.ts.
    // The other digests were generated with the built web package's
    // computeCvmToolSchemaHash for these exact inputs.
    let mut weather = json!({"name":"get_weather","inputSchema":{"properties":{"location":{"type":"string"}},"required":["location"]},"outputSchema":{"properties":{"temperature":{"type":"number"}},"required":["temperature"]}});
    let hash = "c042f92e9ab085590656cea78e2628d44ffed49ea8da90aa32e208155fedd84e";
    assert_eq!(compute_cvm_tool_schema_hash(&weather).unwrap(), hash);
    weather["inputSchema"]["properties"]["location"]["description"] = json!("City");
    weather["outputSchema"]["x-ui"] = json!({"layout":"compact"});
    assert_eq!(compute_cvm_tool_schema_hash(&weather).unwrap(), hash);
    weather["name"] = json!("get_snow");
    assert_ne!(compute_cvm_tool_schema_hash(&weather).unwrap(), hash);

    let unicode = json!({"name":"i18n","inputSchema":{"😀":true,"\u{E000}":1e30,"minimum":1e-8,"maximum":1e19,"x-test":false,"default":null}});
    assert_eq!(
        compute_cvm_tool_schema_hash(&unicode).unwrap(),
        "952332b2acf2123d35b224e37be0d63ce37e33adc30e40aaef088222f51ee6fd"
    );
    let local = json!({"name":"simple","inputSchema":{"$defs":{"test":{"type":"string"}},"properties":{"a":{"$ref":"#/$defs/test"}}}});
    assert_eq!(
        compute_cvm_tool_schema_hash(&local).unwrap(),
        "f115b71eee6f4d1b8fcf2731acf26b44e618e6822b183360e1bed5d73489ad1f"
    );
}

#[test]
fn schema_must_be_self_contained_and_bounded() {
    let mut deep = json!(true);
    for _ in 0..65 {
        deep = json!({"items":deep});
    }
    for schema in [
        deep,
        json!({"$ref":"https://schema.example/tool"}),
        json!({"$ref":"#/$defs/missing"}),
        json!({"$ref":true}),
        json!([]),
    ] {
        assert_eq!(
            compute_cvm_tool_schema_hash(&json!({"name":"x","inputSchema":schema})),
            Err(SchemaMismatch)
        );
    }
    assert_eq!(
        compute_cvm_tool_schema_hash(&json!({"inputSchema":{}})),
        Err(SchemaMismatch)
    );
}

#[test]
fn mcp_forms_keep_request_and_response_ids_distinct() {
    for (value, expected) in [
        (json!({"id":2,"method":"tools/list"}), Some(Request)),
        (
            json!({"method":"notifications/initialized"}),
            Some(Notification),
        ),
        (json!({"id":"srv","result":{}}), Some(Response)),
        (
            json!({"id":2,"error":{"code":-32000,"message":"offline"}}),
            Some(Response),
        ),
        (json!({"id":2,"error":{}}), None),
        (json!({"id":null,"method":"ping"}), None),
        (json!({"id":1.5,"method":"ping"}), None),
        (json!({"id":1,"method":"ping","params":[]}), None),
        (json!({"id":1,"method":"ping","result":{}}), None),
        (json!({"id":1,"error":{},"result":{}}), None),
        (json!({"id":1,"params":{},"result":{}}), None),
        (json!({"id":1,"method":""}), None),
        (json!({"id":1,"result":[]}), None),
    ] {
        let mut message = value;
        message["jsonrpc"] = json!("2.0");
        assert_eq!(mcp_message_form(&message), expected, "{message}");
    }
    for value in [
        Value::Null,
        json!([]),
        json!({}),
        json!({"jsonrpc":"1.0","method":"ping"}),
    ] {
        assert_eq!(mcp_message_form(&value), None);
    }
}

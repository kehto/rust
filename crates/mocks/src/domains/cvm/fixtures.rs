//! In-memory catalog. Schema hashes are the web mock's synthetic fixture IDs.
//! Never use these records to validate CEP-15 schemas on a live provider.

use crate::{
    find_linux_distro, linux_distros, search_linux_distros,
    store::{items, strings, text},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Announcement kinds supported by the mock server, tool and resource lists.
pub const MOCK_CVM_ANNOUNCEMENT_KINDS: [u64; 3] = [11316, 11317, 11318];

/// EchoVM and DistroVM as served by the web fixture. Their tool hashes are
/// synthetic identifiers, suitable only for testing selector behavior.
pub static MOCK_CVM_SERVERS: LazyLock<&'static [Value]> =
    LazyLock::new(|| items(&super::super::INITIAL["cvm"]["servers"]));

/// Find one of the two in-memory services by its seeded Nostr key.
///
/// ```
/// use kehto_mocks::{find_mock_cvm_server, mock_pubkey};
/// let echo = find_mock_cvm_server(&mock_pubkey("cvm:echo-vm")).unwrap();
/// assert_eq!(echo["family"], "echo");
/// ```
pub fn find_mock_cvm_server(pubkey: &str) -> Option<&'static Value> {
    MOCK_CVM_SERVERS
        .iter()
        .find(|row| row["server"]["pubkey"] == pubkey)
}

// Field order is observable inside MCP text. Use a struct so it stays stable
// whether or not a host enables serde_json's preserve_order feature.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Image<'a> {
    id: &'a Value,
    distro: &'a Value,
    version: &'a Value,
    file_name: &'a Value,
    size_bytes: &'a Value,
    sha256: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    mirrors: Option<&'a Value>,
}

fn image_fields(image: &Value, include_mirrors: bool) -> Image<'_> {
    Image {
        id: &image["id"],
        distro: &image["distro"],
        version: &image["version"],
        file_name: &image["fileName"],
        size_bytes: &image["sizeBytes"],
        sha256: &image["sha256"],
        mirrors: include_mirrors.then_some(&image["mirrors"]),
    }
}

fn text_result(content: &str, is_error: bool) -> Value {
    json!({"content":[{"type":"text","text":content}],"isError":is_error})
}

/// Execute a seeded tool. Unknown tools return `None`. Bad arguments to a
/// known tool return an MCP tool result with `isError` set.
pub fn run_mock_cvm_tool(fixture: &Value, name: &str, args: &Value) -> Option<Value> {
    if !items(&fixture["tools"])
        .iter()
        .any(|tool| tool["name"] == name)
    {
        return None;
    }
    Some(match name {
        "echo" => match args["text"].as_str() {
            Some(s) => text_result(s, false),
            None => text_result("echo requires a text argument", true),
        },
        "distro.lookup" => match args["query"].as_str() {
            None => text_result("distro.lookup requires a query argument", true),
            Some(query) => {
                let matches: Vec<_> = search_linux_distros(query)
                    .into_iter()
                    .map(|image| image_fields(image, false))
                    .collect();
                text_result(
                    &serde_json::to_string(&matches).expect("JSON catalog fields"),
                    false,
                )
            }
        },
        "distro.checksum" => match args["id"].as_str().and_then(find_linux_distro) {
            Some(image) => text_result(text(&image["sha256"]), false),
            None => text_result("unknown image id", true),
        },
        _ => return None,
    })
}

/// Return the complete ordered MCP contents list for a catalog resource.
/// Only the server advertising a given URI can read it.
pub fn read_mock_cvm_resource(fixture: &Value, uri: &str) -> Option<Vec<Value>> {
    if !items(&fixture["resources"])
        .iter()
        .any(|item| item["uri"] == uri)
    {
        return None;
    }
    let id = uri.strip_prefix("mock://distros/")?;
    let image = linux_distros().iter().find(|row| row["id"] == id)?;
    let content = serde_json::to_string(&image_fields(image, true)).expect("JSON resource fields");
    Some(vec![
        json!({"uri":uri,"mimeType":"application/json","text":content}),
    ])
}

pub(super) fn dispatch(fixture: &Value, mcp: &Value) -> Value {
    let params = &mcp["params"];
    let ok = |result: Value| json!({"jsonrpc":"2.0","id":mcp["id"],"result":result});
    let error = |code: i32, message: &str| json!({"jsonrpc":"2.0","id":mcp["id"],"error":{"code":code,"message":message}});
    let capabilities = &fixture["server"]["capabilities"];
    match text(&mcp["method"]) {
        "initialize" => {
            let capabilities: serde_json::Map<String, Value> = strings(capabilities)
                .map(|name| (name.to_owned(), json!({})))
                .collect();
            ok(json!({
                "protocolVersion":"2025-11-25","capabilities":capabilities,
                "serverInfo":{"name":fixture["server"]["name"],"version":"1.0.0"}
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => {
            let mut tools = fixture["tools"].clone();
            for tool in tools.as_array_mut().expect("bundled MCP tools") {
                tool.as_object_mut()
                    .expect("bundled MCP tool")
                    .remove("schemaHash");
            }
            ok(json!({"tools":tools}))
        }
        "tools/call" => {
            let name = text(&params["name"]);
            match run_mock_cvm_tool(fixture, name, &params["arguments"]) {
                Some(result) => ok(result),
                None => error(-32602, &format!("Unknown tool: {name}")),
            }
        }
        "resources/list" if strings(capabilities).any(|s| s == "resources") => {
            ok(json!({"resources":fixture["resources"]}))
        }
        "resources/read" => {
            let uri = text(&params["uri"]);
            match read_mock_cvm_resource(fixture, uri) {
                Some(contents) => ok(json!({"contents":contents})),
                None => error(-32002, &format!("Resource not found: {uri}")),
            }
        }
        _ => error(-32601, "Method not found"),
    }
}

use super::resource_authorization::{ResourceAuthorizationError, ResourceCaller};
use super::resource_types::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use url::Url;

const DEFAULT_MAX_BYTES: usize = 10 * 1024 * 1024;
const DEFAULT_MAX_URLS: usize = 100;

fn invalid(reason: impl Into<String>) -> ResourceServiceError {
    ResourceServiceError::new(ResourceErrorCode::InvalidRequest, reason)
}

fn blossom_hash(url: &Url) -> Result<String, ResourceServiceError> {
    // PR 80 ae5b9c6 uses BUD-10. An older web test hands blossom:sha256:<hex>
    // to the host resolver. Do not silently accept the retired form.
    let Some((hash, extension)) = url.path().split_once('.') else {
        return Err(invalid("invalid Blossom URI"));
    };
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || extension.is_empty()
        || extension.contains('/')
        || url.fragment().is_some()
    {
        return Err(invalid("invalid Blossom URI"));
    }
    Ok(hash.into())
}

pub(super) fn validate_url(raw: &str) -> Result<Option<String>, ResourceServiceError> {
    // A verified Hashtree adapter owns checksum, TLV, key, path and root
    // validation. No fallback dispatches Hashtree input to an HTTP resolver.
    if raw.starts_with("nhash1") {
        return Ok(None);
    }
    let url = Url::parse(raw).map_err(|_| invalid(format!("invalid URL: {raw}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ResourceAuthorizationError::Credentials.into());
    }
    match url.scheme() {
        "blossom" => blossom_hash(&url).map(Some),
        "data" | "https" | "nostr" | "htree" | "hashtree" => Ok(None),
        _ => Err(ResourceServiceError::new(
            ResourceErrorCode::UnsupportedScheme,
            "unsupported scheme",
        )),
    }
}

fn encode(
    response: ResourceResponse,
    max: usize,
    hash: Option<String>,
) -> Result<Value, ResourceServiceError> {
    if response.bytes.len() > max {
        return Err(ResourceServiceError::new(
            ResourceErrorCode::TooLarge,
            format!("resource exceeds {max} bytes"),
        ));
    }
    if let Some(expected) = hash {
        let digest = response
            .original_digest
            .unwrap_or_else(|| Sha256::digest(&response.bytes).into());
        if hex::encode(digest) != expected {
            return Err(ResourceServiceError::new(
                ResourceErrorCode::DecodeFailed,
                "Blossom hash mismatch",
            ));
        }
    }
    // The host resolver must sniff and rasterize in isolation before delivery.
    // Refuse raw SVG even when a resolver supplied a generic MIME type.
    if response.mime == "image/svg+xml"
        || response
            .bytes
            .windows(4)
            .any(|s| s.eq_ignore_ascii_case(b"<svg"))
    {
        return Err(ResourceServiceError::new(
            ResourceErrorCode::DecodeFailed,
            "SVG requires isolated rasterization",
        ));
    }
    Ok(json!({"blob": STANDARD.encode(response.bytes), "mime": response.mime}))
}

pub(super) enum ResourceInput {
    Info,
    One(ResourceBytesRequest),
    Many(Vec<String>),
}

impl ResourceInput {
    pub fn from_message(operation: &str, msg: &Value) -> Result<Self, ResourceServiceError> {
        match operation {
            "resource.info" => Ok(Self::Info),
            "resource.bytes" => {
                let url = msg["url"]
                    .as_str()
                    .ok_or_else(|| invalid("resource.bytes requires a URL"))?;
                Ok(Self::One(ResourceBytesRequest { url: url.into() }))
            }
            _ => {
                let urls: Vec<String> =
                    serde_json::from_value(msg["urls"].clone()).unwrap_or_default();
                if urls.is_empty() {
                    return Err(invalid(
                        "resource.bytesMany requires a non-empty urls array",
                    ));
                }
                Ok(Self::Many(urls))
            }
        }
    }
}

pub(super) struct ResourceJob {
    pub caller: ResourceCaller,
    pub info: ResourceInfoProvider,
    pub fetch: Arc<ResourceResolver>,
    pub input: ResourceInput,
}

impl ResourceJob {
    fn item(&self, url: &str, max: usize) -> Result<Value, ResourceServiceError> {
        let expected = validate_url(url)?;
        let mut init = self.caller.begin(url)?;
        let response = (self.fetch)(url, &mut init)?;
        if init.cancelled() {
            return Err(ResourceAuthorizationError::Denied.into());
        }
        encode(response, max, expected)
    }

    fn result(&self) -> Result<Value, ResourceServiceError> {
        let info = match &self.info {
            ResourceInfoProvider::Static(info) => info.clone(),
            ResourceInfoProvider::Dynamic(resolve) => resolve(&self.caller.info)?,
        };
        let max = info.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        match &self.input {
            ResourceInput::Info => Ok(json!({"info": info})),
            ResourceInput::One(request) => self.item(&request.url, max),
            ResourceInput::Many(urls) => {
                let max_urls = info.max_urls.unwrap_or(DEFAULT_MAX_URLS);
                if urls.len() > max_urls {
                    return Err(ResourceServiceError::new(
                        ResourceErrorCode::TooLarge,
                        format!("resource.bytesMany exceeds {max_urls} URLs"),
                    ));
                }
                let mut items = Vec::with_capacity(urls.len());
                for url in urls {
                    if self.caller.cancelled() {
                        return Err(ResourceAuthorizationError::Denied.into());
                    }
                    match self.item(url, max) {
                        Ok(mut value) => {
                            value["ok"] = json!(true);
                            value["url"] = json!(url);
                            items.push(value);
                        }
                        Err(error) => items.push(json!({
                            "url":url, "ok": false, "error":error.code, "message":error.message
                        })),
                    }
                }
                Ok(json!({"items":items}))
            }
        }
    }

    pub fn run(self, operation: &str, id: &str) -> Value {
        if self.caller.cancelled() {
            return failure(operation, id, ResourceAuthorizationError::Denied.into());
        }
        match self.result() {
            Ok(mut value) => {
                value["type"] = json!(format!("{operation}.result"));
                value["id"] = json!(id);
                value
            }
            // The web provider reports "unavailable". NAP-RESOURCE #80 omits
            // an introspection-specific failure in the byte error table.
            Err(error) if operation == "resource.info" => json!({
                "type":"resource.info.error","id":id,"error":"unavailable","message":error.message
            }),
            Err(error) => failure(operation, id, error),
        }
    }
}

pub(super) fn failure(operation: &str, id: &str, err: ResourceServiceError) -> Value {
    json!({"type":format!("{operation}.error"),"id":id,"error":err.code,"message":err.message})
}

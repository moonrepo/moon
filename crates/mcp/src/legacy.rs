//! Support for legacy MCP clients: protocol revisions `2025-11-25` and earlier,
//! which open a connection with an `initialize` handshake, instead of declaring
//! the protocol version and capabilities in the `_meta` of every request, as
//! the `2026-07-28` (modern) revision does.
//!
//! The SDK only implements the modern revision, and passes any request that
//! does not parse as a modern request (like `initialize`, or a `tools/list`
//! without `_meta`) to the custom request handler, which serves them with these
//! functions. This makes the server dual-era, as described in the
//! [specification](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning#backward-compatibility-with-initialization-based-versions).

use rust_mcp_sdk::ServerDetails;
use rust_mcp_sdk::schema::{
    CallToolRequestParams, GenericResult, ProtocolVersion, RequestMetaObject, RpcError,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Legacy protocol versions that are supported, latest first.
pub const LEGACY_PROTOCOL_VERSIONS: [&str; 4] =
    ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Fields of a result that only exist in the modern revision.
const MODERN_RESULT_FIELDS: [&str; 3] = ["cacheScope", "resultType", "ttlMs"];

/// All protocol versions that are supported, modern and legacy, latest first.
pub fn supported_protocol_versions() -> Vec<String> {
    let mut versions = vec![ProtocolVersion::latest().to_string()];
    versions.extend(LEGACY_PROTOCOL_VERSIONS.map(String::from));
    versions
}

/// Negotiate the legacy protocol version for an `initialize` request:
/// the requested version if it's supported, otherwise the latest.
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    requested
        .and_then(|requested| {
            LEGACY_PROTOCOL_VERSIONS
                .into_iter()
                .find(|version| *version == requested)
        })
        .unwrap_or(LEGACY_PROTOCOL_VERSIONS[0])
}

/// Create the result of an `initialize` request.
pub fn create_initialize_result(
    params: Option<&Map<String, Value>>,
    details: &ServerDetails,
) -> Result<GenericResult, RpcError> {
    let requested = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str);

    let mut fields = Map::new();

    fields.insert(
        "protocolVersion".into(),
        negotiate_protocol_version(requested).into(),
    );
    fields.insert("capabilities".into(), to_json(&details.capabilities)?);
    fields.insert("serverInfo".into(), to_json(&details.server_info)?);

    if let Some(instructions) = &details.instructions {
        fields.insert("instructions".into(), instructions.as_str().into());
    }

    Ok(create_result(fields))
}

/// Create an empty result, like for a `ping` request.
pub fn create_empty_result() -> GenericResult {
    create_result(Map::new())
}

/// Convert the result of a modern request into a legacy result,
/// by removing the fields that only exist in the modern revision.
pub fn create_legacy_result(result: impl Serialize) -> Result<GenericResult, RpcError> {
    let Value::Object(mut fields) = to_json(result)? else {
        return Err(RpcError::internal_error().with_message("Result is not an object."));
    };

    for field in MODERN_RESULT_FIELDS {
        fields.remove(field);
    }

    Ok(create_result(fields))
}

#[derive(Deserialize)]
struct LegacyCallToolParams {
    name: String,

    #[serde(default)]
    arguments: Option<Map<String, Value>>,
}

/// Parse the params of a legacy `tools/call` request into modern params.
pub fn parse_call_tool_params(
    params: Option<Map<String, Value>>,
) -> Result<CallToolRequestParams, RpcError> {
    let params: LegacyCallToolParams =
        serde_json::from_value(Value::Object(params.unwrap_or_default())).map_err(|error| {
            RpcError::invalid_params().with_message(format!("Invalid tools/call params: {error}"))
        })?;

    Ok(CallToolRequestParams {
        arguments: params.arguments,
        input_responses: None,
        meta: RequestMetaObject {
            protocol_version: ProtocolVersion::latest().to_string(),
            ..Default::default()
        },
        name: params.name,
        request_state: None,
    })
}

/// Error for a modern request without the required `_meta`, or a legacy
/// request that was sent before `initialize`.
pub fn missing_meta_error(method: &str) -> RpcError {
    RpcError::invalid_params()
        .with_message(format!(
            "Missing required _meta for '{method}'. Clients of protocol {} must declare it on \
             every request, while clients of protocol {} and earlier must send an initialize \
             request first.",
            ProtocolVersion::latest(),
            LEGACY_PROTOCOL_VERSIONS[0],
        ))
        .with_data(Some(json!({ "supported": supported_protocol_versions() })))
}

/// Error for a method that is not supported in either revision.
pub fn method_not_found_error(method: &str) -> RpcError {
    RpcError::method_not_found()
        .with_message(format!("Method '{method}' is not supported."))
        .with_data(Some(json!({ "supported": supported_protocol_versions() })))
}

fn create_result(fields: Map<String, Value>) -> GenericResult {
    // The SDK always serializes `resultType`, which legacy clients ignore
    GenericResult {
        meta: None,
        result_type: "complete".into(),
        extra: Some(fields),
    }
}

fn to_json(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value)
        .map_err(|error| RpcError::internal_error().with_message(error.to_string()))
}

//! JSON-RPC 2.0 envelopes, standard & Axvel error codes, and the `RpcMethod` trait.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON-RPC version string required on every message.
pub const JSONRPC_VERSION: &str = "2.0";

/// Standard JSON-RPC 2.0 error codes.
pub mod error_codes {
    /// Invalid JSON was received by the server.
    pub const PARSE_ERROR: i32 = -32700;
    /// The JSON sent is not a valid Request object.
    pub const INVALID_REQUEST: i32 = -32600;
    /// The method does not exist / is not available.
    pub const METHOD_NOT_FOUND: i32 = -32601;
    /// Invalid method parameter(s).
    pub const INVALID_PARAMS: i32 = -32602;
    /// Internal JSON-RPC error.
    pub const INTERNAL_ERROR: i32 = -32603;

    /// Requested resource was not found.
    pub const NOT_FOUND: i32 = -32010;
    /// Operation was blocked by policy or user denial.
    pub const POLICY_DENIED: i32 = -32011;
    /// Daemon or resource is currently busy.
    pub const BUSY: i32 = -32012;
    /// Upstream inference provider returned an error.
    pub const PROVIDER_ERROR: i32 = -32013;
    /// Operation was cancelled.
    pub const CANCELLED: i32 = -32014;
    /// Client/daemon protocol version mismatch.
    pub const VERSION_MISMATCH: i32 = -32015;
    /// Connection or request lacks a valid authentication token.
    pub const UNAUTHORIZED: i32 = -32016;
}

/// JSON-RPC 2.0 request identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RequestId {
    /// Numeric request ID.
    Number(i64),
    /// String request ID.
    String(String),
}

impl From<i64> for RequestId {
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

impl From<String> for RequestId {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

/// Outbound/inbound JSON-RPC 2.0 request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcRequest {
    /// Protocol version (`"2.0"`).
    pub jsonrpc: String,
    /// Correlation identifier.
    pub id: RequestId,
    /// RPC method name (e.g. `"turn.submit"`).
    pub method: String,
    /// Optional structured parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    /// Construct a new JSON-RPC 2.0 request.
    #[must_use]
    pub fn new(id: impl Into<RequestId>, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// JSON-RPC 2.0 server/client notification (no `id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcNotification {
    /// Protocol version (`"2.0"`).
    pub jsonrpc: String,
    /// Notification method name (e.g. `"event"`).
    pub method: String,
    /// Optional structured parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl JsonRpcNotification {
    /// Construct a new JSON-RPC 2.0 notification.
    #[must_use]
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            method: method.into(),
            params,
        }
    }
}

/// Structured JSON-RPC 2.0 error payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcError {
    /// Numeric error code.
    pub code: i32,
    /// Short human-readable summary.
    pub message: String,
    /// Optional structured diagnostic details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcError {
    /// Construct a JSON-RPC error object.
    #[must_use]
    pub fn new(code: i32, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            code,
            message: message.into(),
            data,
        }
    }
}

/// JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcResponse {
    /// Protocol version (`"2.0"`).
    pub jsonrpc: String,
    /// Matching request identifier (`None` only for parse/invalid-request errors).
    pub id: Option<RequestId>,
    /// Successful result payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error payload when the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    /// Build a success response.
    #[must_use]
    pub fn ok(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id: Some(id),
            result: Some(result),
            error: None,
        }
    }

    /// Build an error response.
    #[must_use]
    pub fn err(id: Option<RequestId>, error: JsonRpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Any JSON-RPC 2.0 frame received over an NDJSON stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcMessage {
    /// A request expecting a response (requires `id` and `method`).
    Request(JsonRpcRequest),
    /// A one-way notification (requires `method`, no `id`).
    Notification(JsonRpcNotification),
    /// A response to an earlier request (no `method`).
    Response(JsonRpcResponse),
}

/// Marker trait binding an RPC method name to its strongly typed `Params` and `Result`.
pub trait RpcMethod {
    /// Wire method name (e.g. `"daemon.hello"`).
    const METHOD: &'static str;
    /// Request parameters type.
    type Params: Serialize + DeserializeOwned + JsonSchema + Send + Sync;
    /// Response result type.
    type Result: Serialize + DeserializeOwned + JsonSchema + Send + Sync;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_round_trips() {
        let req = JsonRpcRequest::new(7_i64, "turn.submit", Some(json!({"x": 1})));
        let raw = serde_json::to_string(&req).expect("serialize req");
        let parsed: JsonRpcMessage = serde_json::from_str(&raw).expect("parse msg");
        assert_eq!(parsed, JsonRpcMessage::Request(req));

        let ok = JsonRpcResponse::ok(RequestId::Number(7), json!({"ok": true}));
        let raw_ok = serde_json::to_string(&ok).expect("serialize ok");
        assert!(!raw_ok.contains("\"error\""));
        let parsed_ok: JsonRpcMessage = serde_json::from_str(&raw_ok).expect("parse ok");
        assert_eq!(parsed_ok, JsonRpcMessage::Response(ok));

        let err = JsonRpcResponse::err(
            Some(RequestId::String("abc".into())),
            JsonRpcError::new(error_codes::UNAUTHORIZED, "unauthorized", None),
        );
        let raw_err = serde_json::to_string(&err).expect("serialize err");
        assert!(!raw_err.contains("\"result\""));
        let parsed_err: JsonRpcResponse = serde_json::from_str(&raw_err).expect("parse err");
        assert_eq!(parsed_err, err);

        let notif = JsonRpcNotification::new("event", Some(json!({"seq": 1})));
        let raw_notif = serde_json::to_string(&notif).expect("serialize notif");
        let parsed_notif: JsonRpcMessage = serde_json::from_str(&raw_notif).expect("parse notif");
        assert_eq!(parsed_notif, JsonRpcMessage::Notification(notif));
    }
}

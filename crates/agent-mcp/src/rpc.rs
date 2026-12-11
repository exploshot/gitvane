use serde::Serialize;
use serde_json::Value;

pub const JSON_RPC_VERSION: &str = "2.0";

pub fn success<I: Serialize, R: Serialize>(id: I, result: R) -> Result<Value, serde_json::Error> {
    serde_json::to_value(Success { jsonrpc: JSON_RPC_VERSION, id, result })
}

#[derive(Serialize)]
struct Success<I, R> {
    jsonrpc: &'static str,
    id: I,
    result: R,
}

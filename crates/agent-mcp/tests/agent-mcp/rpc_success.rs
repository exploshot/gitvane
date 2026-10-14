use agent_mcp::rpc::{JSON_RPC_VERSION, success};
use serde_json::json;

#[test]
fn success_preserves_request_id_and_result_shape() {
    let id = json!(7);
    let result = json!({"content": [{"type": "text", "text": "ok"}], "isError": false});

    let response = success(&id, &result).expect("serializable success response");

    assert_eq!(
        response,
        json!({
            "jsonrpc": JSON_RPC_VERSION,
            "id": id,
            "result": result
        })
    );
}

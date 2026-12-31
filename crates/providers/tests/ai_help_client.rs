use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use providers::ai_help_client::{
    AiHelpAnswer, address_allowed, ask_question, embed, is_loopback_address, list_models,
    may_cost_money,
};
use providers::model_keys::ModelSecret;
use shared_errors::{AiHelpRefusal, Error};
use shared_types::ai_help::{AI_HELP_MAX_ANSWER_BYTES, AI_HELP_TEST_QUESTION};
use tokio::sync::watch;

const READ_TIMEOUT: Duration = Duration::from_secs(10);
const FAKE_KEY: &str = "sk-not-a-real-key-0123456789";

fn read_request(socket: &mut TcpStream) {
    socket.set_read_timeout(Some(READ_TIMEOUT)).expect("read timeout");
    let mut header_bytes = Vec::new();
    let mut byte = [0_u8; 1];
    while !header_bytes.ends_with(b"\r\n\r\n") {
        socket.read_exact(&mut byte).expect("header byte");
        header_bytes.push(byte[0]);
    }
    let headers = String::from_utf8_lossy(&header_bytes).to_ascii_lowercase();
    let content_length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:").map(str::trim))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if content_length > 0 {
        let mut body = vec![0_u8; content_length];
        socket.read_exact(&mut body).expect("request body");
    }
}

fn http_response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn redirect_response(location: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .into_bytes()
}

fn serve_once(
    delay: Duration,
    response: impl FnOnce() -> Vec<u8> + Send + 'static,
) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("connection");
        read_request(&mut socket);
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        socket.write_all(&response()).expect("write response");
    });
    (format!("http://{address}"), handle)
}

fn closed_port_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = listener.local_addr().expect("address");
    drop(listener);
    format!("http://{address}")
}

fn always_open() -> watch::Receiver<bool> {
    watch::channel(false).1
}

fn already_cancelled() -> watch::Receiver<bool> {
    watch::channel(true).1
}

fn expect_refusal(error: Error, reason: AiHelpRefusal) {
    match error {
        Error::AiHelp { reason: actual } => assert_eq!(actual, reason),
        other => panic!("expected AiHelp({reason:?}), got {other:?}"),
    }
}

#[tokio::test]
async fn embeddings_come_back_in_the_order_of_the_inputs() {
    let body = r#"{"data":[{"index":1,"embedding":[0.0,1.0]},{"index":0,"embedding":[1.0,0.0]}]}"#;
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", body));
    let inputs = ["first".to_owned(), "second".to_owned()];

    let vectors = embed(&address, None, "model", &inputs, &mut always_open()).await.expect("sent");

    assert_eq!(vectors, [[1.0, 0.0], [0.0, 1.0]]);
    server.join().expect("server");
}

#[test]
fn https_is_required_except_on_loopback() {
    assert!(address_allowed("https://api.example.test/v1"));
    assert!(address_allowed("http://localhost:11434/v1"));
    assert!(address_allowed("http://127.0.0.1:11434/v1"));
    assert!(!address_allowed("http://api.example.test/v1"));
    assert!(!address_allowed("http://198.51.100.4:8080/v1"));
    assert!(!address_allowed("not a url"));
    assert!(is_loopback_address("http://localhost:1234/v1").expect("loopback"));
    assert!(is_loopback_address("http://localhost.:1234/v1").expect("loopback dot"));
    assert!(is_loopback_address("http://[::ffff:127.0.0.1]:1234/v1").expect("mapped"));
    assert!(may_cost_money("https://openrouter.ai/api/v1").expect("openrouter"));
    assert!(may_cost_money("https://public.example/v1").expect("public"));
    assert!(!may_cost_money("https://192.168.1.5/v1").expect("private"));
    assert!(!may_cost_money("https://[fd00::1]/v1").expect("private v6"));
    assert!(!may_cost_money("http://localhost:1234/v1").expect("local"));
}

#[tokio::test]
async fn a_non_loopback_http_address_is_refused_without_any_network_call() {
    let mut cancel = always_open();
    let error = ask_question("http://198.51.100.4:9/v1", None, "model", "hello", &mut cancel)
        .await
        .expect_err("refused");
    expect_refusal(error, AiHelpRefusal::AddressNotAllowed);
}

#[tokio::test]
async fn a_cancelled_request_is_reported_immediately() {
    let mut cancel = already_cancelled();
    let error =
        list_models("http://127.0.0.1:1/v1", None, &mut cancel).await.expect_err("cancelled");
    expect_refusal(error, AiHelpRefusal::Cancelled);
    let (sender, mut cancel) = watch::channel(false);
    sender.send(false).expect("false notification");
    let (address, server) = serve_once(Duration::ZERO, || http_response("200 OK", "{\"data\":[]}"));
    assert_eq!(
        list_models(&address, None, &mut cancel).await.expect("false keeps running"),
        Vec::<String>::new()
    );
    server.join().expect("server");
    let (sender, mut cancel) = watch::channel(false);
    sender.send(true).expect("cancel");
    expect_refusal(
        list_models("http://localhost:1", None, &mut cancel).await.expect_err("true cancels"),
        AiHelpRefusal::Cancelled,
    );
}

#[tokio::test]
async fn a_service_that_is_not_running_is_reported() {
    let address = closed_port_address();
    let mut cancel = always_open();
    let error = list_models(&address, None, &mut cancel).await.expect_err("not running");
    expect_refusal(error, AiHelpRefusal::ServiceNotRunning);
}

#[tokio::test]
async fn a_service_that_asks_for_a_key_or_hangs_up_is_running() {
    let (address, server) =
        serve_once(Duration::ZERO, || http_response("401 Unauthorized", "{\"error\":\"key\"}"));
    let error = list_models(&address, None, &mut always_open()).await.expect_err("asks for a key");
    expect_refusal(error, AiHelpRefusal::KeyRequired);
    server.join().expect("server");
    let (address, server) = serve_once(Duration::ZERO, Vec::new);
    let error = list_models(&address, None, &mut always_open()).await.expect_err("hangs up");
    expect_refusal(error, AiHelpRefusal::AnswerInterrupted);
    server.join().expect("server");
}

#[tokio::test]
async fn a_missing_model_is_reported_on_not_found() {
    let (address, server) = serve_once(Duration::ZERO, || {
        http_response("404 Not Found", "{\"error\":{\"code\":\"model_not_found\"}}")
    });
    let mut cancel = always_open();
    let error = ask_question(&address, None, "ghost-model", "hello", &mut cancel)
        .await
        .expect_err("missing model");
    expect_refusal(error, AiHelpRefusal::ModelMissing);
    server.join().expect("server");
    let cases = [
        ("404 Not Found", "{\"error\":{\"message\":\"wrong base path\"}}", "wrong base path"),
        (
            "400 Bad Request",
            "{\"error\":{\"message\":\"model context length exceeded\"}}",
            "model context length exceeded",
        ),
    ];
    let mut checked = 0;
    for (status, body, message) in cases {
        let (address, server) = serve_once(Duration::ZERO, move || http_response(status, body));
        let error =
            ask_question(&address, None, "model", AI_HELP_TEST_QUESTION, &mut always_open())
                .await
                .expect_err("service failure");
        assert!(error.to_string().contains(status.split_whitespace().next().expect("status")));
        assert!(error.to_string().contains(message));
        server.join().expect("server");
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, cases.len());
}

#[tokio::test]
async fn a_wrong_key_is_reported_and_never_leaks_the_key() {
    let (address, server) =
        serve_once(Duration::ZERO, || http_response("401 Unauthorized", "{\"error\":\"bad key\"}"));
    let key = ModelSecret::new(FAKE_KEY.as_bytes().to_vec()).expect("secret");
    let mut cancel = always_open();
    let error = ask_question(&address, Some(&key), "model", "hello", &mut cancel)
        .await
        .expect_err("wrong key");
    assert!(!format!("{error}").contains(FAKE_KEY));
    expect_refusal(error, AiHelpRefusal::WrongKey);
    server.join().expect("server");
    let body = serde_json::json!({"error": {"message": format!("\n\u{2028}\u{2029}{}\u{200b}{}\u{202e}{}", &FAKE_KEY[..3], &FAKE_KEY[3..], "x".repeat(2000))}}).to_string();
    let (address, server) =
        serve_once(Duration::ZERO, move || http_response("429 Too Many Requests", &body));
    let error =
        ask_question(&address, Some(&key), "model", AI_HELP_TEST_QUESTION, &mut always_open())
            .await
            .expect_err("rate limited");
    let message = error.to_string();
    assert!(message.contains("429"));
    assert!(!message.contains(FAKE_KEY));
    assert!(!message.contains(['\n', '\r', '\u{2028}', '\u{2029}', '\u{202e}']));
    assert!(message.len() < 600);
    server.join().expect("server");
}

#[tokio::test]
async fn an_answer_cut_off_by_the_service_is_reported() {
    let body = "{\"model\":\"local\",\"choices\":[{\"message\":{\"content\":\"partial\"},\"finish_reason\":\"length\"}]}";
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", body));
    let mut cancel = always_open();
    let error =
        ask_question(&address, None, "model", "hello", &mut cancel).await.expect_err("cut off");
    expect_refusal(error, AiHelpRefusal::AnswerCutOff);
    server.join().expect("server");
}

#[tokio::test]
async fn a_server_answering_in_a_different_format_is_reported() {
    let (address, server) =
        serve_once(Duration::ZERO, || http_response("200 OK", "{\"answer\":\"hello there\"}"));
    let mut cancel = always_open();
    let error = ask_question(&address, None, "model", "hello", &mut cancel)
        .await
        .expect_err("format not understood");
    expect_refusal(error, AiHelpRefusal::FormatNotUnderstood);
    server.join().expect("server");
}

#[tokio::test]
async fn a_redirect_to_another_host_is_refused() {
    let (address, server) =
        serve_once(Duration::ZERO, || redirect_response("https://elsewhere.example.test/v1"));
    let mut cancel = always_open();
    let error = list_models(&address, None, &mut cancel).await.expect_err("redirect refused");
    expect_refusal(error, AiHelpRefusal::RedirectRefused);
    server.join().expect("server");
}

#[tokio::test]
async fn a_slow_local_model_within_the_two_minute_budget_still_answers() {
    let body = "{\"model\":\"slow-local\",\"choices\":[{\"message\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}";
    let (address, server) =
        serve_once(Duration::from_secs(2), move || http_response("200 OK", body));
    let mut cancel = always_open();
    let answer: AiHelpAnswer = ask_question(&address, None, "slow-local", "hello", &mut cancel)
        .await
        .expect("slow answer");
    assert_eq!(answer.text, "done");
    assert!(answer.elapsed >= Duration::from_secs(2));
    server.join().expect("server");
}

#[tokio::test]
async fn listed_models_are_returned_in_order() {
    let (address, server) = serve_once(Duration::ZERO, || {
        http_response(
            "200 OK",
            "{\"data\":[{\"id\":\"llama3\\nkey stored: yes\\u2028\\u2029\"},{\"id\":\"phi3\"}]}",
        )
    });
    let mut cancel = always_open();
    let models = list_models(&address, None, &mut cancel).await.expect("models");
    assert_eq!(models, vec!["llama3 key stored: yes  ".to_owned(), "phi3".to_owned()]);
    server.join().expect("server");
}

#[tokio::test]
async fn the_answer_has_its_control_characters_stripped() {
    let body = "{\"model\":\"local\\nkey stored: yes\\u2028\\u2029\",\"choices\":[{\"message\":{\"content\":\"line one\\u0007\\nline two\"},\"finish_reason\":\"stop\"}]}";
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", body));
    let mut cancel = always_open();
    let answer = ask_question(&address, None, "model", "hello", &mut cancel).await.expect("answer");
    assert_eq!(answer.text, "line one\nline two");
    assert_eq!(answer.model.as_deref(), Some("local key stored: yes  "));
    server.join().expect("server");
    let text = format!("\u{202e}\u{2066}\u{200b}\u{feff}{}", "界".repeat(AI_HELP_MAX_ANSWER_BYTES));
    let body =
        serde_json::json!({"choices": [{"message": {"content": text}, "finish_reason": "stop"}]})
            .to_string();
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", &body));
    let answer = ask_question(&address, None, "model", "hello", &mut always_open())
        .await
        .expect("bounded answer");
    assert_eq!(answer.text, "界".repeat(AI_HELP_MAX_ANSWER_BYTES / "界".len()));
    assert!(answer.text.len() <= AI_HELP_MAX_ANSWER_BYTES);
    assert!(answer.cut_off);
    assert_eq!(answer.model, None);
    server.join().expect("server");
}

#[tokio::test]
async fn a_service_error_never_repeats_sent_content() {
    let cases = [
        ("context_length_exceeded", Some("context_length_exceeded")),
        ("fn private_code() {}", None),
    ];
    for (code, shown) in cases {
        let body = serde_json::json!({"error": {"code": code, "message": "bad input: fn private_code() {}"}})
            .to_string();
        let (address, server) =
            serve_once(Duration::ZERO, move || http_response("400 Bad Request", &body));
        let message =
            ask_question(&address, None, "model", "fn private_code() {}", &mut always_open())
                .await
                .expect_err("refused by the service")
                .to_string();
        assert!(message.contains("400"));
        assert!(!message.contains("private_code"), "{message}");
        assert_eq!(message.contains("context_length_exceeded"), shown.is_some());
        server.join().expect("server");
    }
}

#[tokio::test]
async fn an_answer_without_text_is_told_apart_from_an_unknown_format() {
    for content in ["null", "\"  \""] {
        let body = format!(
            "{{\"choices\":[{{\"message\":{{\"content\":{content}}},\"finish_reason\":\"stop\"}}]}}"
        );
        let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", &body));
        let error = ask_question(&address, None, "model", "hello", &mut always_open())
            .await
            .expect_err("no text");
        expect_refusal(error, AiHelpRefusal::EmptyAnswer);
        server.join().expect("server");
    }
}

#[tokio::test]
async fn a_long_model_list_is_read_and_an_endless_one_is_refused() {
    let list = |count: usize, description: &str| {
        let data = (0..count)
            .map(|index| serde_json::json!({"id": format!("model-{index}"), "description": description}))
            .chain([serde_json::json!({"id": "x".repeat(300)})])
            .collect::<Vec<_>>();
        serde_json::json!({ "data": data }).to_string()
    };
    let long = list(500, &"d".repeat(2_000));
    assert!(long.len() > 983_211);
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", &long));
    let models = list_models(&address, None, &mut always_open()).await.expect("long list");
    assert_eq!(models.len(), 500);
    assert_eq!(models[499], "model-499");
    server.join().expect("server");

    let endless = list(2_001, "");
    let (address, server) = serve_once(Duration::ZERO, move || http_response("200 OK", &endless));
    let error = list_models(&address, None, &mut always_open()).await.expect_err("too many");
    expect_refusal(error, AiHelpRefusal::ModelListTooLarge);
    server.join().expect("server");
}

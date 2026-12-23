use crate::common::assert_failure;
use crate::issue_browse::provider_test_certificate;
use openssl::ssl::SslAcceptor;
use providers::feedback::FEEDBACK_FORM_UUID;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};

const FEEDBACK_HOST: &str = "aethercrystal.youtrack.cloud";
const SUMMARY: &str = "Feedback over a real connection";
const HEADER_END: &[u8] = b"\r\n\r\n";
const CLEARED_VARIABLES: [&str; 6] =
    ["NO_PROXY", "no_proxy", "https_proxy", "ALL_PROXY", "all_proxy", "SSL_CERT_DIR"];

struct Received {
    line: String,
    body: String,
}

fn read_header(stream: &mut impl Read) -> String {
    let mut header = Vec::new();
    while !header.ends_with(HEADER_END) {
        let mut byte = [0_u8];
        stream.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
    }
    String::from_utf8(header).unwrap()
}

fn form() -> Value {
    json!({"form": {
        "uuid": FEEDBACK_FORM_UUID, "useCaptcha": false, "disabled": false, "allowedOrigins": null,
        "blocks": [
            {"$type": "EmailFeedbackBlock"},
            {"$type": "SummaryFeedbackBlock"},
            {"$type": "DescriptionFeedbackBlock"},
            {"$type": "CustomFieldFeedbackBlock", "id": "302-3", "projectField": {
                "id": "180-27", "$type": "EnumProjectCustomField",
                "field": {"name": "Type", "fieldType": {"isMultiValue": false, "valueType": "enum"}},
            }},
            {"$type": "AttachmentsFeedbackBlock", "id": "362-0"},
        ],
    }})
}

fn answer(
    mut tunnel: TcpStream,
    acceptor: &SslAcceptor,
    receipt: Option<&Value>,
    received: &Sender<Received>,
) {
    let connect = read_header(&mut tunnel);
    assert!(connect.starts_with(&format!("CONNECT {FEEDBACK_HOST}:443 ")), "{connect}");
    tunnel.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
    let mut stream = acceptor.accept(tunnel).unwrap();
    let header = read_header(&mut stream);
    let length = header
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
    let mut body = vec![0_u8; length];
    stream.read_exact(&mut body).unwrap();
    let line = header.lines().next().unwrap().to_owned();
    let reply = if line.starts_with("POST ") {
        receipt.cloned()
    } else if line.contains("/possibleValues") {
        Some(json!([{"id": "157-44", "name": "Question"}]))
    } else {
        Some(form())
    };
    received.send(Received { line, body: String::from_utf8(body).unwrap() }).unwrap();
    let Some(reply) = reply.map(|reply| reply.to_string()) else {
        return;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    stream.write_all(format!("{head}{reply}").as_bytes()).unwrap();
}

fn serve(receipt: Option<Value>) -> (String, String, Receiver<Received>) {
    let (acceptor, certificate) = provider_test_certificate(FEEDBACK_HOST);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let (sender, received) = channel();
    std::thread::spawn(move || {
        for tunnel in listener.incoming() {
            answer(tunnel.unwrap(), &acceptor, receipt.as_ref(), &sender);
        }
    });
    (proxy, certificate, received)
}

fn submit(receipt: Option<Value>) -> (Value, Vec<Received>) {
    let (proxy, certificate, received) = serve(receipt);
    let directory = tempfile::tempdir().unwrap();
    let certificate_path = directory.path().join("root.pem");
    std::fs::write(&certificate_path, certificate).unwrap();
    let draft = json!({
        "reporter": {"kind": "anonymous"},
        "summary": SUMMARY,
        "description": "Details",
        "kindId": "157-44",
    })
    .to_string();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    for variable in CLEARED_VARIABLES {
        command.env_remove(variable);
    }
    let output = command
        .args(["--json", "feedback", "submit", "--draft", &draft])
        .env("GITVANE_DATA_DIR", directory.path().join("data"))
        .env("HTTPS_PROXY", proxy)
        .env("SSL_CERT_FILE", certificate_path)
        .output()
        .unwrap();
    let reply = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    (reply, received.try_iter().collect())
}

#[test]
fn feedback_is_sent_once_and_a_lost_receipt_is_delivery_uncertain() {
    let cases =
        [(Some(json!({"idReadable": "PROJ-1"})), true), (Some(json!({})), false), (None, false)];
    for (receipt, delivered) in cases {
        let (reply, received) = submit(receipt);
        if delivered {
            assert_eq!(reply["status"], "success", "{reply}");
            assert_eq!(reply["result"]["issueId"], "PROJ-1", "{reply}");
        } else {
            assert_failure(&reply, "feedback_delivery_uncertain", "transport");
        }
        assert_eq!(received.len(), 3, "{reply}");
        let posts: Vec<_> = received.iter().filter(|sent| sent.line.starts_with("POST ")).collect();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].line.contains(&format!("/{FEEDBACK_FORM_UUID}/submit?")));
        assert!(posts[0].body.contains(SUMMARY));
    }
}

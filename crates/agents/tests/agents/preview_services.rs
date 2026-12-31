use agents::microvm::preview_services::{
    PreviewServiceBoard, PreviewServiceLine, PreviewServicesProgress,
};

fn shown(board: &mut PreviewServiceBoard, frame: serde_json::Value) -> String {
    let lines = board.apply(frame.to_string().as_bytes()).expect("frame");
    lines
        .into_iter()
        .map(|line| match line {
            PreviewServiceLine::Status(line) => line,
            PreviewServiceLine::Output(bytes) => String::from_utf8(bytes).expect("text"),
        })
        .collect()
}

#[test]
fn services_are_ready_only_when_every_one_is_and_a_failed_one_is_named() {
    let names = ["db", "seed"].map(str::to_owned);
    let mut board = PreviewServiceBoard::new(&names);
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "db", "log": "one\ntw"})),
        "[db] one\n[db] tw"
    );
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "seed", "log": "x\n"})),
        "\n[seed] x\n"
    );
    shown(&mut board, serde_json::json!({"service": "seed", "state": "completed"}));
    assert_eq!(board.progress(), PreviewServicesProgress::Waiting);
    assert_eq!(
        shown(&mut board, serde_json::json!({"service": "db", "state": "ready", "seconds": 2.0})),
        "gitvane: service db is ready after 2.0 s\n"
    );
    assert_eq!(board.progress(), PreviewServicesProgress::Ready);
    assert_eq!(
        shown(
            &mut board,
            serde_json::json!({"service": "db", "state": "failed", "code": 137, "memory": true})
        ),
        "gitvane: service db failed with exit code 137, it ran out of memory\n"
    );
    assert_eq!(board.progress(), PreviewServicesProgress::Failed("db".to_owned()));
    assert!(board.apply(br#"{"service":"other","state":"ready"}"#).is_err());
    assert!(board.apply(b"not json").is_err());
}

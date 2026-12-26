use shared_types::ai_help::AiHelpAnswerFacts;
use shared_types::explain::StoredExplainAnswer;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::engine::{EXPLAIN_ANSWER_LAST_USE, RecordKey};
use store::{
    EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET, ExplainAnswerKey, forget_explain_answers,
    get_explain_answer, put_explain_answer, record_explain_answer_use,
};

const ENGINE_FILE: &str = "engine.redb";

fn open(directory: &tempfile::TempDir) -> Engine {
    Engine::open(&directory.path().join(ENGINE_FILE), DEFAULT_COMMIT_LIMITS).expect("open engine")
}

fn answer(set_at_ms: i64) -> StoredExplainAnswer {
    StoredExplainAnswer {
        spans: Vec::new(),
        model: "model-a".to_owned(),
        language: "en".to_owned(),
        set_at_ms,
        facts: AiHelpAnswerFacts::default(),
    }
}

fn key(scope: &str) -> ExplainAnswerKey {
    ExplainAnswerKey {
        repository_id: "repo".to_owned(),
        service: "service".to_owned(),
        account: "account".to_owned(),
        scope: scope.to_owned(),
        model: "model-a".to_owned(),
        language: "en".to_owned(),
        prompt: "prompt".to_owned(),
    }
}

fn has(engine: &Engine, scope_key: &str) -> bool {
    get_explain_answer(engine, &key(scope_key)).unwrap().is_some()
}

#[test]
fn a_repository_settles_at_the_budget_and_a_refreshed_entry_survives() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let population = EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET;
    assert!(population >= 2);

    for index in 0..population {
        let scope_key = format!("commit:{index}");
        put_explain_answer(&engine, &key(&scope_key), &answer(index as i64), index as i64).unwrap();
    }
    for index in 0..population {
        assert!(has(&engine, &format!("commit:{index}")));
    }

    put_explain_answer(
        &engine,
        &key("commit:0"),
        &answer(population as i64 + 100),
        population as i64 + 100,
    )
    .unwrap();
    assert!(has(&engine, "commit:0"));

    put_explain_answer(
        &engine,
        &key("commit:overflow"),
        &answer(population as i64 + 200),
        population as i64 + 200,
    )
    .unwrap();

    assert!(has(&engine, "commit:0"), "the just-refreshed entry must not be lost");
    assert!(!has(&engine, "commit:1"), "the true oldest entry must be evicted");
    assert!(has(&engine, "commit:overflow"), "the newly written entry must be present");
    let still_present =
        (2..population).filter(|index| has(&engine, &format!("commit:{index}"))).count();
    assert_eq!(still_present, population - 2);
}

#[test]
fn a_read_often_entry_survives_eviction_without_being_rewritten() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let population = EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET;
    assert!(population >= 2);

    for index in 0..population {
        let scope_key = format!("commit:{index}");
        put_explain_answer(&engine, &key(&scope_key), &answer(index as i64), index as i64).unwrap();
    }

    record_explain_answer_use(&engine, &key("commit:0"), population as i64 + 100).unwrap();

    put_explain_answer(
        &engine,
        &key("commit:overflow"),
        &answer(population as i64 + 200),
        population as i64 + 200,
    )
    .unwrap();

    assert!(has(&engine, "commit:0"), "an entry that was only read recently must not be lost");
    assert!(!has(&engine, "commit:1"), "the true least-recently-used entry must be evicted");
    assert!(has(&engine, "commit:overflow"), "the newly written entry must be present");
}

#[test]
fn every_part_of_the_key_separates_answers() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let asked = key("commit:0");
    put_explain_answer(&engine, &asked, &answer(1), 1).unwrap();
    let other = "other".to_owned();
    let others = [
        ExplainAnswerKey { repository_id: other.clone(), ..asked.clone() },
        ExplainAnswerKey { service: other.clone(), ..asked.clone() },
        ExplainAnswerKey { account: other.clone(), ..asked.clone() },
        ExplainAnswerKey { scope: other.clone(), ..asked.clone() },
        ExplainAnswerKey { model: other.clone(), ..asked.clone() },
        ExplainAnswerKey { language: other.clone(), ..asked.clone() },
        ExplainAnswerKey { prompt: other, ..asked.clone() },
    ];
    for key in others {
        assert_eq!(get_explain_answer(&engine, &key).unwrap(), None, "{key:?}");
    }
    assert_eq!(get_explain_answer(&engine, &asked).unwrap(), Some(answer(1)));
}

#[test]
fn forgetting_a_repository_keeps_the_answers_of_the_others() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let other = ExplainAnswerKey { repository_id: "other".to_owned(), ..key("commit:0") };
    put_explain_answer(&engine, &key("commit:0"), &answer(1), 1).unwrap();
    put_explain_answer(&engine, &other, &answer(1), 1).unwrap();
    forget_explain_answers(&engine, |id| Ok(id == "repo")).unwrap();
    assert!(!has(&engine, "commit:0"));
    assert_eq!(get_explain_answer(&engine, &other).unwrap(), Some(answer(1)));
}

#[test]
fn a_use_of_a_missing_answer_records_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    record_explain_answer_use(&engine, &key("commit:gone"), 1).unwrap();
    let uses = engine.snapshot().unwrap().scan_prefix(&EXPLAIN_ANSWER_LAST_USE, &RecordKey::new());
    assert!(uses.unwrap().is_empty());

    put_explain_answer(&engine, &key("commit:0"), &answer(1), 1).unwrap();
    record_explain_answer_use(&engine, &key("commit:0"), 2).unwrap();
    let uses = engine.snapshot().unwrap().scan_prefix(&EXPLAIN_ANSWER_LAST_USE, &RecordKey::new());
    assert_eq!(uses.unwrap().len(), 1);
}

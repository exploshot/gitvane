use shared_types::explain::StoredExplainAnswer;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET, get_explain_answer, put_explain_answer,
    record_explain_answer_use,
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
    }
}

fn has(engine: &Engine, scope_key: &str) -> bool {
    get_explain_answer(engine, "repo", "service", scope_key, "model-a", "en").unwrap().is_some()
}

#[test]
fn a_repository_settles_at_the_budget_and_a_refreshed_entry_survives() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let population = EXPLAIN_ANSWERS_PER_REPOSITORY_BUDGET;
    assert!(population >= 2);

    for index in 0..population {
        let scope_key = format!("commit:{index}");
        put_explain_answer(
            &engine,
            "repo",
            "service",
            &scope_key,
            &answer(index as i64),
            index as i64,
        )
        .unwrap();
    }
    for index in 0..population {
        assert!(has(&engine, &format!("commit:{index}")));
    }

    put_explain_answer(
        &engine,
        "repo",
        "service",
        "commit:0",
        &answer(population as i64 + 100),
        population as i64 + 100,
    )
    .unwrap();
    assert!(has(&engine, "commit:0"));

    put_explain_answer(
        &engine,
        "repo",
        "service",
        "commit:overflow",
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
        put_explain_answer(
            &engine,
            "repo",
            "service",
            &scope_key,
            &answer(index as i64),
            index as i64,
        )
        .unwrap();
    }

    record_explain_answer_use(
        &engine,
        "repo",
        "service",
        "commit:0",
        "model-a",
        "en",
        population as i64 + 100,
    )
    .unwrap();

    put_explain_answer(
        &engine,
        "repo",
        "service",
        "commit:overflow",
        &answer(population as i64 + 200),
        population as i64 + 200,
    )
    .unwrap();

    assert!(has(&engine, "commit:0"), "an entry that was only read recently must not be lost");
    assert!(!has(&engine, "commit:1"), "the true least-recently-used entry must be evicted");
    assert!(has(&engine, "commit:overflow"), "the newly written entry must be present");
}

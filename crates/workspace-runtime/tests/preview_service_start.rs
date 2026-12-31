use std::collections::BTreeMap;

use serde_json::{Value, json};
use shared_types::preview_services::{
    PreviewDependencyCondition, PreviewPlanDependency, PreviewPlanHealthcheck, PreviewPlanMount,
    PreviewPlanPort, PreviewPlanService, PreviewPlanSource, PreviewPlanValue, PreviewServiceLimits,
};
use workspace_runtime::preview_images::PreviewImagePlan;
use workspace_runtime::preview_service_start::{guest_service_plan, preview_state_key};

fn value(text: &str) -> PreviewPlanValue {
    PreviewPlanValue::new(text.to_owned())
}

fn database() -> PreviewPlanService {
    PreviewPlanService {
        name: "db".to_owned(),
        aliases: vec!["database".to_owned()],
        image: "postgres:16".to_owned(),
        build: None,
        entrypoint: None,
        command: None,
        environment: vec![("POSTGRES_DB".to_owned(), value("app"))],
        open: Vec::new(),
        working_directory: None,
        user: None,
        depends_on: vec![PreviewPlanDependency {
            service: "unsupported".to_owned(),
            condition: PreviewDependencyCondition::Healthy,
        }],
        healthcheck: Some(PreviewPlanHealthcheck {
            test: vec![value("CMD-SHELL"), value("pg_isready")],
            interval_millis: Some(1500),
            timeout_millis: None,
            start_period_millis: None,
            retries: None,
        }),
        ports: Vec::<PreviewPlanPort>::new(),
        mounts: vec![PreviewPlanMount {
            source: PreviewPlanSource::Repository("seed".to_owned()),
            target: "/seed".to_owned(),
            read_only: true,
        }],
        networks: Vec::new(),
        memory_bytes: None,
    }
}

#[test]
fn the_image_fills_what_the_compose_file_leaves_open() {
    let image = json!({"config": {
        "Entrypoint": ["docker-entrypoint.sh"],
        "Cmd": ["postgres"],
        "Env": ["PGDATA=/var/lib/postgresql/data", "POSTGRES_DB=image"],
        "ExposedPorts": {"5432/tcp": {}},
    }});
    let service = database();
    let plan = guest_service_plan(&[(&service, image)], (2, false), &[]).expect("plan");
    let plan: Value = serde_json::from_slice(&plan).expect("JSON");
    let planned = &plan["services"][0];
    assert_eq!(planned["arguments"], json!(["docker-entrypoint.sh", "postgres"]));
    assert_eq!(planned["environment"]["POSTGRES_DB"], "app");
    assert_eq!(planned["environment"]["PGDATA"], "/var/lib/postgresql/data");
    assert_eq!(planned["directory"], "/");
    assert_eq!(planned["built"], false);
    assert_eq!(planned["ports"], json!([{"container": 5432, "published": 0}]));
    assert_eq!(planned["health"]["arguments"], json!(["/bin/sh", "-c", "pg_isready"]));
    assert_eq!(planned["health"]["interval"], 2);
    assert_eq!(planned["after"], json!([]));
    assert_eq!(planned["mounts"][0]["kind"], "workspace");
    assert_eq!(planned["mounts"][0]["writable"], false);
}

#[test]
fn only_the_secrets_a_service_holds_are_marked_for_the_guest() {
    let service = database();
    let image = json!({"config": {"Cmd": ["postgres"]}});
    let secrets = [value("app"), value("unused-secret")];
    let plan = guest_service_plan(&[(&service, image)], (2, false), &secrets).expect("plan");
    let plan: Value = serde_json::from_slice(&plan).expect("JSON");
    assert_eq!(plan["secrets"], json!(["app"]));
}

#[test]
fn kept_state_is_reused_only_for_exactly_what_shaped_it() {
    let plan = |revision: &str, files: &str| PreviewImagePlan {
        key: format!("repository/provider/1/{revision}"),
        state_sha256: Some(files.to_owned()),
        proposal_sha256: "a".repeat(64),
        configuration_approved: true,
        images: BTreeMap::new(),
        services: Vec::new(),
        start_script: None,
        secrets: Vec::new(),
    };
    let key = |plan: &PreviewImagePlan, versions: &str, guest: &[u8]| {
        preview_state_key(plan, (versions.to_owned(), &[1_u8; 32]), guest)
    };
    let first = key(&plan("one", "files"), "base", b"plan");
    assert_eq!(first, key(&plan("two", "files"), "base", b"plan"));
    assert_ne!(first, key(&plan("two", "changed-migration"), "base", b"plan"));
    assert_ne!(first, key(&plan("one", "files"), "newer-base", b"plan"));
    assert_ne!(first, key(&plan("one", "files"), "base", b"other"));
    let unlisted = PreviewImagePlan { state_sha256: None, ..plan("one", "files") };
    assert_eq!(key(&unlisted, "base", b"plan"), None);
}

#[test]
fn the_preview_machine_grows_with_the_memory_of_the_computer() {
    let shares = [8, 16, 32].map(|gigabytes| {
        let limits = PreviewServiceLimits::for_host_memory(Some(gigabytes * 1_000_000_000));
        (limits.vm_memory_bytes >> 30, limits.services_memory_bytes >> 30)
    });
    assert_eq!(shares, [(4, 3), (6, 4), (8, 6)]);
}

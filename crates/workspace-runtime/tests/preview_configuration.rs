use git_engine::RevisionBlobSource;
use git_fixtures::repository as fixture;
use git_fixtures::{commit_files, signature};
use git2::Repository;
use shared_errors::Error;
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewConfigurationSource, PreviewExportOutcome, PreviewProposal,
    PreviewRejection, PreviewUnavailable,
};
use shared_types::preview_recipe::PreviewRecipeSource;
use shared_types::preview_services::{
    MAX_PREVIEW_PUBLISHED_PORTS, PreviewPlanBuild, PreviewServicePlan, PreviewServiceRefusal,
};
use shared_types::repository_configuration::ResolutionContext;
use std::path::Path;
use workspace_runtime::preview_build::{
    ContextBudget, build_tunnel_hosts, copy_build_context, dockerfile_bases, dockerfile_hosts,
};
use workspace_runtime::preview_configuration::{
    parse_preview_yaml, preview_configuration, write_preview_configuration,
};
use workspace_runtime::preview_guest_layers::required_layers;
use workspace_runtime::preview_routes::RouteIndex;
use workspace_runtime::preview_service_start::guest_service_plan;
use workspace_runtime::preview_services::ServiceInputs;
use workspace_runtime::preview_services::service_plan;
use workspace_runtime::preview_setup::PreviewSetupChoices;
use workspace_runtime::preview_state::preview_state_inputs;

const GUEST_COMMANDS: &str = include_str!("../../../nix/guest-commands.json");
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn commit(repository: &Repository, files: &[(&str, &str)]) -> String {
    commit_files(repository, files, &signature("Preview Fixture", "preview@example.test"))
}

fn source(path: &Path, revision: &str) -> PreviewConfigurationOutcome {
    preview_configuration(
        path.to_str().unwrap(),
        revision,
        &ResolutionContext::default(),
        &|_| Some(IMAGE.to_owned()),
        false,
        None,
        &PreviewSetupChoices::default(),
    )
}

fn yaml(project_root: &str) -> String {
    format!(
        "schema_version: 1\nlayers:\n  - scope:\n      kind: repository\n    proposal:\n      schema_version: 1\n      project_root: {project_root}\n      toolchain: node\n      install:\n        executable: npm\n        args: [ci]\n      start:\n        executable: npm\n        args: [run, dev]\n      readiness:\n        port: 5173\n        route: /\n      capabilities:\n        browser: true\n        screenshots: true\n        interaction: true\n      requirements: []\n"
    )
}

#[test]
fn shared_export_reports_a_missing_repository_as_unavailable() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("package.json", "{\"scripts\":{\"dev\":\"vite\"}}")]);
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("expected a detected draft");
    };
    let missing = directory.path().join("missing");
    let outcome = write_preview_configuration(missing.to_str().expect("path"), &draft.proposal);
    assert_eq!(outcome, PreviewExportOutcome::Unavailable(PreviewUnavailable::Repository));
}

#[test]
fn detects_each_supported_project_family_at_the_exact_revision() {
    let cases = [
        ("package.json", "{\"scripts\":{\"dev\":\"vite\"}}", "node"),
        ("manage.py", "from django.core.management import execute_from_command_line", "python"),
        ("pyproject.toml", "[project]\nname = 'web'\ndependencies = ['uvicorn']\n", "python"),
    ];
    let shipped: Vec<serde_json::Value> = serde_json::from_str(GUEST_COMMANDS).unwrap();
    let mut detected = 0;
    let mut checked = 0;
    for (marker, contents, toolchain) in cases {
        let (directory, repository) = fixture();
        let revision = commit(&repository, &[(marker, contents), ("main.py", "app = None")]);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("expected a detected draft for {marker}");
        };
        assert_eq!(draft.source, PreviewConfigurationSource::Detected);
        assert_eq!(draft.proposal.toolchain, toolchain);
        assert_eq!(draft.proposal.image, IMAGE);
        let layers = required_layers(&draft.proposal).unwrap();
        for command in [&draft.proposal.install, &draft.proposal.start] {
            let path = format!("/bin/{}", command.executable);
            assert!(
                shipped.iter().any(|entry| entry["path"] == path.as_str()
                    && layers.iter().any(|layer| entry["layer"] == *layer)),
                "{marker} proposes {path} outside {layers:?}"
            );
            checked += 1;
        }
        detected += 1;
    }
    assert_eq!(checked, detected * 2);
}

#[test]
fn detection_prefers_the_project_a_pull_request_changes() {
    let (directory, repository) = fixture();
    let manifest = "{\"scripts\":{\"dev\":\"vite\"}}";
    let projects = [
        ("a/package.json", manifest),
        ("web/package.json", manifest),
        ("web/docs/site/package.json", manifest),
    ];
    let base = commit(&repository, &projects);
    let head = commit(
        &repository,
        &[("web/src/a.js", "ok"), ("web/src/b.js", "ok"), ("web/docs/site/README.md", "ok")],
    );
    let detected = |compared| {
        let outcome = preview_configuration(
            directory.path().to_str().unwrap(),
            &head,
            &ResolutionContext::default(),
            &|_| Some(IMAGE.to_owned()),
            true,
            compared,
            &PreviewSetupChoices::default(),
        );
        let PreviewConfigurationOutcome::Draft(draft) = outcome else {
            panic!("expected a detected draft");
        };
        draft.proposal.project_root
    };
    assert_eq!(detected(Some([base.as_str(), head.as_str()])), "web");
    assert_eq!(detected(None), "a");
}

#[test]
fn an_uncommitted_file_in_the_checkout_never_supplies_the_commands() {
    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("package.json", "{\"scripts\":{\"dev\":\"vite\"}}")]);
    let file = directory.path().join(".gitvane/preview.yaml");
    std::fs::create_dir_all(directory.path().join(".gitvane")).expect("directory");
    std::fs::write(file, yaml(".")).expect("uncommitted file");
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("expected a draft");
    };
    assert_eq!(draft.source, PreviewConfigurationSource::Detected);
}

#[test]
fn checked_in_yaml_from_head_replaces_base_revision() {
    let (directory, repository) = fixture();
    let base = commit(&repository, &[(".gitvane/preview.yaml", &yaml("."))]);
    let head =
        commit(&repository, &[(".gitvane/preview.yaml", &yaml("web")), ("web/index.html", "ok")]);
    let PreviewConfigurationOutcome::Draft(base_draft) = source(directory.path(), &base) else {
        panic!("base configuration unavailable");
    };
    let PreviewConfigurationOutcome::Draft(head_draft) = source(directory.path(), &head) else {
        panic!("head configuration unavailable");
    };
    assert_eq!(base_draft.proposal.project_root, ".");
    assert_eq!(head_draft.proposal.project_root, "web");
    assert_ne!(base_draft.proposal.digest().unwrap(), head_draft.proposal.digest().unwrap());
}

#[test]
fn yaml_limits_and_special_features_are_rejected() {
    let base = yaml(".");
    let cases = [
        base.replace("toolchain: node", "toolchain: &tool node"),
        base.replace("project_root: .", "project_root: &root .")
            .replace("toolchain: node", "toolchain: *root"),
        base.replace("schema_version: 1\n", "schema_version: 1\nschema_version: 1\n"),
        base.replace("toolchain: node", "toolchain: !custom node"),
    ];
    for text in cases {
        assert!(
            parse_preview_yaml(&text, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default())
                .is_err()
        );
    }
    let over_limit = format!("{base}{}", "x".repeat(64 * 1024));
    assert!(over_limit.len() > shared_types::preview::MAX_PREVIEW_CONFIG_BYTES);
    assert_eq!(
        parse_preview_yaml(&over_limit, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default()),
        Err(PreviewRejection::ConfigurationTooLarge)
    );
}

#[test]
fn alias_bomb_is_rejected_before_expansion() {
    let mut bomb = yaml(".").replace("requirements: []", "requirements: &a []");
    let base_layer = yaml(".").replace("schema_version: 1\nlayers:\n", "");
    for index in 0..4 {
        let layer = base_layer
            .replace(
                "kind: repository",
                &format!("kind: branch_pattern\n      pattern: feature/{index}"),
            )
            .replace("requirements: []", "requirements: *a");
        bomb.push_str(&layer);
    }
    let context =
        ResolutionContext { branch_name: Some("feature/1".to_owned()), worktree_identity: None };
    assert_eq!(
        parse_preview_yaml(&bomb, &|_| Some(IMAGE.to_owned()), &context),
        Err(PreviewRejection::InvalidConfiguration)
    );
}

#[test]
fn unknown_keys_schema_mismatches_and_outside_paths_are_rejected() {
    let base = yaml(".");
    for (name, text, expected) in [
        ("unknown key", format!("{base}unknown: true\n"), PreviewRejection::InvalidConfiguration),
        (
            "unsupported version",
            base.replace("schema_version: 1", "schema_version: 2"),
            PreviewRejection::UnsupportedVersion,
        ),
        ("outside path", yaml("../outside"), PreviewRejection::InvalidPath),
    ] {
        assert_eq!(
            parse_preview_yaml(&text, &|_| Some(IMAGE.to_owned()), &ResolutionContext::default()),
            Err(expected),
            "{name}"
        );
    }
}

fn routes(files: &[(&str, &str)], changed: &str) -> Vec<(String, bool)> {
    let (directory, repository) = fixture();
    let revision = commit(&repository, files);
    let path = directory.path().to_str().expect("path");
    RouteIndex::read(path, &revision, "web/", &|| Ok(()))
        .expect("routes")
        .showing(changed)
        .routes
        .into_iter()
        .map(|found| (found.route, found.openable))
        .collect()
}

#[test]
fn a_changed_file_leads_to_the_route_files_that_import_it() {
    let next = [
        ("web/package.json", r#"{"dependencies":{"next":"15"}}"#),
        ("web/src/components/Card.tsx", "export const Card = () => null"),
        ("web/src/components/index.ts", "export * from './Card'"),
        ("web/src/app/(shop)/cart/page.tsx", "import { Card } from '@/components'"),
        ("web/src/app/items/[id]/page.tsx", "import { Card } from '../../../components/Card'"),
    ];
    assert_eq!(
        routes(&next, "web/src/components/Card.tsx"),
        [("/cart".to_owned(), true), ("/items/[id]".to_owned(), false)]
    );
    let svelte = [
        ("web/package.json", r#"{"devDependencies":{"@sveltejs/kit":"2"}}"#),
        ("web/src/lib/Card.svelte", "<p>card</p>"),
        (
            "web/src/routes/about/+page.svelte",
            "<script>import Card from '$lib/Card.svelte'</script>",
        ),
    ];
    assert_eq!(routes(&svelte, "web/src/lib/Card.svelte"), [("/about".to_owned(), true)]);
    let nuxt = [
        ("web/package.json", r#"{"dependencies":{"nuxt":"3"}}"#),
        ("web/components/shop/Card.vue", "<template><p/></template>"),
        ("web/pages/index.vue", "<template><shop-card /></template>"),
    ];
    assert_eq!(routes(&nuxt, "web/components/shop/Card.vue"), [("/".to_owned(), true)]);
    assert!(routes(&nuxt, "server/main.rs").is_empty());
    let (directory, repository) = fixture();
    let revision = commit(&repository, &nuxt);
    let path = directory.path().to_str().expect("path");
    let cancelled = || Err(shared_errors::Error::ReviewAnalysisCancelled);
    RouteIndex::read(path, &revision, "web/", &cancelled).expect_err("a cancelled read ends");
}

#[test]
fn registries_named_by_the_repository_wait_for_their_own_approval() {
    let (directory, repository) = fixture();
    let lock = r#"{"packages":{"a":{"resolved":"https://npm.corp.example/a.tgz","funding":{"url":"https://funding.example"}},"b":{"resolved":"https://registry.npmjs.org/b.tgz"},"c":{"resolved":"http://plain.example/c.tgz"},"d":{"resolved":"https://10.0.0.1/d.tgz"}}}"#;
    let npmrc = "; registry=https://ignored.example/\n@corp:registry=https://scoped.example/npm/\n//scoped.example/npm/:_authToken=secret\n@own:registry=https://user:secret@registry.corp.example/\n";
    let revision = commit(
        &repository,
        &[
            ("package.json", "{\"scripts\":{\"dev\":\"vite\"}}"),
            ("package-lock.json", lock),
            (".npmrc", npmrc),
        ],
    );
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("expected a detected draft");
    };
    assert_eq!(
        draft.proposal.unlisted_hosts(),
        ["npm.corp.example", "registry.corp.example", "scoped.example"]
    );
    assert_eq!(draft.layers[0].proposal, draft.proposal);
}

fn detected(files: &[(&str, &str)]) -> PreviewProposal {
    let (directory, repository) = fixture();
    let revision = commit(&repository, files);
    let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
        panic!("expected a detected draft");
    };
    draft.proposal
}

const VITE: &str = "{\"scripts\":{\"dev\":\"vite\"}}";

#[test]
fn a_compose_file_names_the_services_without_their_values() {
    let compose = "x-env: &env\n  TOKEN: hidden-value\nservices:\n  web:\n    build: ./web\n    ports: [\"8080:5173\"]\n    depends_on: [api]\n  api:\n    build: ./api\n    environment: *env\n  db:\n    image: postgres:16\n    healthcheck: {test: [CMD, pg_isready]}\n    volumes: [\"data:/var/lib/data\"]\n";
    let proposal = detected(&[
        ("compose.yaml", compose),
        ("web/package.json", VITE),
        ("api/package.json", VITE),
    ]);
    assert_eq!(proposal.project_root, "web");
    let recipe = proposal.recipe.expect("recipe");
    assert_eq!(recipe.source, PreviewRecipeSource::Compose);
    assert_eq!(recipe.services.len(), 3);
    let frontends: Vec<_> =
        recipe.services.iter().filter(|service| service.frontend).map(|s| &s.name).collect();
    assert_eq!(frontends, ["web"]);
    assert_eq!(recipe.services[0].environment, ["TOKEN"]);
    assert!(!serde_json::to_string(&recipe).expect("json").contains("hidden-value"));
}

#[test]
fn a_devcontainer_with_comments_and_a_flake_are_read() {
    let devcontainer = "{\n // tools\n \"image\": \"node:22\",\n \"forwardPorts\": [5173],\n \"postCreateCommand\": \"npm install --no-audit\",\n}\n";
    let proposal =
        detected(&[(".devcontainer/devcontainer.json", devcontainer), ("package.json", VITE)]);
    assert_eq!(proposal.install.line(), "npm install --no-audit");
    let recipe = proposal.recipe.expect("recipe");
    assert_eq!(recipe.source, PreviewRecipeSource::DevContainer);
    assert_eq!(recipe.services[0].ports, [5173]);

    let flake = "{ outputs = { self }: { devShells = forAll ({ pkgs, ... }: { default = pkgs.mkShell { a = 1; }; }); apps.x86_64-linux.web = { type = \"app\"; }; }; }";
    let recipe = detected(&[("flake.nix", flake), ("package.json", VITE)]).recipe.expect("flake");
    assert_eq!(recipe.entries, ["apps.web", "devShells.default"]);
}

#[test]
fn an_unreadable_compose_file_is_named_and_detection_still_applies() {
    let proposal = detected(&[
        ("compose.yaml", "services:\n  web:\n    build: ../outside\n"),
        ("package.json", VITE),
    ]);
    let recipe = proposal.recipe.expect("recipe");
    assert_eq!(recipe.source, PreviewRecipeSource::ProjectFiles);
    assert_eq!(recipe.unreadable, ["compose.yaml"]);
}

#[test]
fn a_rust_file_proposes_only_what_the_image_ships() {
    let rust = |arguments: &str| {
        let text = yaml(".")
            .replace("toolchain: node", "toolchain: rust")
            .replace("executable: npm", "executable: cargo")
            .replace("args: [ci]", "args: [fetch]")
            .replace("args: [run, dev]", arguments);
        let (directory, repository) = fixture();
        let revision = commit(&repository, &[(".gitvane/preview.yaml", &text)]);
        let PreviewConfigurationOutcome::Draft(draft) = source(directory.path(), &revision) else {
            panic!("expected a file draft");
        };
        required_layers(&draft.proposal)
    };
    let layers = rust("args: [run]").expect("shipped");
    assert!(layers.contains(&"rust-toolchain"));
    assert!(matches!(
        rust("args: [leptos, serve]"),
        Err(Error::PreviewGuestBinaryMissing { executable }) if executable == "cargo-leptos"
    ));
}

#[test]
fn a_setup_command_the_image_cannot_run_keeps_the_detected_install() {
    let devcontainer = "{\"image\": \"node:22\", \"postCreateCommand\": \"pnpm install\"}";
    let proposal =
        detected(&[(".devcontainer/devcontainer.json", devcontainer), ("package.json", VITE)]);
    assert_eq!(proposal.install.line(), "npm install");
}

fn planned(compose: &str, extra: &[(&str, &str)]) -> PreviewServicePlan {
    let (directory, repository) = fixture();
    let mut files = vec![("compose.yaml", compose)];
    files.extend_from_slice(extra);
    let revision = commit(&repository, &files);
    let source = RevisionBlobSource::open(directory.path().to_str().unwrap()).expect("source");
    let reader = source.revision(&revision).expect("revision");
    service_plan(&reader, ".", compose, (&ServiceInputs::default(), false))
        .expect("read")
        .expect("plan")
        .plan
}

#[test]
fn a_service_plan_orders_services_and_takes_values_from_the_revision() {
    let compose = "services:\n  api:\n    image: api:${TAG:-1}\n    command: serve --password ${PASSWORD}\n    env_file: api.env\n    depends_on: {db: {condition: service_healthy}}\n  db:\n    image: postgres:16\n    mem_limit: 512m\n    healthcheck: {test: pg_isready, interval: 1m30s}\n    volumes: [\"data:/var/lib/data\", \"./seed:/seed:ro\"]\nvolumes:\n  data:\n";
    let plan = planned(compose, &[(".env", "PASSWORD=hidden-value\n"), ("api.env", "KEY=other\n")]);
    assert!(plan.refused.is_empty(), "{:?}", plan.refused);
    let names: Vec<_> = plan.services.iter().map(|service| service.name.as_str()).collect();
    assert_eq!(names, ["db", "api"]);
    let api = &plan.services[1];
    assert_eq!(api.image, "api:1");
    let command = api.command.as_ref().expect("command");
    assert_eq!(command[2].expose(), "hidden-value");
    assert_eq!(api.environment[0].1.expose(), "other");
    let check = plan.services[0].healthcheck.as_ref().expect("healthcheck");
    assert_eq!(check.interval_millis, Some(90_000));
    let shown = format!("{plan:?}");
    assert!(!shown.contains("hidden-value") && !shown.contains("other"));
}

#[test]
fn a_service_plan_refuses_what_the_preview_cannot_run() {
    let cases = [
        ("privileged: true", PreviewServiceRefusal::Privileged),
        ("network_mode: host", PreviewServiceRefusal::HostNamespace),
        ("pid: host", PreviewServiceRefusal::HostNamespace),
        ("devices: [\"/dev/kvm\"]", PreviewServiceRefusal::Devices),
        (
            "volumes: [\"/var/run/docker.sock:/var/run/docker.sock\"]",
            PreviewServiceRefusal::ContainerSocket,
        ),
        ("volumes: [\"../outside:/data\"]", PreviewServiceRefusal::OutsideRepository),
        ("env_file: ../secrets.env", PreviewServiceRefusal::OutsideRepository),
        ("platform: windows/amd64", PreviewServiceRefusal::Platform),
        ("deploy: {replicas: 3}", PreviewServiceRefusal::Swarm),
        ("extends: {service: base}", PreviewServiceRefusal::Extends),
        ("build: .", PreviewServiceRefusal::MissingDockerfile("Dockerfile".to_owned())),
        ("profiles: [debug]", PreviewServiceRefusal::Profile),
        ("mem_limit: 64g", PreviewServiceRefusal::OverLimit),
        ("depends_on: [absent]", PreviewServiceRefusal::DependencyUnavailable),
        ("depends_on: [service]", PreviewServiceRefusal::DependencyCycle),
        ("user: ${NOBODY}", PreviewServiceRefusal::MissingVariable("NOBODY".to_owned())),
        ("cap_add: [SYS_ADMIN]", PreviewServiceRefusal::UnsupportedSetting("cap_add".to_owned())),
    ];
    let mut refused = 0;
    for (setting, expected) in cases {
        let compose = format!("services:\n  service:\n    image: redis:7\n    {setting}\n");
        let plan = planned(&compose, &[]);
        assert!(plan.services.is_empty(), "{setting}");
        assert_eq!(plan.refused, [("service".to_owned(), vec![expected])], "{setting}");
        refused += 1;
    }
    assert_eq!(refused, 17);
}

#[test]
fn values_from_the_revision_cannot_grow_without_bound_or_name_a_strange_image() {
    let large = format!("BIG={}\nIMAGE=user:secret@host/db\n", "a".repeat(4096));
    let cases = [
        (format!("image: redis:7\n    command: \"{}\"", "$BIG".repeat(64)), "Unreadable"),
        ("image: $IMAGE".to_owned(), "UnsupportedSetting(\"image\")"),
        ("image: redis:7\n    working_dir: app/../..".to_owned(), "Unreadable"),
        ("image: redis:7\n    container_name: -db".to_owned(), "Unreadable"),
        ("image: redis:7\n    healthcheck: {test: ok, retries: many}".to_owned(), "Unreadable"),
        (
            "image: redis:7\n    volumes: [{type: volume, source: a/../b, target: /data}]"
                .to_owned(),
            "Unreadable",
        ),
    ];
    for (setting, expected) in cases {
        let compose = format!("services:\n  service:\n    {setting}\n");
        let plan = planned(&compose, &[(".env", large.as_str())]);
        assert!(plan.services.is_empty(), "{expected}");
        assert_eq!(format!("{:?}", plan.refused[0].1), format!("[{expected}]"));
    }
}

#[test]
fn a_proposal_names_why_a_service_cannot_start() {
    let compose = "services:\n  db:\n    image: postgres:16\n  agent:\n    image: agent:1\n    privileged: true\n";
    let recipe =
        detected(&[("compose.yaml", compose), ("package.json", VITE)]).recipe.expect("recipe");
    assert_eq!(recipe.services[0].refusals, [PreviewServiceRefusal::Privileged]);
    assert_eq!(recipe.services[1].name, "db");
    assert!(recipe.services[1].refusals.is_empty());
    let lines = recipe.summary().join("\n");
    assert!(lines.contains("cannot start: privileged containers are not allowed"));
    assert!(lines.contains("can start"));
}

#[test]
fn kept_state_follows_the_files_that_shape_it_and_not_the_revision() {
    let (directory, repository) = fixture();
    let inputs = |files: &[(&str, &str)]| {
        let revision = commit(&repository, files);
        let source =
            RevisionBlobSource::open(directory.path().to_str().expect("path")).expect("source");
        let reader = source.revision(&revision).expect("revision");
        preview_state_inputs(&reader, "scope", &[]).expect("inputs").expect("listed")
    };
    let first = inputs(&[("api/src/main.py", "one"), ("api/migrations/1_users.py", "users")]);
    assert_eq!(first, inputs(&[("api/src/main.py", "two")]));
    let migrated = inputs(&[("api/migrations/2_groups.py", "groups")]);
    assert_ne!(first, migrated);
    let seeded = inputs(&[("db/seed.sql", "insert")]);
    assert_ne!(migrated, seeded);
}

#[test]
fn a_dockerfile_names_the_images_it_builds_on() {
    let text = "# syntax=docker/dockerfile:1\nARG RUST=1.97.0\nFROM rust:${RUST}-slim AS builder\n\
                RUN <<END\nFROM nowhere\nEND\nRUN --mount=type=cache,target=/cache \\\n  make\n\
                FROM scratch AS empty\nFROM debian:bookworm-slim\nCOPY --from=builder /a /a\n\
                COPY --from=busybox:1 /bin /bin\n";
    let bases = dockerfile_bases(text, &Default::default()).expect("bases");
    assert_eq!(bases, ["rust:1.97.0-slim", "debian:bookworm-slim", "busybox:1"]);
    let given = [("RUST".to_owned(), "1.90".to_owned())].into();
    assert_eq!(dockerfile_bases(text, &given).expect("bases")[0], "rust:1.90-slim");
    assert_eq!(
        dockerfile_bases(
            "FROM alpine\nRUN --mount=type=secret,id=token true\n",
            &Default::default()
        ),
        Err(PreviewServiceRefusal::BuildSecret)
    );
    assert_eq!(
        dockerfile_bases("FROM ${UNSET}\n", &Default::default()),
        Err(PreviewServiceRefusal::UnresolvedBaseImage("${UNSET}".to_owned()))
    );
}

#[test]
fn a_build_context_is_copied_and_keyed_by_its_content() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::create_dir_all(workspace.path().join("api/src")).expect("context");
    std::fs::write(workspace.path().join("api/src/main.py"), "one").expect("source");
    std::os::unix::fs::symlink("/etc/hosts", workspace.path().join("api/link")).expect("link");
    let target = tempfile::tempdir().expect("target");
    let copy = |context: &str, target: Option<&Path>| {
        copy_build_context(workspace.path(), context, target, &mut ContextBudget::default())
    };
    let first = copy("api", Some(target.path())).expect("copy");
    assert!(target.path().join("link").symlink_metadata().expect("link").is_symlink());
    assert_eq!(std::fs::read(target.path().join("src/main.py")).expect("copied"), b"one");
    assert_eq!(copy("api", None).expect("digest"), first);
    std::fs::write(workspace.path().join("api/src/main.py"), "two").expect("change");
    assert_ne!(copy("api", None).expect("digest"), first);
    assert!(copy("..", None).is_err());
}

#[test]
fn all_build_contexts_share_one_limit() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(workspace.path().join("main.py"), "four").expect("source");
    let copies = |bytes, entries| {
        let mut budget = ContextBudget { bytes, entries };
        [(); 2].map(|()| copy_build_context(workspace.path(), ".", None, &mut budget).is_ok())
    };
    assert_eq!(copies(8, 2), [true, true]);
    assert_eq!(copies(7, 2), [true, false]);
    assert_eq!(copies(8, 1), [true, false]);
}

#[test]
fn a_build_gets_no_tunnel_to_a_package_registry() {
    let workspace = tempfile::tempdir().expect("workspace");
    let text = "FROM scratch\nRUN curl https://registry.yarnpkg.com/x https://dl.example.org/y\n";
    std::fs::write(workspace.path().join("Dockerfile"), text).expect("Dockerfile");
    let build = PreviewPlanBuild {
        context: ".".to_owned(),
        dockerfile: "Dockerfile".to_owned(),
        args: Vec::new(),
        target: None,
        bases: Vec::new(),
    };
    let approved = ["registry.yarnpkg.com", "dl.example.org"].map(str::to_owned);
    let tunnels = build_tunnel_hosts(workspace.path(), &[&build], &approved).expect("hosts");
    assert_eq!(tunnels, ["dl.example.org"]);
}

#[test]
fn a_changed_build_step_needs_a_new_approval() {
    let compose = "services:\n  api:\n    build: ./api\n";
    let proposal = |step: &str| {
        let dockerfile = format!("FROM scratch\nRUN {step}\n");
        detected(&[
            ("compose.yaml", compose),
            ("package.json", VITE),
            ("api/Dockerfile", &dockerfile),
        ])
    };
    let first = proposal("make");
    let files = &first.recipe.as_ref().expect("recipe").files;
    assert!(files.iter().any(|file| file.path == "api/Dockerfile"));
    assert_eq!(first.digest().expect("digest"), proposal("make").digest().expect("digest"));
    assert_ne!(first.digest().expect("digest"), proposal("make all").digest().expect("digest"));
}

#[test]
fn a_plan_publishes_a_bounded_number_of_ports() {
    let refused = |count: usize| {
        let ports: Vec<_> = (0..count).map(|index| format!("\"{0}:{0}\"", 9000 + index)).collect();
        let image = "services:\n  service:\n    image: redis:7\n";
        let plan = planned(&format!("{image}    ports: [{}]\n", ports.join(", ")), &[]);
        plan.refused.into_iter().flat_map(|(_, refusals)| refusals).collect::<Vec<_>>()
    };
    assert!(refused(MAX_PREVIEW_PUBLISHED_PORTS).is_empty());
    assert_eq!(refused(MAX_PREVIEW_PUBLISHED_PORTS + 1), [PreviewServiceRefusal::OverLimit]);
}

#[test]
fn a_dockerfile_names_the_hosts_its_steps_fetch_from() {
    let hosts = dockerfile_hosts(
        "FROM https://base.example.com/image\nRUN apt-get update && \\\n  curl -L https://github.com/a/b/releases/x.tgz;\nADD https://dl.example.org:8443/x /x\nADD https://files.example.org/y /y\nRUN wget https://10.0.0.1/z https://$HOST/z\n",
    );
    assert_eq!(
        hosts.mirrors.iter().map(String::as_str).collect::<Vec<_>>(),
        ["deb.debian.org", "security.debian.org"]
    );
    assert_eq!(
        hosts.downloads.iter().map(String::as_str).collect::<Vec<_>>(),
        [
            "files.example.org",
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com"
        ]
    );
}

#[test]
fn a_start_script_is_part_of_the_recipe_and_leaves_missing_values_open() {
    let compose = "services:\n  web:\n    build: .\n  db:\n    image: postgres:16\n    environment:\n      URL: pg://app:${DB_PASSWORD}@db\n      TOKEN:\n";
    let script = "docker compose -f compose.yaml up -d --wait db\n";
    let proposal = detected(&[
        ("compose.yaml", compose),
        ("scripts/local-up.sh", script),
        ("package.json", VITE),
    ]);
    let recipe = proposal.recipe.expect("recipe");
    assert_eq!(recipe.start_script.as_deref(), Some("scripts/local-up.sh"));
    assert!(recipe.files.iter().any(|file| file.path == "scripts/local-up.sh"));
    let database = recipe.services.iter().find(|service| service.name == "db").expect("db");
    assert!(database.refusals.is_empty(), "{:?}", database.refusals);

    let (directory, repository) = fixture();
    let revision = commit(&repository, &[("compose.yaml", compose)]);
    let source = RevisionBlobSource::open(directory.path().to_str().unwrap()).expect("source");
    let reader = source.revision(&revision).expect("revision");
    let inputs = (&ServiceInputs::default(), true);
    let plan = service_plan(&reader, ".", compose, inputs).expect("read").expect("plan").plan;
    let database = plan.services.iter().find(|service| service.name == "db").expect("db");
    assert!(database.environment.is_empty());
    let planned = guest_service_plan(
        &[(
            database,
            serde_json::json!({"config": {
                "Cmd": ["postgres"]
            }}),
        )],
        (2, true),
        &[],
    )
    .expect("guest plan");
    let planned: serde_json::Value = serde_json::from_slice(&planned).expect("JSON");
    assert_eq!(planned["onRequest"], true);
    assert_eq!(
        planned["services"][0]["open"],
        serde_json::json!({
            "TOKEN": [{"name": "TOKEN", "secret": false}],
            "URL": ["pg://app:", {"name": "DB_PASSWORD", "secret": true}, "@db"],
        })
    );
}

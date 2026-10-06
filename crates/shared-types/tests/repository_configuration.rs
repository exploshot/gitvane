use shared_errors::RepositoryConfigurationRejection as Rejection;
use shared_types::agent_tooling::McpServerActivation;
use shared_types::repository_configuration::{
    ConfigurationRule, ConfigurationScope, EffectiveConfiguration, MAX_BRANCH_PATTERN_BYTES,
    MAX_CONFIGURATION_LAYERS, MAX_IDENTIFIER_BYTES, MAX_REVISION_BYTES, McpDecision, McpPolicy,
    McpPolicyEntry, McpSecretReference, McpServerDefinition, McpServerTransport,
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION, RepositoryConfiguration, ResolutionContext,
    SkillReference, branch_pattern_matches, open_repository_directory, resolve_configuration,
};

#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const SERVER: &str = "filesystem";
const TOOL: &str = "read.file";
const WORKTREE_IDENTITY: &str = "directory:16777232:9876543";
const OTHER_WORKTREE_IDENTITY: &str = "directory:16777232:1234567";
const IDENTIFIER_REJECTION_FLOOR: usize = 7;
const BRANCH_PATTERN_REJECTION_FLOOR: usize = 12;
const BRANCH_PATTERN_ACCEPTANCE_FLOOR: usize = 5;
const MCP_REJECTION_FLOOR: usize = 4;
const MATCH_CASE_FLOOR: usize = 8;
const REPOSITORY_IDENTITY: &str = "repository-1";
const ACTIVATION_UPDATED_AT_MS: i64 = 1;
const RAW_SECRET_ARGUMENT_CASE_FLOOR: usize = 8;
const LITERAL_ARGUMENT_CASE_FLOOR: usize = 2;
const SPLIT_CREDENTIAL_CASE_FLOOR: usize = 3;
const MULTI_CASE_FLOOR: usize = 3;
const NEW_WIRE_TYPE_FLOOR: usize = 3;
const EXECUTABLE_MODE: u32 = 0o700;
const NON_EXECUTABLE_MODE: u32 = 0o600;

#[cfg(unix)]
fn write_executable(path: &std::path::Path, content: &str) {
    std::fs::write(path, content).expect("write executable fixture");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("mark executable fixture");
}

fn stdio_server() -> McpServerDefinition {
    McpServerDefinition {
        id: SERVER.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: "tools/server".to_owned(),
        args: vec!["--read-only".to_owned()],
        env_refs: vec!["keychain:mcp_token".to_owned().try_into().expect("keychain reference")],
        workdir: Some("tools".to_owned()),
    }
}

fn server_activation(definition_digest: String) -> McpServerActivation {
    McpServerActivation::new(
        REPOSITORY_IDENTITY.to_owned(),
        SERVER.to_owned(),
        definition_digest,
        true,
        ACTIVATION_UPDATED_AT_MS,
    )
    .expect("valid server activation")
}

fn rule(id: &str, value: &str) -> ConfigurationRule {
    ConfigurationRule { id: id.to_owned(), enabled: true, value: value.to_owned() }
}

fn disabled_rule(id: &str) -> ConfigurationRule {
    ConfigurationRule { id: id.to_owned(), enabled: false, value: String::new() }
}

fn skill(id: &str, enabled: bool) -> SkillReference {
    SkillReference { id: id.to_owned(), enabled, revision: None }
}

fn entry(server: &str, tool: &str, decision: McpDecision) -> McpPolicyEntry {
    McpPolicyEntry { server: server.to_owned(), tool: tool.to_owned(), decision }
}

fn policy(entries: Vec<McpPolicyEntry>) -> McpPolicy {
    McpPolicy { default_decision: McpDecision::Deny, entries }
}

fn layer(
    scope: ConfigurationScope,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    entries: Vec<McpPolicyEntry>,
) -> RepositoryConfiguration {
    RepositoryConfiguration::new(scope, rules, skills, policy(entries))
        .unwrap_or_else(|error| panic!("layer rejected: {error}"))
}

fn branch(pattern: &str) -> ConfigurationScope {
    ConfigurationScope::BranchPattern { pattern: pattern.to_owned() }
}

fn worktree(identity: &str) -> ConfigurationScope {
    ConfigurationScope::Worktree { worktree_identity: identity.to_owned() }
}

fn on_branch(name: &str) -> ResolutionContext {
    ResolutionContext { branch_name: Some(name.to_owned()), worktree_identity: None }
}

#[test]
fn a_repository_layer_alone_is_the_effective_configuration() {
    let layers = vec![layer(
        ConfigurationScope::Repository,
        vec![rule("format", "rustfmt")],
        vec![skill("review", true)],
        vec![entry(SERVER, TOOL, McpDecision::Allow)],
    )];
    assert_eq!(layers.len(), 1);

    let effective = resolve_configuration(&layers, &ResolutionContext::default())
        .unwrap_or_else(|error| panic!("resolution rejected: {error}"));

    assert_eq!(effective.schema_version, REPOSITORY_CONFIGURATION_SCHEMA_VERSION);
    assert_eq!(effective.applied_scopes, vec![ConfigurationScope::Repository]);
    assert_eq!(effective.rules, vec![rule("format", "rustfmt")]);
    assert_eq!(effective.skills, vec![skill("review", true)]);
    assert!(effective.permits(SERVER, TOOL));
}

#[test]
fn a_more_specific_scope_replaces_an_inherited_rule_and_may_disable_a_skill() {
    let layers = vec![
        layer(
            ConfigurationScope::Repository,
            vec![rule("format", "rustfmt"), rule("lint", "clippy")],
            vec![skill("review", true), skill("conflict", true)],
            Vec::new(),
        ),
        layer(
            branch("release/*"),
            vec![rule("format", "rustfmt-strict")],
            vec![skill("review", false)],
            Vec::new(),
        ),
        layer(
            worktree(WORKTREE_IDENTITY),
            vec![rule("lint", "clippy-pedantic")],
            Vec::new(),
            Vec::new(),
        ),
    ];
    assert_eq!(layers.len(), 3);

    let context = ResolutionContext {
        branch_name: Some("release/2.0".to_owned()),
        worktree_identity: Some(WORKTREE_IDENTITY.to_owned()),
    };
    let effective = resolve_configuration(&layers, &context)
        .unwrap_or_else(|error| panic!("resolution rejected: {error}"));

    assert_eq!(effective.applied_scopes.len(), 3);
    assert_eq!(
        effective.applied_scopes,
        vec![ConfigurationScope::Repository, branch("release/*"), worktree(WORKTREE_IDENTITY)]
    );
    assert_eq!(effective.rules.len(), 2);
    assert_eq!(
        effective.rules,
        vec![rule("format", "rustfmt-strict"), rule("lint", "clippy-pedantic")]
    );
    assert_eq!(effective.skills, vec![skill("conflict", true), skill("review", false)]);
}

#[test]
fn a_branch_pattern_that_does_not_match_the_context_contributes_nothing() {
    let layers = vec![
        layer(ConfigurationScope::Repository, vec![rule("format", "rustfmt")], Vec::new(), vec![]),
        layer(branch("release/*"), vec![rule("format", "release-only")], Vec::new(), vec![]),
        layer(
            worktree(OTHER_WORKTREE_IDENTITY),
            vec![rule("format", "other-worktree")],
            Vec::new(),
            vec![],
        ),
    ];
    assert_eq!(layers.len(), 3);

    let effective = resolve_configuration(&layers, &on_branch("main"))
        .unwrap_or_else(|error| panic!("resolution rejected: {error}"));

    assert_eq!(effective.applied_scopes, vec![ConfigurationScope::Repository]);
    assert_eq!(effective.rules, vec![rule("format", "rustfmt")]);
}

#[test]
fn the_longer_literal_prefix_wins_between_two_matching_branch_patterns() {
    let broad = layer(branch("release/*"), vec![rule("format", "broad")], Vec::new(), vec![]);
    let narrow = layer(branch("release/2.*"), vec![rule("format", "narrow")], Vec::new(), vec![]);
    let orderings = vec![vec![broad.clone(), narrow.clone()], vec![narrow.clone(), broad.clone()]];
    assert_eq!(orderings.len(), 2);

    for layers in &orderings {
        assert_eq!(layers.len(), 2);
        let effective = resolve_configuration(layers, &on_branch("release/2.0"))
            .unwrap_or_else(|error| panic!("resolution rejected: {error}"));
        assert_eq!(effective.applied_scopes, vec![branch("release/*"), branch("release/2.*")]);
        assert_eq!(effective.rules, vec![rule("format", "narrow")]);
    }
}

#[test]
fn a_disabled_rule_in_a_narrower_scope_replaces_the_inherited_entry() {
    let layers = vec![
        layer(ConfigurationScope::Repository, vec![rule("format", "rustfmt")], Vec::new(), vec![]),
        layer(branch("wip/*"), vec![disabled_rule("format")], Vec::new(), vec![]),
    ];
    assert_eq!(layers.len(), 2);

    let effective = resolve_configuration(&layers, &on_branch("wip/ngg-133"))
        .unwrap_or_else(|error| panic!("resolution rejected: {error}"));

    assert_eq!(effective.rules.len(), 1);
    assert!(!effective.rules[0].enabled);
    assert_eq!(effective.rules[0].value, "");
}

#[test]
fn an_unmentioned_server_and_tool_pair_is_denied_by_default() {
    let layers = vec![layer(ConfigurationScope::Repository, vec![], vec![], vec![])];
    assert_eq!(layers.len(), 1);

    let effective = resolve_configuration(&layers, &ResolutionContext::default())
        .unwrap_or_else(|error| panic!("resolution rejected: {error}"));

    assert_eq!(effective.mcp_policy.default_decision, McpDecision::Deny);
    assert!(effective.mcp_policy.entries.is_empty());
    assert!(!effective.permits(SERVER, TOOL));
    assert!(!effective.permits("unknown", "anything"));
}

#[test]
fn a_deny_at_any_scope_survives_an_allow_in_a_narrower_scope() {
    let cases = vec![
        (
            vec![
                layer(
                    ConfigurationScope::Repository,
                    vec![],
                    vec![],
                    vec![entry(SERVER, TOOL, McpDecision::Deny)],
                ),
                layer(
                    worktree(WORKTREE_IDENTITY),
                    vec![],
                    vec![],
                    vec![entry(SERVER, TOOL, McpDecision::Allow)],
                ),
            ],
            false,
        ),
        (
            vec![
                layer(
                    ConfigurationScope::Repository,
                    vec![],
                    vec![],
                    vec![entry(SERVER, TOOL, McpDecision::Allow)],
                ),
                layer(
                    worktree(WORKTREE_IDENTITY),
                    vec![],
                    vec![],
                    vec![entry(SERVER, TOOL, McpDecision::Deny)],
                ),
            ],
            false,
        ),
        (
            vec![
                layer(ConfigurationScope::Repository, vec![], vec![], vec![]),
                layer(
                    worktree(WORKTREE_IDENTITY),
                    vec![],
                    vec![],
                    vec![entry(SERVER, TOOL, McpDecision::Allow)],
                ),
            ],
            true,
        ),
    ];
    assert_eq!(cases.len(), 3);

    let context = ResolutionContext {
        branch_name: None,
        worktree_identity: Some(WORKTREE_IDENTITY.to_owned()),
    };
    for (layers, expected) in &cases {
        let effective = resolve_configuration(layers, &context)
            .unwrap_or_else(|error| panic!("resolution rejected: {error}"));
        assert_eq!(
            effective.permits(SERVER, TOOL),
            *expected,
            "scopes {:?} resolved the wrong decision",
            effective.applied_scopes
        );
    }
}

#[test]
fn two_layers_sharing_a_scope_are_refused() {
    let layers = vec![
        layer(branch("release/*"), vec![rule("format", "one")], Vec::new(), vec![]),
        layer(branch("release/*"), vec![rule("format", "two")], Vec::new(), vec![]),
    ];
    assert_eq!(layers.len(), 2);

    match resolve_configuration(&layers, &on_branch("release/2.0")) {
        Err(Rejection::DuplicateScope) => {}
        other => panic!("expected DuplicateScope, got {other:?}"),
    }
}

#[test]
fn every_rejected_identifier_is_refused_and_a_valid_one_is_accepted() {
    let long_identifier = "a".repeat(MAX_IDENTIFIER_BYTES + 1);
    let rejected = vec![
        String::new(),
        "-leading".to_owned(),
        ".leading".to_owned(),
        "has space".to_owned(),
        "has/slash".to_owned(),
        "has;semicolon".to_owned(),
        "nonascii-\u{e9}".to_owned(),
        long_identifier,
    ];
    assert!(
        rejected.len() >= IDENTIFIER_REJECTION_FLOOR,
        "{} identifier cases; the floor is {IDENTIFIER_REJECTION_FLOOR}",
        rejected.len()
    );

    let mut refused = 0usize;
    for candidate in &rejected {
        let attempt = RepositoryConfiguration::new(
            ConfigurationScope::Repository,
            vec![rule(candidate, "value")],
            Vec::new(),
            policy(Vec::new()),
        );
        match attempt {
            Err(Rejection::InvalidIdentifier { field }) => {
                assert_eq!(field, "rules.id");
                refused += 1;
            }
            other => panic!("identifier {candidate:?} was not refused: {other:?}"),
        }
    }
    assert_eq!(refused, rejected.len());

    RepositoryConfiguration::new(
        ConfigurationScope::Repository,
        vec![rule("valid.rule_id-1", "value")],
        Vec::new(),
        policy(Vec::new()),
    )
    .unwrap_or_else(|error| panic!("a valid identifier was refused: {error}"));
}

#[test]
fn every_rejected_branch_pattern_is_refused_and_valid_patterns_are_accepted() {
    let long_pattern = "a".repeat(MAX_BRANCH_PATTERN_BYTES + 1);
    let rejected = vec![
        String::new(),
        "/leading".to_owned(),
        "trailing/".to_owned(),
        "-leading".to_owned(),
        "double..dot".to_owned(),
        "double//slash".to_owned(),
        "tilde~1".to_owned(),
        "caret^".to_owned(),
        "colon:name".to_owned(),
        "question?".to_owned(),
        "bracket[x]".to_owned(),
        "back\\slash".to_owned(),
        "has space".to_owned(),
        "*/*/*/*/*".to_owned(),
        long_pattern,
    ];
    assert!(
        rejected.len() >= BRANCH_PATTERN_REJECTION_FLOOR,
        "{} branch pattern cases; the floor is {BRANCH_PATTERN_REJECTION_FLOOR}",
        rejected.len()
    );

    let mut refused = 0usize;
    for candidate in &rejected {
        let attempt = RepositoryConfiguration::new(
            branch(candidate),
            Vec::new(),
            Vec::new(),
            policy(Vec::new()),
        );
        match attempt {
            Err(Rejection::InvalidBranchPattern) => refused += 1,
            other => panic!("branch pattern {candidate:?} was not refused: {other:?}"),
        }
    }
    assert_eq!(refused, rejected.len());

    let accepted = ["main", "feature/*", "release/1.*", "*", "wip/ngg-133-*"];
    assert!(
        accepted.len() >= BRANCH_PATTERN_ACCEPTANCE_FLOOR,
        "{} accepted patterns; the floor is {BRANCH_PATTERN_ACCEPTANCE_FLOOR}",
        accepted.len()
    );
    for pattern in accepted {
        RepositoryConfiguration::new(branch(pattern), Vec::new(), Vec::new(), policy(Vec::new()))
            .unwrap_or_else(|error| panic!("valid pattern {pattern} was refused: {error}"));
    }
}

#[test]
fn branch_pattern_matching_is_anchored_at_both_ends() {
    let cases = [
        ("main", "main", true),
        ("main", "mainline", false),
        ("main", "remote/main", false),
        ("feature/*", "feature/login", true),
        ("feature/*", "feature/", true),
        ("feature/*", "features/login", false),
        ("release/1.*", "release/1.2.3", true),
        ("release/1.*", "release/2.0", false),
        ("*", "anything", true),
        ("wip/*-133", "wip/ngg-133", true),
    ];
    assert!(
        cases.len() >= MATCH_CASE_FLOOR,
        "{} match cases; the floor is {MATCH_CASE_FLOOR}",
        cases.len()
    );
    for (pattern, name, expected) in cases {
        assert_eq!(
            branch_pattern_matches(pattern, name),
            expected,
            "pattern {pattern} against branch {name}"
        );
    }
}

#[test]
fn the_mcp_policy_refuses_wildcards_a_permissive_default_and_repeated_selectors() {
    let cases: Vec<(McpPolicy, Rejection)> = vec![
        (policy(vec![entry("*", TOOL, McpDecision::Allow)]), Rejection::McpWildcardRejected),
        (policy(vec![entry(SERVER, "*", McpDecision::Allow)]), Rejection::McpWildcardRejected),
        (
            McpPolicy {
                default_decision: McpDecision::Allow,
                entries: vec![entry(SERVER, TOOL, McpDecision::Deny)],
            },
            Rejection::McpDefaultMustDeny,
        ),
        (
            policy(vec![
                entry(SERVER, TOOL, McpDecision::Allow),
                entry(SERVER, TOOL, McpDecision::Deny),
            ]),
            Rejection::DuplicateEntry { field: "mcpPolicy.entries" },
        ),
    ];
    assert!(
        cases.len() >= MCP_REJECTION_FLOOR,
        "{} mcp policy cases; the floor is {MCP_REJECTION_FLOOR}",
        cases.len()
    );

    let mut refused = 0usize;
    for (candidate, expected) in cases {
        match RepositoryConfiguration::new(
            ConfigurationScope::Repository,
            Vec::new(),
            Vec::new(),
            candidate,
        ) {
            Err(rejection) => {
                assert_eq!(rejection, expected);
                refused += 1;
            }
            Ok(_) => panic!("an invalid mcp policy was accepted"),
        }
    }
    assert_eq!(refused, MCP_REJECTION_FLOOR);
}

#[test]
fn a_wire_payload_carrying_an_unsupported_schema_version_is_refused() {
    let payload = serde_json::json!({
        "schemaVersion": REPOSITORY_CONFIGURATION_SCHEMA_VERSION + 1,
        "scope": { "kind": "repository" },
        "rules": [],
        "skills": [],
        "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
    });
    let decoded = serde_json::from_value::<RepositoryConfiguration>(payload);
    assert!(decoded.is_err(), "an unsupported schema version was accepted");
}

#[test]
fn a_wire_payload_carrying_a_permissive_default_is_refused_at_deserialization() {
    let payload = serde_json::json!({
        "schemaVersion": REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        "scope": { "kind": "repository" },
        "rules": [],
        "skills": [],
        "mcpPolicy": { "defaultDecision": "allow", "entries": [] },
        "mcpServers": [],
    });
    let decoded = serde_json::from_value::<RepositoryConfiguration>(payload);
    assert!(decoded.is_err(), "a permissive mcp default crossed the wire");
}

#[test]
fn a_skill_revision_is_an_identifier_bounded_to_its_own_limit() {
    let pinned = SkillReference {
        id: "review".to_owned(),
        enabled: true,
        revision: Some("v1.2.3".to_owned()),
    };
    RepositoryConfiguration::new(
        ConfigurationScope::Repository,
        Vec::new(),
        vec![pinned],
        policy(Vec::new()),
    )
    .unwrap_or_else(|error| panic!("a valid revision was refused: {error}"));

    let overlong = SkillReference {
        id: "review".to_owned(),
        enabled: true,
        revision: Some("a".repeat(MAX_REVISION_BYTES + 1)),
    };
    match RepositoryConfiguration::new(
        ConfigurationScope::Repository,
        Vec::new(),
        vec![overlong],
        policy(Vec::new()),
    ) {
        Err(Rejection::ValueTooLarge { field }) => assert_eq!(field, "skills.revision"),
        other => panic!("an overlong revision was not refused: {other:?}"),
    }
}

#[test]
fn v1_repository_configuration_decodes_as_v2_with_its_populated_policy() {
    let payload = serde_json::json!({
        "schemaVersion": 1,
        "scope": { "kind": "repository" },
        "rules": [],
        "skills": [],
        "mcpPolicy": {
            "defaultDecision": "deny",
            "entries": [{ "server": SERVER, "tool": TOOL, "decision": "allow" }]
        }
    });
    let decoded: RepositoryConfiguration =
        serde_json::from_value(payload).expect("valid v1 fixture should decode");
    assert_eq!(decoded.schema_version(), REPOSITORY_CONFIGURATION_SCHEMA_VERSION);
    assert_eq!(decoded.mcp_policy().entries.len(), 1);
    assert!(decoded.mcp_policy().permits(SERVER, TOOL));
    assert!(decoded.mcp_servers().is_empty());
    let encoded = serde_json::to_value(&decoded).expect("v2 encoding");
    assert_eq!(
        encoded["schemaVersion"],
        serde_json::json!(REPOSITORY_CONFIGURATION_SCHEMA_VERSION)
    );
    assert_eq!(encoded["mcpServers"], serde_json::json!([]));
}

#[test]
fn explicit_null_server_lists_are_rejected_in_v1_and_v2_payloads() {
    let base = serde_json::json!({
        "scope": { "kind": "repository" },
        "rules": [],
        "skills": [],
        "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
        "mcpServers": null
    });
    let mut v1 = base.clone();
    v1["schemaVersion"] = serde_json::json!(1);
    let mut v2 = base;
    v2["schemaVersion"] = serde_json::json!(2);
    assert!(serde_json::from_value::<RepositoryConfiguration>(v1).is_err());
    assert!(serde_json::from_value::<RepositoryConfiguration>(v2).is_err());
}

#[test]
fn server_and_effective_wire_types_validate_before_deserialization_succeeds() {
    let invalid = serde_json::json!({
        "id": "*",
        "transport": "guestStdio",
        "executable": "server",
        "args": [],
        "envRefs": [],
        "workdir": null
    });
    assert!(serde_json::from_value::<McpServerDefinition>(invalid).is_err());

    let effective = serde_json::json!({
        "schemaVersion": 2,
        "appliedScopes": [],
        "rules": [],
        "skills": [],
        "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
        "mcpServers": [{
            "id": "*",
            "transport": "guestStdio",
            "executable": "server",
            "args": [],
            "envRefs": [],
            "workdir": null
        }]
    });
    assert!(
        serde_json::from_value::<shared_types::repository_configuration::EffectiveConfiguration>(
            effective
        )
        .is_err()
    );
}

#[test]
fn effective_configuration_rejects_oversized_applied_scopes() {
    let scopes = vec![serde_json::json!({ "kind": "repository" }); MAX_CONFIGURATION_LAYERS + 1];
    assert!(scopes.len() > MAX_CONFIGURATION_LAYERS);
    let payload = serde_json::json!({
        "schemaVersion": REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        "appliedScopes": scopes,
        "rules": [],
        "skills": [],
        "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
        "mcpServers": []
    });
    let error = serde_json::from_value::<EffectiveConfiguration>(payload)
        .expect_err("oversized applied scopes must be rejected");
    assert!(error.to_string().contains("layers"));
}

#[test]
fn new_configuration_wire_types_reject_unknown_fields() {
    type RejectsUnknownField = fn(serde_json::Value) -> bool;
    let fixtures: Vec<(&str, serde_json::Value, RejectsUnknownField)> = vec![
        (
            "McpServerDefinition",
            serde_json::json!({
                "id": SERVER,
                "transport": "guestStdio",
                "executable": "server",
                "args": [],
                "envRefs": [],
                "workdir": null,
                "unknown": true
            }),
            |value| serde_json::from_value::<McpServerDefinition>(value).is_err(),
        ),
        (
            "RepositoryConfiguration",
            serde_json::json!({
                "schemaVersion": REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
                "scope": { "kind": "repository" },
                "rules": [],
                "skills": [],
                "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
                "mcpServers": [],
                "unknown": true
            }),
            |value| serde_json::from_value::<RepositoryConfiguration>(value).is_err(),
        ),
        (
            "EffectiveConfiguration",
            serde_json::json!({
                "schemaVersion": REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
                "appliedScopes": [],
                "rules": [],
                "skills": [],
                "mcpPolicy": { "defaultDecision": "deny", "entries": [] },
                "mcpServers": [],
                "unknown": true
            }),
            |value| serde_json::from_value::<EffectiveConfiguration>(value).is_err(),
        ),
    ];
    assert!(fixtures.len() >= NEW_WIRE_TYPE_FLOOR);
    for (name, payload, rejects_unknown_field) in fixtures {
        let mut known = payload.clone();
        known.as_object_mut().expect("wire object").remove("unknown");
        assert!(!rejects_unknown_field(known), "{name} valid fixture rejected");
        assert!(rejects_unknown_field(payload), "{name} accepted an unknown field");
    }
}

#[test]
fn secret_inputs_require_opaque_keychain_references() {
    assert!(McpSecretReference::try_from("literal-secret".to_owned()).is_err());
    assert!(McpSecretReference::try_from("keychain:bad handle".to_owned()).is_err());
    let mut server = stdio_server();
    server.args = vec!["--token=literal-secret".to_owned()];
    assert!(server.validate().is_err());
    let wire = serde_json::json!({
        "id": SERVER,
        "transport": "guestStdio",
        "executable": "server",
        "args": ["--token=literal-secret"],
        "envRefs": [],
        "workdir": null
    });
    assert!(serde_json::from_value::<McpServerDefinition>(wire).is_err());
    let literal_environment = serde_json::json!({
        "id": SERVER,
        "transport": "guestStdio",
        "executable": "server",
        "args": [],
        "envRefs": ["TOKEN=literal-secret"],
        "workdir": null
    });
    assert!(serde_json::from_value::<McpServerDefinition>(literal_environment).is_err());
}

#[test]
fn named_secret_arguments_are_refused_without_rejecting_literal_arguments() {
    let marked = [
        "TOKEN=value",
        "SECRET: value",
        "password=value",
        "PASSWD=value",
        "API_KEY=value",
        "apikey=value",
        "PRIVATE_KEY=value",
        "CREDENTIAL=value",
        "--toKeN=value",
        "Authorization: Bearer x",
        "export AUTH_HEADER=value",
    ];
    assert!(marked.len() >= RAW_SECRET_ARGUMENT_CASE_FLOOR);
    for argument in marked {
        let mut server = stdio_server();
        server.args = vec![argument.to_owned()];
        assert!(server.validate().is_err(), "accepted {argument}");
        let encoded = serde_json::to_value(server).expect("serialize server");
        assert!(serde_json::from_value::<McpServerDefinition>(encoded).is_err());
    }
    let split_flags = ["--token", "--api_key", "--private-key", "--cookie"];
    assert!(split_flags.len() >= SPLIT_CREDENTIAL_CASE_FLOOR);
    for flag in split_flags {
        let mut server = stdio_server();
        server.args = vec![flag.to_owned(), "literal-secret".to_owned()];
        assert!(server.validate().is_err(), "accepted {flag}");
        let encoded = serde_json::to_value(server).expect("serialize server");
        assert!(serde_json::from_value::<McpServerDefinition>(encoded).is_err());
    }
    let literals = ["--mode=secret", "report: bearer summary", "--read-only"];
    assert!(literals.len() >= LITERAL_ARGUMENT_CASE_FLOOR);
    for argument in literals {
        let mut server = stdio_server();
        server.args = vec![argument.to_owned()];
        assert!(server.validate().is_ok(), "refused {argument}");
    }
}

#[test]
fn server_definitions_reject_duplicate_ids_and_wildcards() {
    let server = stdio_server();
    let servers = vec![server.clone(), server.clone()];
    assert!(servers.len() > 1);
    let duplicate = RepositoryConfiguration::new_with_servers(
        ConfigurationScope::Repository,
        Vec::new(),
        Vec::new(),
        policy(Vec::new()),
        servers,
    );
    assert!(matches!(duplicate, Err(Rejection::DuplicateEntry { field: "mcpServers" })));

    let mut wildcard = server;
    wildcard.id = "*".to_owned();
    let refused = RepositoryConfiguration::new_with_servers(
        ConfigurationScope::Repository,
        Vec::new(),
        Vec::new(),
        policy(Vec::new()),
        vec![wildcard],
    );
    assert!(matches!(refused, Err(Rejection::McpWildcardRejected)));
}

#[test]
fn server_definitions_reject_path_escape_and_unapproved_network_targets() {
    let mut server = stdio_server();
    let escaped = ["../server", "/absolute/server", "tools/../server", "tools\\server"];
    assert!(escaped.len() >= MULTI_CASE_FLOOR);
    for executable in escaped {
        server.executable = executable.to_owned();
        assert!(server.validate().is_err(), "accepted {executable}");
    }
    server = stdio_server();
    server.workdir = Some("tools/../elsewhere".to_owned());
    assert!(server.validate().is_err());

    let root = tempfile::tempdir().expect("repository fixture");
    write_executable(&root.path().join("server"), "fake");
    server.executable = "./server".to_owned();
    server.workdir = None;
    server.validate_in_repository(root.path()).expect("root-relative executable");

    server.transport = McpServerTransport::GuestStreamableHttp;
    server.args.clear();
    server.env_refs.clear();
    server.workdir = None;
    let rejected_urls = [
        "http://example.com:4317/proxy",
        "http://user@127.0.0.1:4317/proxy",
        "http://127.0.0.1:4317/proxy?secret=x",
        "http://127.0.0.1:4317/proxy#fragment",
    ];
    assert!(rejected_urls.len() >= MULTI_CASE_FLOOR);
    for url in rejected_urls {
        server.executable = url.to_owned();
        assert!(server.validate().is_err(), "accepted {url}");
    }
    server.executable = "http://127.0.0.1:4317/proxy".to_owned();
    assert!(server.validate().is_ok());
}

#[cfg(unix)]
#[test]
fn server_definitions_reject_symlink_traversal() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("server"), "fake").expect("fake executable");
    std::os::unix::fs::symlink(outside.path(), root.path().join("tools")).expect("symlink fixture");
    let server = stdio_server();
    assert!(matches!(
        server.validate_in_repository(root.path()),
        Err(Rejection::InvalidIdentifier { field: "mcpServers.executable" })
    ));

    let safe_root = tempfile::tempdir().expect("safe root");
    std::fs::create_dir(safe_root.path().join("tools")).expect("tools directory");
    write_executable(&safe_root.path().join("tools/server"), "fake");
    std::os::unix::fs::symlink(outside.path(), safe_root.path().join("linked"))
        .expect("workdir symlink fixture");
    let mut workdir_server = stdio_server();
    workdir_server.workdir = Some("linked".to_owned());
    assert!(matches!(
        workdir_server.validate_in_repository(safe_root.path()),
        Err(Rejection::InvalidIdentifier { field: "mcpServers.workdir" })
    ));
}

#[cfg(unix)]
#[test]
fn retained_directory_descriptor_survives_a_symlink_swap() {
    use rustix::fs::{Mode, OFlags, openat};

    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    write_executable(&root.path().join("tools/server"), "safe");
    write_executable(&outside.path().join("server"), "outside");
    let directory = open_repository_directory(root.path(), "tools").expect("open workdir");
    std::fs::rename(root.path().join("tools"), root.path().join("held")).expect("rename directory");
    std::os::unix::fs::symlink(outside.path(), root.path().join("tools")).expect("swap in symlink");

    let opened = openat(
        &directory,
        "server",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .expect("open through retained directory");
    let mut contents = String::new();
    std::fs::File::from(opened).read_to_string(&mut contents).expect("read retained file");
    assert_eq!(contents, "safe");
    assert!(matches!(
        stdio_server().validate_in_repository(root.path()),
        Err(Rejection::InvalidIdentifier { field: "mcpServers.executable" })
    ));
    assert!(stdio_server().definition_digest(root.path()).is_err());
}

#[cfg(unix)]
#[test]
fn repository_executable_requires_user_execute_permission() {
    let root = tempfile::tempdir().expect("root");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    let executable = root.path().join("tools/server");
    std::fs::write(&executable, "server").expect("write server");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(NON_EXECUTABLE_MODE))
        .expect("remove execute permission");
    let server = stdio_server();
    assert!(matches!(
        server.validate_in_repository(root.path()),
        Err(Rejection::InvalidIdentifier { field: "mcpServers.executable" })
    ));
    assert!(server.definition_digest(root.path()).is_err());

    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("set execute permission");
    server.validate_in_repository(root.path()).expect("executable accepted");
    server.definition_digest(root.path()).expect("executable hashed");
}

#[test]
fn changed_server_definition_invalidates_activation_digest() {
    let root = tempfile::tempdir().expect("repository fixture");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    std::fs::create_dir(root.path().join("other")).expect("alternate directory");
    write_executable(&root.path().join("tools/server"), "original");
    write_executable(&root.path().join("tools/other"), "alternate");
    let original = stdio_server();
    let digest = original.definition_digest(root.path()).expect("valid definition digest");
    let activation = server_activation(digest);
    assert!(
        original
            .activated_resources(&activation, REPOSITORY_IDENTITY, root.path())
            .expect("activation")
            .is_some()
    );

    let mut variants = Vec::new();
    let mut executable = original.clone();
    executable.executable = "tools/other".to_owned();
    variants.push(executable);
    let mut arguments = original.clone();
    arguments.args.push("--verbose".to_owned());
    variants.push(arguments);
    let mut environment = original.clone();
    environment.env_refs.push("keychain:other".to_owned().try_into().expect("keychain reference"));
    variants.push(environment);
    let mut workdir = original.clone();
    workdir.workdir = Some("other".to_owned());
    variants.push(workdir);
    assert!(variants.len() >= MULTI_CASE_FLOOR);
    for changed in &variants {
        assert!(
            changed
                .activated_resources(&activation, REPOSITORY_IDENTITY, root.path())
                .expect("comparison")
                .is_none()
        );
    }
    std::fs::write(root.path().join("tools/server"), "changed").expect("changed executable");
    assert!(
        original
            .activated_resources(&activation, REPOSITORY_IDENTITY, root.path())
            .expect("file content comparison")
            .is_none()
    );

    let mut proxy = stdio_server();
    proxy.transport = McpServerTransport::GuestStreamableHttp;
    proxy.executable = "http://127.0.0.1:4317/proxy".to_owned();
    proxy.args.clear();
    proxy.env_refs.clear();
    proxy.workdir = None;
    let proxy_activation =
        server_activation(proxy.definition_digest(root.path()).expect("proxy digest"));
    proxy.executable = "http://127.0.0.1:4317/other".to_owned();
    assert!(
        proxy
            .activated_resources(&proxy_activation, REPOSITORY_IDENTITY, root.path())
            .expect("endpoint")
            .is_none()
    );
}

#[cfg(unix)]
#[test]
fn activation_retains_executable_across_symlink_swap() {
    let root = tempfile::tempdir().expect("repository fixture");
    let outside = tempfile::tempdir().expect("outside fixture");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    write_executable(&root.path().join("tools/server"), "safe");
    write_executable(&outside.path().join("server"), "outside");
    let server = stdio_server();
    let activation =
        server_activation(server.definition_digest(root.path()).expect("definition digest"));
    let resources = server
        .activated_resources(&activation, REPOSITORY_IDENTITY, root.path())
        .expect("activation")
        .expect("activated resources");
    assert!(resources.workdir.is_some());
    let mut executable = resources.executable.expect("retained executable");
    std::fs::rename(root.path().join("tools"), root.path().join("held")).expect("rename directory");
    std::os::unix::fs::symlink(outside.path(), root.path().join("tools")).expect("swap in symlink");
    let mut contents = String::new();
    executable.read_to_string(&mut contents).expect("read retained executable");
    assert_eq!(contents, "safe");
}

#[test]
fn guest_image_commands_and_unapproved_proxy_routes_cannot_activate() {
    let root = tempfile::tempdir().expect("repository fixture");
    write_executable(&root.path().join("server"), "fake");
    let command = McpServerDefinition {
        executable: "fixed_guest_command".to_owned(),
        workdir: None,
        ..stdio_server()
    };
    let command_activation =
        server_activation(command.definition_digest(root.path()).expect("command digest"));
    assert!(
        command
            .activated_resources(&command_activation, REPOSITORY_IDENTITY, root.path())
            .expect("command activation")
            .is_none()
    );

    let mut proxy = stdio_server();
    proxy.transport = McpServerTransport::GuestStreamableHttp;
    proxy.executable = "http://127.0.0.1:4317/proxy".to_owned();
    proxy.args.clear();
    proxy.env_refs.clear();
    proxy.workdir = None;
    let proxy_activation =
        server_activation(proxy.definition_digest(root.path()).expect("proxy digest"));
    assert!(
        proxy
            .activated_resources(&proxy_activation, REPOSITORY_IDENTITY, root.path())
            .expect("proxy activation")
            .is_none()
    );
}

#[test]
fn server_definitions_resolve_by_specificity_without_changing_deny_policy() {
    let mut narrower = stdio_server();
    narrower.args.push("--narrow".to_owned());
    let layers = vec![
        RepositoryConfiguration::new_with_servers(
            ConfigurationScope::Repository,
            Vec::new(),
            Vec::new(),
            policy(vec![entry(SERVER, TOOL, McpDecision::Deny)]),
            vec![stdio_server()],
        )
        .expect("repository layer"),
        RepositoryConfiguration::new_with_servers(
            worktree(WORKTREE_IDENTITY),
            Vec::new(),
            Vec::new(),
            policy(vec![entry(SERVER, TOOL, McpDecision::Allow)]),
            vec![narrower.clone()],
        )
        .expect("worktree layer"),
    ];
    assert_eq!(layers.len(), 2);
    let context = ResolutionContext {
        branch_name: None,
        worktree_identity: Some(WORKTREE_IDENTITY.to_owned()),
    };
    let effective = resolve_configuration(&layers, &context).expect("resolve");
    assert_eq!(effective.mcp_servers.len(), 1);
    assert_eq!(effective.mcp_servers[0], narrower);
    assert_eq!(effective.mcp_policy.entries.len(), 1);
    assert!(!effective.permits(SERVER, TOOL));
}

#[test]
fn opening_configuration_only_parses_server_definitions() {
    let root = tempfile::tempdir().expect("repository fixture");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    let marker = root.path().join("launched");
    let script = format!("#!/bin/sh\ntouch {}\n", marker.display());
    write_executable(&root.path().join("tools/server"), &script);
    let config = RepositoryConfiguration::new_with_servers(
        ConfigurationScope::Repository,
        Vec::new(),
        Vec::new(),
        policy(vec![entry(SERVER, TOOL, McpDecision::Allow)]),
        vec![stdio_server()],
    )
    .expect("configuration");
    assert_eq!(config.mcp_servers().len(), 1);
    let serialized = serde_json::to_vec(&config).expect("serialize");
    let opened: RepositoryConfiguration = serde_json::from_slice(&serialized).expect("open");
    assert_eq!(opened.mcp_servers().len(), 1);
    opened.mcp_servers()[0].validate_in_repository(root.path()).expect("safe path");
    let layers = vec![opened];
    assert_eq!(layers.len(), 1);
    let effective = resolve_configuration(&layers, &ResolutionContext::default()).expect("resolve");
    assert_eq!(effective.mcp_servers.len(), 1);
    assert!(effective.permits(SERVER, TOOL));
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn executable_definition_digest_uses_the_exact_transferred_bytes() {
    let root = tempfile::tempdir().expect("repository root");
    std::fs::create_dir(root.path().join("tools")).expect("tools directory");
    let original = b"\x7fELForiginal executable";
    let changed = b"\x7fELFchanged executable";
    let executable = root.path().join("tools/server");
    std::fs::write(&executable, original).expect("executable bytes");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(EXECUTABLE_MODE))
        .expect("executable permissions");
    let definition = stdio_server();
    let activation_digest = definition.definition_digest(root.path()).expect("activation digest");
    assert_eq!(
        definition.definition_digest_with_executable_bytes(original).expect("original digest"),
        activation_digest
    );
    assert_ne!(
        definition.definition_digest_with_executable_bytes(changed).expect("changed digest"),
        activation_digest
    );
}

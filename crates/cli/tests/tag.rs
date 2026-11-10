use crate::common;

use common::{assert_failure, assert_success, json_in};
use std::process::Command;

const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
const TREE_REVISION: &str = "HEAD^{tree}";
#[cfg(unix)]
const GIT_TAG_HOOK_REFUSAL_EXIT_CODE: i32 = 128;
#[cfg(unix)]
const SIGNED_TAG: &str = "v-signed";
#[cfg(unix)]
const SIGNED_MESSAGE: &str = "signed release";
#[cfg(unix)]
const SIGNING_KEY: &str = "isolated-test-key";
#[cfg(unix)]
const CONFIG_SIGNED_TAG: &str = "v-config-signed";
#[cfg(unix)]
const CONFIG_AUTO_SIGNED_TAG: &str = "v-config-auto-signed";
#[cfg(unix)]
const CONFIG_EDITOR: &str = "sh -c 'echo configured-release > \"$1\"' -";
#[cfg(unix)]
const COMMAND_SCOPED_TAG: &str = "v-command-scoped-signed";
#[cfg(unix)]
const SCRIPT_SHIM: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../git-engine/tests/fixtures/body-shim.sh");

#[cfg(unix)]
fn write_script(path: &std::path::Path, body: &str) {
    let mut body_path = path.as_os_str().to_os_string();
    body_path.push(".body");
    std::fs::write(body_path, body).unwrap();
    std::os::unix::fs::symlink(SCRIPT_SHIM, path).unwrap();
}

#[test]
fn tag_list_matches_git_for_lightweight_and_annotated_tags() {
    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v0.9", &commit, false).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture.repo.tag("v1.0", &commit, &signature, "release", false).unwrap();
    let git = Command::new("git").arg("tag").current_dir(&fixture.path).output().unwrap();
    let gv = common::gv_in(&fixture.path, ["tag", "list"]);
    assert_eq!(gv.status.code(), git.status.code());
    assert_eq!(gv.stdout, git.stdout);
}

#[test]
fn tag_delete_matches_git_for_lightweight_and_annotated_tags() {
    for annotated in [false, true] {
        let stock = common::repository();
        let gv = common::repository();
        for fixture in [&stock, &gv] {
            let commit = fixture.repo.find_object(fixture.head, None).unwrap();
            if annotated {
                let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
                fixture.repo.tag("v1.0", &commit, &signature, "release", false).unwrap();
            } else {
                fixture.repo.tag_lightweight("v1.0", &commit, false).unwrap();
            }
        }
        let git = Command::new("git")
            .args(["tag", "-d", "v1.0"])
            .current_dir(&stock.path)
            .output()
            .unwrap();
        let result = common::gv_in(&gv.path, ["tag", "delete", "v1.0"]);
        assert_eq!(result.status.code(), git.status.code());
        assert_eq!(stock.repo.tag_names(None).unwrap().len(), 0);
        assert_eq!(gv.repo.tag_names(None).unwrap().len(), 0);
    }
}

#[test]
fn tag_list_honors_git_sort_configuration() {
    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    for name in ["v1", "v10", "v2"] {
        fixture.repo.tag_lightweight(name, &commit, false).unwrap();
    }
    let mut config = fixture.repo.config().unwrap();
    for sorting in
        ["refname", "-refname", "version:refname", "-version:refname", "v:refname", "-v:refname"]
    {
        config.set_str("tag.sort", sorting).unwrap();
        let stock = Command::new("git").arg("tag").current_dir(&fixture.path).output().unwrap();
        let gv = common::gv_in(&fixture.path, ["tag", "list"]);
        assert_eq!(gv.status.code(), stock.status.code(), "{sorting}");
        assert_eq!(gv.stdout, stock.stdout, "{sorting}");
        assert_eq!(String::from_utf8_lossy(&stock.stdout).lines().count(), 3);
    }
}

#[test]
fn tag_list_honors_command_scope_sort_like_git() {
    let fixture = common::repository();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    for name in ["v1", "v10", "v2"] {
        fixture.repo.tag_lightweight(name, &commit, false).unwrap();
    }
    let stock = Command::new("git")
        .arg("tag")
        .current_dir(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "tag.sort")
        .env("GIT_CONFIG_VALUE_0", "-version:refname")
        .output()
        .unwrap();
    let gv = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["tag", "list", "--repo"])
        .arg(&fixture.path)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "tag.sort")
        .env("GIT_CONFIG_VALUE_0", "-version:refname")
        .output()
        .unwrap();
    assert_eq!(gv.status.code(), stock.status.code());
    assert_eq!(gv.stdout, stock.stdout);
    assert_eq!(String::from_utf8_lossy(&stock.stdout).lines().count(), 3);
}

#[test]
fn unsigned_annotated_tag_honors_committer_environment_like_git() {
    let stock = common::repository();
    let gv = common::repository();
    let name = "v-environment-tagger";
    let committer_name = "Caller Tagger";
    let committer_email = "caller@example.test";
    let date = "2009-02-13T23:31:30 +0000";
    let stock_output = Command::new("git")
        .args(["tag", "-a", "-m", "release", name])
        .current_dir(&stock.path)
        .env("GIT_COMMITTER_NAME", committer_name)
        .env("GIT_COMMITTER_EMAIL", committer_email)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    let gv_output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["tag", "create", name, "-m", "release", "--repo"])
        .arg(&gv.path)
        .env("GIT_COMMITTER_NAME", committer_name)
        .env("GIT_COMMITTER_EMAIL", committer_email)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(stock_output.status.success());
    assert!(gv_output.status.success(), "{}", String::from_utf8_lossy(&gv_output.stderr));
    let stock_tag = stock.repo.find_reference(&format!("refs/tags/{name}")).unwrap();
    let gv_tag = gv.repo.find_reference(&format!("refs/tags/{name}")).unwrap();
    let stock_object = stock_tag.peel_to_tag().unwrap();
    let gv_object = gv_tag.peel_to_tag().unwrap();
    let stock_tagger = stock_object.tagger().unwrap();
    let gv_tagger = gv_object.tagger().unwrap();
    assert_eq!(gv_tagger.name().unwrap(), stock_tagger.name().unwrap());
    assert_eq!(gv_tagger.email().unwrap(), stock_tagger.email().unwrap());
    assert_eq!(gv_tagger.when(), stock_tagger.when());
}

#[cfg(unix)]
#[test]
fn tag_delete_runs_reference_transaction_hook_like_git() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let commit = fixture.repo.find_object(fixture.head, None).unwrap();
        fixture.repo.tag_lightweight("v1", &commit, false).unwrap();
        let hook = fixture.repo.path().join("hooks/reference-transaction");
        write_script(
            &hook,
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/trace\"\nif [ \"$1\" = prepared ]; then exit 1; fi\n",
        );
    }
    let stock_delete =
        Command::new("git").args(["tag", "-d", "v1"]).current_dir(&stock.path).output().unwrap();
    let gv_delete = common::gv_in(&gv.path, ["tag", "delete", "v1"]);
    assert_eq!(stock_delete.status.code(), Some(GIT_TAG_HOOK_REFUSAL_EXIT_CODE));
    assert_eq!(gv_delete.status.code(), stock_delete.status.code());
    let stock_trace = std::fs::read(stock.repo.path().join("hooks/trace")).unwrap();
    let gv_trace = std::fs::read(gv.repo.path().join("hooks/trace")).unwrap();
    assert!(!stock_trace.is_empty());
    assert_eq!(gv_trace, stock_trace);
    assert_eq!(stock.repo.tag_names(None).unwrap().len(), 1);
    assert_eq!(gv.repo.tag_names(None).unwrap().len(), 1);
}

#[test]
fn tag_list_and_delete_differential_runs_in_cli_suite() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let commit = fixture.repo.find_object(fixture.head, None).unwrap();
        fixture.repo.tag_lightweight("v1.10", &commit, false).unwrap();
        let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
        fixture.repo.tag("v1.2", &commit, &signature, "release", false).unwrap();
        fixture.repo.config().unwrap().set_str("tag.sort", "version:refname").unwrap();
    }
    let stock_list = Command::new("git").arg("tag").current_dir(&stock.path).output().unwrap();
    let gv_list = common::gv_in(&gv.path, ["tag", "list"]);
    assert_eq!(gv_list.status.code(), stock_list.status.code());
    assert_eq!(gv_list.stdout, stock_list.stdout);
    assert_eq!(String::from_utf8_lossy(&stock_list.stdout).lines().count(), 2);
    for name in ["v1.2", "v1.10"] {
        let stock_delete = Command::new("git")
            .args(["tag", "-d", name])
            .current_dir(&stock.path)
            .output()
            .unwrap();
        let gv_delete = common::gv_in(&gv.path, ["tag", "delete", name]);
        assert_eq!(gv_delete.status.code(), stock_delete.status.code());
        let stock_tags = Command::new("git").arg("tag").current_dir(&stock.path).output().unwrap();
        let gv_tags = Command::new("git").arg("tag").current_dir(&gv.path).output().unwrap();
        assert_eq!(gv_tags.stdout, stock_tags.stdout);
    }
}

#[test]
fn tag_create_without_target_or_message_makes_a_lightweight_tag_at_head() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v1"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    let data = &reply["result"]["data"];
    assert_eq!(data["tagName"], "v1");
    assert_eq!(data["targetOid"], fixture.head.to_string());
    assert_eq!(data["annotated"], false);
    assert_eq!(data["tagOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let reference = repo.find_reference("refs/tags/v1").unwrap();
    assert_eq!(reference.target(), Some(fixture.head));
}

#[test]
fn tag_create_with_a_message_makes_an_annotated_tag_object() {
    let fixture = common::repository();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("user.name", common::AUTHOR).unwrap();
    config.set_str("user.email", common::EMAIL).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v2", "-m", "release notes"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    let data = &reply["result"]["data"];
    assert_eq!(data["tagName"], "v2");
    assert_eq!(data["targetOid"], fixture.head.to_string());
    assert_eq!(data["annotated"], true);
    assert_ne!(data["tagOid"], fixture.head.to_string());

    let repo = git2::Repository::open(&fixture.path).unwrap();
    let tag_oid = git2::Oid::from_str(data["tagOid"].as_str().unwrap()).unwrap();
    let tag = repo.find_tag(tag_oid).unwrap();
    assert_eq!(tag.message().unwrap(), Some("release notes\n"));
    assert_eq!(tag.target_id(), fixture.head);
}

#[cfg(unix)]
#[test]
fn tag_create_signed_matches_git_with_isolated_signer_and_hooks() {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let signer = fixture.path.join("signer");
        write_script(
            &signer,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$(dirname \"$0\")/signer-args\"\ncat > \"$(dirname \"$0\")/signed-input\"\nprintf '[GNUPG:] SIG_CREATED D 1 00 0 0 0\\n' >&2\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' 'dGVzdA==' '-----END PGP SIGNATURE-----'\n",
        );
        let hook = fixture.repo.path().join("hooks/reference-transaction");
        write_script(&hook, "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/trace\"\n");
        let mut config = fixture.repo.config().unwrap();
        config.set_str("user.name", common::AUTHOR).unwrap();
        config.set_str("user.email", common::EMAIL).unwrap();
        config.set_str("user.signingkey", SIGNING_KEY).unwrap();
        config.set_str("gpg.format", "openpgp").unwrap();
        config.set_str("gpg.program", signer.to_str().unwrap()).unwrap();
    }

    let stock_result = Command::new("git")
        .args(["tag", "-s", "-m", SIGNED_MESSAGE, SIGNED_TAG])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(stock_result.status.success(), "{}", String::from_utf8_lossy(&stock_result.stderr));
    let (exit, reply) =
        json_in(&gv.path, ["tag", "create", SIGNED_TAG, "--sign", "-m", SIGNED_MESSAGE]);
    assert_eq!(exit, stock_result.status.code().unwrap(), "{reply}");
    assert_success(&reply, "tag.create", "createTag");
    assert_eq!(reply["result"]["data"]["annotated"], true);
    assert_eq!(reply["result"]["data"]["targetOid"], gv.head.to_string());

    let stock_tag = stock.repo.find_reference(&format!("refs/tags/{SIGNED_TAG}")).unwrap();
    let gv_tag = gv.repo.find_reference(&format!("refs/tags/{SIGNED_TAG}")).unwrap();
    let stock_object = stock_tag.peel_to_tag().unwrap();
    let gv_object = gv_tag.peel_to_tag().unwrap();
    assert_eq!(gv_object.message().unwrap(), stock_object.message().unwrap());
    assert!(gv_object.message().unwrap().unwrap().contains("BEGIN PGP SIGNATURE"));
    assert_eq!(gv_object.target_id(), gv.head);
    assert_eq!(reply["result"]["data"]["tagOid"], gv_object.id().to_string());
    assert_eq!(
        std::fs::read(gv.path.join("signer-args")).unwrap(),
        std::fs::read(stock.path.join("signer-args")).unwrap()
    );
    let stock_trace = std::fs::read(stock.repo.path().join("hooks/trace")).unwrap();
    assert!(!stock_trace.is_empty());
    assert_eq!(std::fs::read(gv.repo.path().join("hooks/trace")).unwrap(), stock_trace);
    assert!(
        std::fs::read_to_string(gv.path.join("signed-input")).unwrap().contains(SIGNED_MESSAGE)
    );

    for fixture in [&stock, &gv] {
        fixture.repo.config().unwrap().set_bool("tag.gpgSign", true).unwrap();
    }
    let stock_config = Command::new("git")
        .args(["tag", "-a", "-m", SIGNED_MESSAGE, CONFIG_SIGNED_TAG])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(stock_config.status.success(), "{}", String::from_utf8_lossy(&stock_config.stderr));
    let (config_exit, config_reply) =
        json_in(&gv.path, ["tag", "create", CONFIG_SIGNED_TAG, "-m", SIGNED_MESSAGE]);
    assert_eq!(config_exit, stock_config.status.code().unwrap(), "{config_reply}");
    let stock_config_tag =
        stock.repo.find_reference(&format!("refs/tags/{CONFIG_SIGNED_TAG}")).unwrap();
    let gv_config_tag = gv.repo.find_reference(&format!("refs/tags/{CONFIG_SIGNED_TAG}")).unwrap();
    assert_eq!(
        gv_config_tag.peel_to_tag().unwrap().message().unwrap(),
        stock_config_tag.peel_to_tag().unwrap().message().unwrap()
    );
    assert!(
        gv_config_tag
            .peel_to_tag()
            .unwrap()
            .message()
            .unwrap()
            .unwrap()
            .contains("BEGIN PGP SIGNATURE")
    );

    for fixture in [&stock, &gv] {
        fixture.repo.config().unwrap().set_str("core.editor", CONFIG_EDITOR).unwrap();
    }
    let stock_auto = Command::new("git")
        .args(["tag", "--", CONFIG_AUTO_SIGNED_TAG])
        .current_dir(&stock.path)
        .output()
        .unwrap();
    assert!(stock_auto.status.success(), "{}", String::from_utf8_lossy(&stock_auto.stderr));
    let (auto_exit, auto_reply) = json_in(&gv.path, ["tag", "create", CONFIG_AUTO_SIGNED_TAG]);
    assert_eq!(auto_exit, stock_auto.status.code().unwrap(), "{auto_reply}");
    assert_success(&auto_reply, "tag.create", "createTag");
    assert_eq!(auto_reply["result"]["data"]["annotated"], true);
    assert_eq!(auto_reply["result"]["data"]["targetOid"], gv.head.to_string());

    let stock_auto_tag =
        stock.repo.find_reference(&format!("refs/tags/{CONFIG_AUTO_SIGNED_TAG}")).unwrap();
    let gv_auto_tag =
        gv.repo.find_reference(&format!("refs/tags/{CONFIG_AUTO_SIGNED_TAG}")).unwrap();
    let stock_auto_object = stock_auto_tag.peel_to_tag().unwrap();
    let gv_auto_object = gv_auto_tag.peel_to_tag().unwrap();
    assert_eq!(gv_auto_object.message().unwrap(), stock_auto_object.message().unwrap());
    assert!(gv_auto_object.message().unwrap().unwrap().contains("BEGIN PGP SIGNATURE"));
    assert_eq!(gv_auto_object.target_id(), gv.head);
    assert_eq!(auto_reply["result"]["data"]["tagOid"], gv_auto_object.id().to_string());
    assert_eq!(
        std::fs::read(gv.path.join("signer-args")).unwrap(),
        std::fs::read(stock.path.join("signer-args")).unwrap()
    );
    let stock_trace = std::fs::read(stock.repo.path().join("hooks/trace")).unwrap();
    assert!(!stock_trace.is_empty());
    assert_eq!(std::fs::read(gv.repo.path().join("hooks/trace")).unwrap(), stock_trace);
}

#[cfg(unix)]
#[test]
fn tag_create_honors_git_config_count_signing_like_git() {
    assert_command_scoped_signing_like_git(&[
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "tag.gpgSign"),
        ("GIT_CONFIG_VALUE_0", "true"),
    ]);
}

#[cfg(unix)]
#[test]
fn tag_create_honors_git_config_parameters_signing_like_git() {
    assert_command_scoped_signing_like_git(&[("GIT_CONFIG_PARAMETERS", "'tag.gpgSign=true'")]);
}

#[cfg(unix)]
fn assert_command_scoped_signing_like_git(overrides: &[(&str, &str)]) {
    let stock = common::repository();
    let gv = common::repository();
    for fixture in [&stock, &gv] {
        let signer = fixture.path.join("signer");
        write_script(
            &signer,
            "#!/bin/sh\ncat >/dev/null\nprintf '[GNUPG:] SIG_CREATED D 1 00 0 0 0\\n' >&2\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' 'dGVzdA==' '-----END PGP SIGNATURE-----'\n",
        );
        let mut config = fixture.repo.config().unwrap();
        config.set_str("user.name", common::AUTHOR).unwrap();
        config.set_str("user.email", common::EMAIL).unwrap();
        config.set_str("user.signingkey", SIGNING_KEY).unwrap();
        config.set_str("gpg.format", "openpgp").unwrap();
        config.set_str("gpg.program", signer.to_str().unwrap()).unwrap();
        config.set_str("core.editor", CONFIG_EDITOR).unwrap();
        config.set_bool("tag.gpgSign", false).unwrap();
    }

    let stock_result = Command::new("git")
        .args(["tag", "--", COMMAND_SCOPED_TAG])
        .current_dir(&stock.path)
        .envs(overrides.iter().copied())
        .output()
        .unwrap();
    assert!(stock_result.status.success(), "{}", String::from_utf8_lossy(&stock_result.stderr));

    let gv_result = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&gv.path)
        .arg("--json")
        .args(["tag", "create", COMMAND_SCOPED_TAG])
        .envs(overrides.iter().copied())
        .output()
        .unwrap();
    assert!(gv_result.stderr.is_empty(), "{}", String::from_utf8_lossy(&gv_result.stderr));
    assert_eq!(gv_result.status.code(), stock_result.status.code());
    let reply: serde_json::Value = serde_json::from_slice(&gv_result.stdout).unwrap();
    assert_success(&reply, "tag.create", "createTag");
    assert_eq!(reply["result"]["data"]["annotated"], true);

    let stock_tag = stock.repo.find_reference(&format!("refs/tags/{COMMAND_SCOPED_TAG}")).unwrap();
    let gv_tag = gv.repo.find_reference(&format!("refs/tags/{COMMAND_SCOPED_TAG}")).unwrap();
    let stock_object = stock_tag.peel_to_tag().unwrap();
    let gv_object = gv_tag.peel_to_tag().unwrap();
    assert_eq!(gv_object.message().unwrap(), stock_object.message().unwrap());
    assert_eq!(gv_object.target_id(), gv.head);
    assert_eq!(reply["result"]["data"]["tagOid"], gv_object.id().to_string());
}

#[test]
fn tag_create_with_an_explicit_target_branch_resolves_it() {
    let fixture = common::repository();
    let head_commit = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("base", &head_commit, false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["tag", "create", "v3", "--target", "base"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "tag.create", "createTag");
    assert_eq!(reply["result"]["data"]["targetOid"], fixture.head.to_string());
}

#[test]
fn tag_create_refuses_an_unknown_revision_before_creating_a_tag() {
    let fixture = common::repository();
    let (exit, reply) =
        json_in(&fixture.path, ["tag", "create", "missing", "--target", UNKNOWN_REVISION]);
    assert_eq!(exit, 3);
    assert_failure(&reply, "revision_not_found", "not_found");
    assert!(reply["message"].as_str().unwrap().contains(UNKNOWN_REVISION));
    assert!(fixture.repo.find_reference("refs/tags/missing").is_err());
}

#[test]
fn tag_create_refuses_a_revision_that_is_not_a_commit() {
    let fixture = common::repository();
    let (exit, reply) =
        json_in(&fixture.path, ["tag", "create", "tree", "--target", TREE_REVISION]);
    assert_eq!(exit, 2);
    assert_failure(&reply, "revision_not_commit", "invalid_input");
    assert!(reply["message"].as_str().unwrap().contains(TREE_REVISION));
    assert!(fixture.repo.find_reference("refs/tags/tree").is_err());
}

const BACKUP_REF: &str = "refs/backup/before-rewrite";
const BACKUP_GLOB: &str = "refs/backup/*";
const BRANCH_REF: &str = "refs/heads/written";
const ALLOW_PROTECTED: &str = "--allow-protected";
const OLD_FLAG: &str = "--old";
const EXIT_REFUSED: i32 = 4;
const EXIT_CONFLICT: i32 = 5;

fn backup_ref_count(fixture: &common::Fixture) -> usize {
    fixture.repo.references_glob(BACKUP_GLOB).unwrap().count()
}

fn second_commit(fixture: &common::Fixture) -> git2::Oid {
    let parent = fixture.repo.find_commit(fixture.head).unwrap();
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).unwrap();
    fixture
        .repo
        .commit(None, &signature, &signature, "second", &parent.tree().unwrap(), &[&parent])
        .unwrap()
}

#[test]
fn ref_set_creates_a_ref_outside_heads_and_tags() {
    let fixture = common::repository();
    assert_eq!(backup_ref_count(&fixture), 0);
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BACKUP_REF, "HEAD"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(reply["result"]["data"]["newOid"], fixture.head.to_string());
    assert!(reply["result"]["data"]["oldOid"].is_null());
    assert_eq!(backup_ref_count(&fixture), 1);
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), fixture.head);
}

#[test]
fn ref_set_updates_when_the_expected_old_value_matches() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    let head = fixture.head.to_string();
    let (exit, reply) = json_in(
        &fixture.path,
        ["ref", "set", BACKUP_REF, &next.to_string(), OLD_FLAG, head.as_str()],
    );
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(reply["result"]["data"]["oldOid"], head);
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), next);
}

#[test]
fn ref_set_refuses_a_wrong_old_value_and_leaves_the_ref() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    let wrong = next.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "set", BACKUP_REF, "HEAD", OLD_FLAG, wrong.as_str()]);
    assert_eq!(exit, EXIT_CONFLICT);
    assert_failure(&reply, "ref_old_value_mismatch", "conflict");
    assert_eq!(fixture.repo.refname_to_id(BACKUP_REF).unwrap(), fixture.head);
    assert_eq!(backup_ref_count(&fixture), 1);
}

#[test]
fn ref_set_refuses_branch_namespace_without_the_flag() {
    let fixture = common::repository();
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BRANCH_REF, "HEAD"]);
    assert_eq!(exit, EXIT_REFUSED);
    assert_failure(&reply, "ref_write_protected", "refused");
    assert!(fixture.repo.find_reference(BRANCH_REF).is_err());
    let (exit, reply) = json_in(&fixture.path, ["ref", "set", BRANCH_REF, "HEAD", ALLOW_PROTECTED]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.set", "setRef");
    assert_eq!(fixture.repo.refname_to_id(BRANCH_REF).unwrap(), fixture.head);
}

#[test]
fn ref_delete_removes_the_ref_and_refuses_a_wrong_old_value() {
    let fixture = common::repository();
    let next = second_commit(&fixture);
    fixture.repo.reference(BACKUP_REF, fixture.head, false, "seed").unwrap();
    assert_eq!(backup_ref_count(&fixture), 1);
    let wrong = next.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "delete", BACKUP_REF, OLD_FLAG, wrong.as_str()]);
    assert_eq!(exit, EXIT_CONFLICT);
    assert_failure(&reply, "ref_old_value_mismatch", "conflict");
    assert_eq!(backup_ref_count(&fixture), 1);
    let head = fixture.head.to_string();
    let (exit, reply) =
        json_in(&fixture.path, ["ref", "delete", BACKUP_REF, OLD_FLAG, head.as_str()]);
    assert_eq!(exit, 0);
    assert_success(&reply, "ref.delete", "deleteRef");
    assert_eq!(backup_ref_count(&fixture), 0);
}

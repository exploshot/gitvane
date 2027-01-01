use crate::common;

use common::{assert_failure, assert_success, json_in};
use std::process::Command;

const UNKNOWN_REVISION: &str = "0000000000000000000000000000000000000001";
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
    let signature = crate::common::signature();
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
                let signature = crate::common::signature();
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
fn tag_create_with_a_message_makes_an_annotated_tag_object() {
    let fixture = common::repository();
    test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);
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
        write_script(
            &hook,
            "#!/bin/sh\n[ \"$1\" = preparing ] || printf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/trace\"\n",
        );
        test_support::configure_identity(&fixture.repo, common::AUTHOR, common::EMAIL);
        let mut config = fixture.repo.config().unwrap();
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
fn tag_delete_that_fails_here_still_says_the_remote_tag_is_gone() {
    let fixture = common::repository();
    let remote = tempfile::tempdir().unwrap();
    git2::Repository::init_bare(remote.path()).unwrap();
    let commit = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag_lightweight("v1.0", &commit, false).unwrap();
    fixture.repo.remote("origin", remote.path().to_str().unwrap()).unwrap();
    let pushed = Command::new("git")
        .args(["push", "origin", "refs/tags/v1.0"])
        .current_dir(&fixture.path)
        .output()
        .unwrap();
    assert!(pushed.status.success(), "{}", String::from_utf8_lossy(&pushed.stderr));
    std::fs::write(fixture.repo.path().join("refs/tags/v1.0.lock"), "").unwrap();

    let result = common::gv_in(&fixture.path, ["tag", "delete", "v1.0", "--remote-name", "origin"]);

    assert!(!result.status.success());
    let shown = [result.stdout, result.stderr].concat();
    let shown = String::from_utf8_lossy(&shown);
    assert!(shown.contains("Deleted refs/tags/v1.0 at origin too."), "{shown}");
}

#[test]
fn describe_prints_the_name_marks_a_dirty_tree_and_exits_like_git() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    let refused = common::gv_in(&fixture.path, ["describe"]);
    assert_eq!(refused.status.code(), Some(128));
    assert_eq!(
        String::from_utf8(refused.stderr).unwrap(),
        "fatal: No names found, cannot describe anything.\n"
    );
    let head = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag("v1.0", &head, &common::signature(), "release", false).unwrap();
    let (exit, reply) = json_in(&fixture.path, ["describe", "--dirty"]);
    assert_eq!(exit, 0);
    assert_success(&reply, "describe", "describe");
    assert_eq!(reply["result"]["data"], "v1.0");
    std::fs::write(fixture.path.join(common::TRACKED), "changed\n").unwrap();
    let marked = common::gv_in(&fixture.path, ["describe", "--long", "--dirty=+"]);
    let abbreviated = &fixture.head.to_string()[..7];
    assert_eq!(String::from_utf8(marked.stdout).unwrap(), format!("v1.0-0-g{abbreviated}+\n"));
}

#[test]
fn describe_names_several_revisions_and_marks_a_tree_it_cannot_read() {
    let fixture = common::repository();
    common::configure_identity(&fixture.repo);
    let head = fixture.repo.find_object(fixture.head, None).unwrap();
    fixture.repo.tag("v1.0", &head, &common::signature(), "release", false).unwrap();
    let both = common::gv_in(&fixture.path, ["describe", "HEAD", "v1.0"]);
    assert_eq!(String::from_utf8(both.stdout).unwrap(), "v1.0\nv1.0\n");
    let unknown = common::gv_in(&fixture.path, ["describe", "HEAD", "absent"]);
    assert_eq!(unknown.status.code(), Some(128));
    assert_eq!(
        String::from_utf8(unknown.stderr).unwrap(),
        "fatal: Not a valid object name absent\n"
    );
    std::fs::write(fixture.repo.path().join("index"), "not an index").unwrap();
    assert!(!common::gv_in(&fixture.path, ["describe", "--dirty"]).status.success());
    let broken = common::gv_in(&fixture.path, ["describe", "--broken"]);
    assert_eq!(String::from_utf8(broken.stdout).unwrap(), "v1.0-broken\n");
}

mod common;

use common::{assert_failure, assert_success, close_and_wait, json_in, spawn_take};

#[test]
fn take_holds_a_lease_that_list_reports_until_stdin_closes() {
    let fixture = common::repository();

    let held = spawn_take(&fixture.path, "marc", "ngg-474");
    assert_success(&held.reply, "lease.take", "lease");
    let lease_id = held.reply["result"]["data"]["leaseId"]
        .as_str()
        .unwrap_or_else(|| panic!("missing leaseId in {}", held.reply))
        .to_owned();
    assert_eq!(held.reply["result"]["data"]["owner"], "marc");
    assert_eq!(held.reply["result"]["data"]["state"], "active");

    let (list_exit, listed) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(list_exit, 0, "{listed}");
    assert_success(&listed, "lease.list", "leases");
    let held_leases = listed["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an array in {listed}"));
    assert!(!held_leases.is_empty(), "expected at least 1 held lease, got {}", held_leases.len());
    assert_eq!(held_leases.len(), 1);
    assert_eq!(held_leases[0]["leaseId"], lease_id);
    assert_eq!(held_leases[0]["owner"], "marc");
    assert_eq!(held_leases[0]["state"], "active");

    let (busy_exit, busy) = json_in(&fixture.path, ["fetch", "origin"]);
    assert_eq!(busy_exit, 6, "{busy}");
    assert_failure(&busy, "worktree_occupied_by_agent", "busy");

    let released_reply = close_and_wait(held);
    assert_success(&released_reply, "lease.release", "lease");
    assert_eq!(released_reply["result"]["data"]["leaseId"], lease_id);
    assert_eq!(released_reply["result"]["data"]["state"], "released");

    let (released_exit, released) = json_in(&fixture.path, ["lease", "list"]);
    assert_eq!(released_exit, 0, "{released}");
    assert_success(&released, "lease.list", "leases");
    let released_leases = released["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("expected an array in {released}"));
    assert!(
        !released_leases.is_empty(),
        "expected the released lease record to remain, got {}",
        released_leases.len()
    );
    assert_eq!(released_leases.len(), 1);
    assert_eq!(released_leases[0]["leaseId"], lease_id);
    assert_eq!(released_leases[0]["state"], "released");
}

#[test]
fn break_an_unknown_lease_id_is_refused_as_not_found() {
    let fixture = common::repository();

    let (exit, reply) = json_in(&fixture.path, ["lease", "break", "not-a-real-lease-id"]);
    assert_eq!(exit, 3, "{reply}");
    assert_failure(&reply, "agent_lease_not_found", "not_found");
}

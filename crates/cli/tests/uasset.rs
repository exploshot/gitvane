use crate::common;

#[test]
fn an_unreadable_unreal_asset_is_described_by_show_and_diff() {
    let fixture = common::repository();
    common::commit_file(&fixture, "asset.uasset", b"first\0");
    std::fs::write(fixture.path.join("asset.uasset"), b"second\0").expect("asset");
    let data = tempfile::tempdir().expect("data");
    let root = fixture.path.to_str().expect("root");
    let run = |arguments: &[&str]| {
        let arguments = [&["--repo", root][..], arguments].concat();
        common::json_command(data.path(), &arguments)
    };

    let (exit, reply) = run(&["show", "HEAD:asset.uasset"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["data"]["uasset"]["kind"], "notAPackage", "{reply}");
    let (exit, reply) = run(&["diff"]);
    assert_eq!(exit, 0, "{reply}");
    let compared = &reply["result"]["uassets"][0];
    assert_eq!(compared["path"], "asset.uasset", "{reply}");
    assert_eq!(compared["after"]["kind"], "notAPackage", "{reply}");
}

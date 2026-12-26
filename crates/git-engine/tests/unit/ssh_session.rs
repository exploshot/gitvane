use super::{destination, ssh_url_options};

#[test]
fn the_destination_keeps_an_ipv6_address_whole() {
    let addresses = [
        ("ssh://git@forge.example.test/team/files.git", "git@forge.example.test", None),
        ("ssh://git@forge.example.test:2222/files.git", "git@forge.example.test", Some("2222")),
        ("ssh://[::1]/files.git", "::1", None),
        ("ssh://git@[fd00::5]:2222/files.git", "git@fd00::5", Some("2222")),
        ("git@forge.example.test:team/files@2.git", "git@forge.example.test", None),
        ("forge.example.test:team/files@2.git", "forge.example.test", None),
        ("[::1]:files.git", "::1", None),
        ("git@[fd00::5]:files.git", "git@fd00::5", None),
        ("git@[0:0::5]:files.git", "git@0:0::5", None),
        ("team@corp@forge.example.test:files.git", "team@corp@forge.example.test", None),
    ];
    for (url, expected, port) in addresses {
        assert_eq!(destination(url), expected, "{url}");
        assert_eq!(ssh_url_options(url).1, port, "{url}");
    }
}

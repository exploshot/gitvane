use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};

use providers::lfs::address::{
    AddressClass, address_class, allowed_addresses, askable_addresses, trusted_class,
};

const CLASSES: [(&str, AddressClass); 27] = [
    ("140.82.121.4", AddressClass::Public),
    ("2606:50c0:8000::153", AddressClass::Public),
    ("127.0.0.1", AddressClass::Loopback),
    ("127.9.9.9", AddressClass::Loopback),
    ("::1", AddressClass::Loopback),
    ("::ffff:127.0.0.1", AddressClass::Loopback),
    ("64:ff9b::7f00:1", AddressClass::Loopback),
    ("10.1.2.3", AddressClass::Private),
    ("172.16.0.1", AddressClass::Private),
    ("192.168.1.1", AddressClass::Private),
    ("fd12::1", AddressClass::Private),
    ("::ffff:10.0.0.1", AddressClass::Private),
    ("64:ff9b::a00:1", AddressClass::Private),
    ("100.64.0.1", AddressClass::Shared),
    ("192.0.2.1", AddressClass::Reserved),
    ("2001:db8::1", AddressClass::Reserved),
    ("169.254.1.1", AddressClass::Never),
    ("169.254.169.254", AddressClass::Never),
    ("::ffff:169.254.169.254", AddressClass::Never),
    ("64:ff9b::a9fe:a9fe", AddressClass::Never),
    ("fe80::1", AddressClass::Never),
    ("fd00:ec2::254", AddressClass::Never),
    ("100.100.100.200", AddressClass::Never),
    ("168.63.129.16", AddressClass::Never),
    ("0.0.0.0", AddressClass::Never),
    ("224.0.0.1", AddressClass::Never),
    ("255.255.255.255", AddressClass::Never),
];

fn addresses(names: &[&str]) -> Vec<SocketAddr> {
    names.iter().map(|name| (name.parse::<IpAddr>().unwrap(), 443).into()).collect()
}

#[test]
fn every_address_has_the_class_that_decides_about_it() {
    for (address, class) in CLASSES {
        assert_eq!(address_class(address.parse().unwrap()), class, "{address}");
    }
}

#[test]
fn an_inner_address_is_allowed_only_from_the_same_class() {
    let trusted = |class| BTreeSet::from([class]);
    let mut checked = 0;
    for (address, class) in CLASSES {
        let address = addresses(&[address]);
        let is_allowed = |is_own, trusted: &BTreeSet<_>| {
            !allowed_addresses(&address, is_own, trusted).is_empty()
        };
        assert_eq!(is_allowed(false, &BTreeSet::new()), class == AddressClass::Public);
        assert_eq!(is_allowed(true, &BTreeSet::new()), class != AddressClass::Never);
        for host in [AddressClass::Public, AddressClass::Loopback, AddressClass::Private] {
            let expected = class == AddressClass::Public || class == host;
            assert_eq!(is_allowed(false, &trusted(host)), expected, "{address:?} from {host:?}");
        }
        assert!(class != AddressClass::Never || !is_allowed(false, &trusted(class)));
        checked += 1;
    }
    assert_eq!(checked, CLASSES.len());
}

#[test]
fn only_a_private_address_or_the_class_of_the_own_server_can_be_asked_for() {
    let mut askable = Vec::new();
    for (address, class) in CLASSES {
        let address = addresses(&[address]);
        let is_askable = |trusted: &BTreeSet<_>| !askable_addresses(&address, trusted).is_empty();
        assert_eq!(is_askable(&BTreeSet::new()), class == AddressClass::Private);
        let of_same_class = is_askable(&BTreeSet::from([class]));
        assert_eq!(of_same_class, !matches!(class, AddressClass::Never | AddressClass::Public));
        askable.extend(of_same_class.then_some(class));
    }
    assert!(askable.contains(&AddressClass::Loopback));
    assert!(askable.contains(&AddressClass::Shared));
}

#[test]
fn only_the_allowed_addresses_of_a_name_are_connected_to() {
    let mixed = addresses(&["10.0.0.1", "140.82.121.4", "127.0.0.1"]);
    assert_eq!(allowed_addresses(&mixed, false, &BTreeSet::new()), addresses(&["140.82.121.4"]));
    assert_eq!(trusted_class(&mixed), None);
    assert_eq!(trusted_class(&[]), None);
    let private = addresses(&["10.0.0.1", "192.168.1.1"]);
    assert_eq!(trusted_class(&private), Some(AddressClass::Private));
}

use super::*;

const SATA: u32 = 11;
const NVME: u32 = 17;

fn internal(number: u32, size_gb: u64, bus_type: u32) -> Disk {
    Disk {
        number: Some(number),
        size_bytes: Some(size_gb * GB),
        bus_type: Some(bus_type),
        removable: Some(false),
    }
}

fn usb() -> Disk {
    internal(5, 1000, BUS_TYPE_USB)
}

fn removable() -> Disk {
    Disk {
        removable: Some(true),
        ..internal(6, 1000, SATA)
    }
}

/// Every order of `disks`.
fn orders(disks: &[Disk]) -> Vec<Vec<Disk>> {
    if disks.is_empty() {
        return vec![Vec::new()];
    }
    let mut orders = Vec::new();
    for first in 0..disks.len() {
        let mut rest = disks.to_vec();
        let first = rest.remove(first);
        for mut order in self::orders(&rest) {
            order.insert(0, first.clone());
            orders.push(order);
        }
    }
    orders
}

/// Asserts that `disks` gives `Target::Several` with `expected`, in every
/// order.
fn assert_several(disks: &[Disk], expected: &[Disk]) {
    for order in orders(disks) {
        let Target::Several(targets) = target(Some(&order)) else {
            panic!("{order:?}");
        };
        assert_eq!(targets.len(), expected.len(), "{order:?}");
        for disk in expected {
            assert!(targets.contains(&disk), "{order:?}");
        }
    }
}

/// Asserts that `disks` gives `expected` in every order.
fn assert_target(disks: &[Disk], expected: &Target<'_>) {
    for order in orders(disks) {
        assert_eq!(target(Some(&order)), *expected, "{order:?}");
    }
}

#[test]
fn two_internal_disks_are_several_in_both_orders() {
    let disks = [internal(0, 500, NVME), internal(1, 4000, SATA)];
    assert_several(&disks, &disks);
}

#[test]
fn the_only_internal_disk_is_the_target_in_every_order() {
    let disk = internal(1, 500, NVME);
    assert_target(&[disk.clone(), usb(), removable()], &Target::One(&disk));
}

#[test]
fn a_pc_with_no_internal_disk_has_no_target() {
    assert_target(&[usb(), removable()], &Target::NoDisk);
    assert_target(&[], &Target::NoDisk);
}

#[test]
fn an_unknown_list_is_unknown() {
    assert_eq!(target(None), Target::Unknown);
}

#[test]
fn a_disk_that_could_be_internal_makes_the_target_unknown() {
    let disk = internal(0, 500, NVME);
    let could_be_internal = [
        Disk::default(),
        Disk {
            bus_type: None,
            ..internal(1, 4000, SATA)
        },
        Disk {
            removable: None,
            ..internal(1, 4000, SATA)
        },
        // Windows itself does not know the bus type.
        internal(1, 4000, BUS_TYPE_UNKNOWN),
    ];
    for unread in could_be_internal {
        assert_target(std::slice::from_ref(&unread), &Target::Unknown);
        assert_target(&[disk.clone(), unread], &Target::Unknown);
    }
}

#[test]
fn two_internal_disks_beside_an_unread_one_are_several() {
    let disks = [internal(0, 500, NVME), internal(1, 4000, SATA)];
    let [first, second] = disks.clone();
    assert_several(&[first, second, Disk::default()], &disks);
}

#[test]
fn a_disk_known_to_be_usb_or_removable_never_counts() {
    let disk = internal(0, 500, NVME);
    let unread_usb = Disk {
        bus_type: Some(BUS_TYPE_USB),
        ..Disk::default()
    };
    let unread_removable = Disk {
        removable: Some(true),
        ..Disk::default()
    };
    assert_target(
        &[disk.clone(), unread_usb, unread_removable],
        &Target::One(&disk),
    );
}

#[test]
fn an_unknown_number_or_size_does_not_change_the_target() {
    let disk = Disk {
        number: None,
        size_bytes: None,
        ..internal(0, 500, NVME)
    };
    assert_target(&[disk.clone(), usb()], &Target::One(&disk));
    let other = internal(0, 4000, SATA);
    assert_several(&[disk.clone(), other.clone()], &[disk, other]);
}

#[test]
fn the_description_names_the_number_the_size_and_the_bus_type() {
    assert_eq!(
        describe(&internal(1, 4000, SATA)),
        "disk 1, 4000 GB, bus type 11 (SATA)"
    );
    assert_eq!(describe(&internal(2, 64, 13)), "disk 2, 64 GB, bus type 13");
    assert_eq!(
        describe(&Disk::default()),
        "a disk with an unknown number, unknown size, unknown bus type"
    );
}

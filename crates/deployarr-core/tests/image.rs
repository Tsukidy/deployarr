//! The image kind that the installation type and build of an image give, and
//! the readiness check defaults that the server ships for each kind.

use deployarr_core::action::{
    CheckMode, DiskCheck, KindDefaults, MemoryCheck, ProcessorCheck, ReadinessDefaults,
};
use deployarr_core::image::{ImageFacts, ImageKind, InstallationType};

#[test]
fn the_installation_type_and_build_give_the_kind() {
    let cases = [
        ("Server", 14393, Some(ImageKind::Server)),
        ("Server", 26100, Some(ImageKind::Server)),
        ("Server Core", 17763, Some(ImageKind::Server)),
        ("Server Core", 26100, Some(ImageKind::Server)),
        ("Client", 22000, Some(ImageKind::Windows11)),
        ("Client", 26100, Some(ImageKind::Windows11)),
        ("Client", 21999, Some(ImageKind::Windows10)),
        ("Client", 19041, Some(ImageKind::Windows10)),
        ("Client", 10240, Some(ImageKind::Windows10)),
        // Any other installation type has no kind. The import refuses it.
        ("WindowsPE", 26100, None),
        ("client", 26100, None),
        ("ServerCore", 26100, None),
        ("", 26100, None),
    ];

    for (installation_type, build, expected) in cases {
        let kind = InstallationType::from_xml(installation_type).map(|installation_type| {
            ImageFacts {
                installation_type,
                build,
            }
            .kind()
        });

        assert_eq!(kind, expected, "{installation_type} {build}");
    }
}

#[test]
fn an_installation_type_writes_its_xml_text() {
    for installation_type in [
        InstallationType::Client,
        InstallationType::Server,
        InstallationType::ServerCore,
    ] {
        assert_eq!(
            InstallationType::from_xml(installation_type.as_xml()),
            Some(installation_type)
        );
    }
}

#[test]
fn the_server_ships_the_defaults_of_each_kind() {
    let check = |memory, disk, cores, firmware| KindDefaults {
        memory: MemoryCheck {
            min_mib: memory,
            mode: CheckMode::Fail,
        },
        disk: DiskCheck {
            min_gb: disk,
            mode: CheckMode::Fail,
        },
        processor: ProcessorCheck {
            min_cores: cores,
            mode: CheckMode::Fail,
        },
        uefi: firmware,
        tpm_2_0: firmware,
        secure_boot: CheckMode::Warn,
    };

    let defaults = ReadinessDefaults::default();

    assert_eq!(
        defaults.of(ImageKind::Windows11),
        &check(4096, 64, 2, CheckMode::Fail)
    );
    assert_eq!(
        defaults.of(ImageKind::Windows10),
        &check(2048, 32, 1, CheckMode::Warn)
    );
    assert_eq!(
        defaults.of(ImageKind::Server),
        &check(2048, 32, 1, CheckMode::Warn)
    );
}

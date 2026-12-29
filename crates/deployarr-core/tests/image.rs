//! The set that an image's XML values put it in, the image kind that its
//! installation type and build give, and the readiness check defaults that the
//! server ships for each kind.

use deployarr_core::action::{
    CheckMode, DiskCheck, KindDefaults, MemoryCheck, ProcessorCheck, ReadinessDefaults,
};
use deployarr_core::image::{
    Edition, ImageFacts, ImageKind, ImageRefusal, ImageSet, ImageValue, ImageValues,
    InstallationType, RefusalReason, WinPeBase,
};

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

/// The values of an x64 image with version 10.0.
fn values<'a>(installation_type: &'a str, build: &'a str) -> ImageValues<'a> {
    ImageValues {
        arch: Some("9"),
        major: Some("10"),
        minor: Some("0"),
        build: Some(build),
        installation_type: Some(installation_type),
        edition_id: None,
    }
}

fn edition(installation_type: InstallationType, build: u32, edition_id: Option<&str>) -> ImageSet {
    ImageSet::Edition(Edition {
        facts: ImageFacts {
            installation_type,
            build,
        },
        edition_id: edition_id.map(Into::into),
    })
}

fn refusal(values: ImageValues) -> ImageRefusal {
    values.classify().expect_err("the image is refused")
}

/// Each row of the image table in
/// `docs/architecture/supported-windows-releases.md`.
#[test]
fn each_measured_image_is_in_the_set_that_the_page_gives() {
    let client = InstallationType::Client;
    let editions = [
        // Windows 11 24H2 ESD.
        (client, "Core", 26100),
        (client, "Professional", 26100),
        // Windows 10 22H2 ESD.
        (client, "Core", 19041),
        (client, "Professional", 19041),
        // Windows Server 2016 evaluation ISO.
        (InstallationType::ServerCore, "ServerStandardEval", 14393),
        (InstallationType::Server, "ServerDatacenterEval", 14393),
        // Windows Server 2025 evaluation ISO.
        (InstallationType::ServerCore, "ServerStandardEval", 26100),
        (InstallationType::Server, "ServerDatacenterEval", 26100),
    ];
    for (installation_type, edition_id, build) in editions {
        let text = build.to_string();
        let found = ImageValues {
            edition_id: Some(edition_id),
            ..values(installation_type.as_xml(), &text)
        };

        assert_eq!(
            found.classify(),
            Ok(edition(installation_type, build, Some(edition_id)))
        );
    }

    // The ADK's `winpe.wim`, images 2 and 3 of the Windows 11 ESD, and the
    // `boot.wim` of the Windows Server 2025 ISO share these values.
    let winpe = |build| ImageValues {
        edition_id: Some("WindowsPE"),
        ..values("WindowsPE", build)
    };
    assert_eq!(
        winpe("26100").classify(),
        Ok(ImageSet::WinPeBase(WinPeBase { build: 26100 }))
    );
    // Images 2 and 3 of the Windows 10 ESD.
    assert_eq!(
        refusal(winpe("19041")).to_string(),
        "the image has architecture `9`, version `10.0.19041`, and installation type `WindowsPE`, and an image of this installation type needs build 26100 or later"
    );
}

#[test]
fn each_set_starts_at_its_first_build() {
    let cases = [
        ("Client", 10240),
        ("Server", 14393),
        ("Server Core", 14393),
        ("WindowsPE", 26100),
    ];

    for (installation_type, first_build) in cases {
        let expected = match InstallationType::from_xml(installation_type) {
            Some(installation_type) => edition(installation_type, first_build, None),
            None => ImageSet::WinPeBase(WinPeBase { build: first_build }),
        };
        assert_eq!(
            values(installation_type, &first_build.to_string()).classify(),
            Ok(expected)
        );
        assert_eq!(
            refusal(values(installation_type, &(first_build - 1).to_string())).reason,
            RefusalReason::Build { first_build },
            "{installation_type}"
        );
    }
}

#[test]
fn an_edition_with_no_edition_id_is_accepted() {
    for edition_id in [None, Some("")] {
        let found = ImageValues {
            edition_id,
            ..values("Client", "26100")
        };

        assert_eq!(
            found.classify(),
            Ok(edition(InstallationType::Client, 26100, None))
        );
    }
}

#[test]
fn an_image_outside_both_sets_is_refused_with_the_values_found() {
    let client = values("Client", "26100");
    let cases = [
        (
            ImageValues {
                arch: Some("12"),
                ..client
            },
            "the image has architecture `12`, version `10.0.26100`, and installation type `Client`, and deployarr supports only architecture 9, which is x64",
        ),
        (
            ImageValues {
                major: Some("6"),
                minor: Some("3"),
                build: Some("9600"),
                ..client
            },
            "the image has architecture `9`, version `6.3.9600`, and installation type `Client`, and deployarr supports only version 10.0",
        ),
        (
            ImageValues {
                minor: Some("1"),
                ..client
            },
            "the image has architecture `9`, version `10.1.26100`, and installation type `Client`, and deployarr supports only version 10.0",
        ),
        (
            values("Nano\nServer", "14393"),
            r"the image has architecture `9`, version `10.0.14393`, and installation type `Nano\nServer`, and deployarr supports only the installation types `Client`, `Server`, `Server Core`, and `WindowsPE`",
        ),
    ];

    for (found, expected) in cases {
        assert_eq!(refusal(found).to_string(), expected);
    }
}

#[test]
fn a_value_that_is_missing_or_not_a_number_is_named() {
    type Set = fn(&mut ImageValues<'static>, Option<&'static str>);
    let numbers: [(ImageValue, &str, Set); 4] = [
        (ImageValue::Arch, "ARCH", |v, text| v.arch = text),
        (ImageValue::Major, "MAJOR", |v, text| v.major = text),
        (ImageValue::Minor, "MINOR", |v, text| v.minor = text),
        (ImageValue::Build, "BUILD", |v, text| v.build = text),
    ];

    for installation_type in ["Client", "Server", "Server Core", "WindowsPE"] {
        for (value, element, set) in numbers {
            let mut found = values(installation_type, "26100");
            set(&mut found, None);
            let missing = refusal(found);
            assert_eq!(missing.reason, RefusalReason::Missing(value));
            assert!(
                missing
                    .to_string()
                    .ends_with(&format!("its `{element}` value is missing")),
                "{missing}"
            );

            for text in ["", "x64", "-1", "9.0", "4294967296"] {
                set(&mut found, Some(text));
                let unreadable = refusal(found);
                assert_eq!(unreadable.reason, RefusalReason::NotANumber(value));
                assert!(
                    unreadable
                        .to_string()
                        .ends_with(&format!("its `{element}` value is not a valid number")),
                    "{unreadable}"
                );
            }
        }
    }

    assert_eq!(
        refusal(ImageValues {
            installation_type: None,
            build: None,
            ..values("", "")
        })
        .to_string(),
        "the image has architecture `9`, version `10.0.(missing)`, and installation type `(missing)`, and its `INSTALLATIONTYPE` value is missing"
    );
}

/// The check does not need the number of an image whose installation type is in
/// neither set.
#[test]
fn an_unknown_installation_type_is_refused_before_a_missing_number() {
    let found = ImageValues {
        arch: None,
        ..values("Nano Server", "14393")
    };

    assert_eq!(refusal(found).reason, RefusalReason::InstallationType);
}

#[test]
fn a_caller_refuses_an_image_of_the_other_set() {
    let winpe = values("WindowsPE", "26100").classify().unwrap();
    let server = values("Server Core", "14393").classify().unwrap();

    assert_eq!(
        winpe.clone().into_winpe_base(),
        Ok(WinPeBase { build: 26100 })
    );
    assert_eq!(
        winpe.into_edition().unwrap_err().to_string(),
        "the image has architecture `9`, version `10.0.26100`, and installation type `WindowsPE`, and it is a WinPE image, not a Windows edition to install"
    );
    assert_eq!(
        server.clone().into_edition().map(|edition| edition.facts),
        Ok(ImageFacts {
            installation_type: InstallationType::ServerCore,
            build: 14393
        })
    );
    assert_eq!(
        server.into_winpe_base().unwrap_err().to_string(),
        "the image has architecture `9`, version `10.0.14393`, and installation type `Server Core`, and it is a Windows edition, not a WinPE base"
    );
}

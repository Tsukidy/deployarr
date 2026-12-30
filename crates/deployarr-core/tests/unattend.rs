//! The unattend file that the built-in template gives for each end state, and
//! the check on the variables whose values have a rule.

use deployarr_core::action::UnattendTemplateId;
use deployarr_core::end_state::EndState;
use deployarr_core::store::{Sensitivity, SetSource, Value, Vars};
use deployarr_core::unattend::{
    LocalAdmin, UnattendError, check_deployment_vars, check_oobe_vars, render,
};

const ADMIN: LocalAdmin = LocalAdmin {
    name: "deployarr",
    password: "p<4&>\"'%x",
};

fn vars_of(entries: &[(&str, &str)]) -> Vars {
    let mut vars = Vars::new();
    for (name, value) in entries {
        set(&mut vars, name, *value, Sensitivity::Plain);
    }
    vars
}

fn set(vars: &mut Vars, name: &str, value: impl Into<Value>, sensitivity: Sensitivity) {
    vars.set(
        name.parse().expect("a valid name"),
        value,
        sensitivity,
        SetSource::Rule,
    )
    .expect("a settable name");
}

fn ready_to_use(entries: &[(&str, &str)]) -> String {
    render(&vars_of(entries), EndState::ReadyToUse, ADMIN).expect("the template renders")
}

/// A stored file. Git can check it out with CRLF line ends on Windows.
fn stored(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[test]
fn ready_to_use_with_no_variables_gives_the_stored_file() {
    assert_eq!(
        ready_to_use(&[]),
        stored(include_str!("data/unattend-ready-to-use.xml"))
    );
}

#[test]
fn customer_oobe_gives_the_stored_file() {
    // The OOBE variables and the account change nothing in this end state.
    let vars = vars_of(&[
        ("OSDComputerName", "PC-042"),
        ("UserLocale", "de-DE"),
        ("HideEULAPage", "false"),
    ]);

    assert_eq!(
        render(&vars, EndState::CustomerOobe, ADMIN).as_deref(),
        Ok(stored(include_str!("data/unattend-customer-oobe.xml")).as_str())
    );
}

#[test]
fn each_variable_overrides_its_setting() {
    let cases = [
        ("OSDComputerName", "ComputerName", "PC-042"),
        ("TimeZoneName", "TimeZone", "Central Standard Time"),
        ("KeyboardLocale", "InputLocale", "0407:00000407"),
        ("SystemLocale", "SystemLocale", "fr-FR"),
        ("UILanguage", "UILanguage", "de-DE"),
        ("HideEULAPage", "HideEULAPage", "false"),
        ("HideLocalAccountScreen", "HideLocalAccountScreen", "false"),
        (
            "HideOEMRegistrationScreen",
            "HideOEMRegistrationScreen",
            "false",
        ),
        (
            "HideOnlineAccountScreens",
            "HideOnlineAccountScreens",
            "false",
        ),
        (
            "HideWirelessSetupInOOBE",
            "HideWirelessSetupInOOBE",
            "false",
        ),
        ("ProtectYourPC", "ProtectYourPC", "1"),
    ];
    let defaults = ready_to_use(&[]);

    for (variable, setting, value) in cases {
        let xml = ready_to_use(&[(variable, value)]);

        let added: Vec<_> = xml
            .lines()
            .filter(|line| !defaults.contains(line))
            .map(str::trim)
            .collect();
        assert_eq!(added, [format!("<{setting}>{value}</{setting}>")]);
        // An empty value counts as unset.
        assert_eq!(ready_to_use(&[(variable, "")]), defaults, "{variable}");
    }
}

#[test]
fn the_computer_name_and_the_time_zone_share_one_component() {
    const NAME: (&str, &str) = ("OSDComputerName", "PC-042");
    const ZONE: (&str, &str) = ("TimeZoneName", "Central Standard Time_dstoff");
    const NAME_LINE: &str = "<ComputerName>PC-042</ComputerName>";
    const ZONE_LINE: &str = "<TimeZone>Central Standard Time_dstoff</TimeZone>";

    for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
        let render = |entries: &[_]| render(&vars_of(entries), end_state, ADMIN).unwrap();
        // The lines of the component, or `None` when the pass leaves it out.
        let shell_setup = |xml: &str| -> Option<Vec<String>> {
            let (specialize, _) = xml.split_once("</settings>").expect("a specialize pass");
            let mut parts = specialize.split("<component name=\"Microsoft-Windows-Shell-Setup\"");
            parts.next();
            let component = parts.next()?;
            assert_eq!(parts.next(), None, "{xml}");
            let (settings, _) = component.split_once("</component>").expect("a close tag");
            Some(
                settings
                    .lines()
                    .skip(1)
                    .map(|line| line.trim().to_owned())
                    .filter(|line| !line.is_empty())
                    .collect(),
            )
        };

        let neither = render(&[]);
        assert_eq!(shell_setup(&neither), None);
        let name_only = render(&[NAME]);
        assert_eq!(shell_setup(&name_only).unwrap(), [NAME_LINE]);
        assert_eq!(shell_setup(&render(&[ZONE])).unwrap(), [ZONE_LINE]);
        assert_eq!(
            shell_setup(&render(&[NAME, ZONE])).unwrap(),
            [NAME_LINE, ZONE_LINE]
        );

        // An empty time zone counts as unset.
        assert_eq!(render(&[("TimeZoneName", "")]), neither);
        assert_eq!(render(&[NAME, ("TimeZoneName", "")]), name_only);
    }
}

/// Checks that `vars` fails the check and the rendering of each end state with
/// the same error, and returns it.
fn refused_name(vars: &Vars) -> UnattendError {
    let error = check_oobe_vars(vars).unwrap_err();
    for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
        assert_eq!(render(vars, end_state, ADMIN), Err(error.clone()));
    }
    error
}

#[test]
fn a_computer_name_that_windows_cannot_use_fails() {
    const LONG: &str = "it has more than 15 bytes";
    const BARRED: &str =
        "it holds white space, a control character, or ASCII punctuation other than `-` and `_`";
    const NOT_XML: &str = "it holds a character that an XML file cannot hold";
    const DIGITS: &str = "it holds only digits";
    let mut cases = vec![
        ("ABCDEFGHIJKLMNOP".to_owned(), LONG),
        // 15 characters and 16 bytes.
        ("ABCDEFGHIJKLMN\u{e9}".to_owned(), LONG),
        ("PC 042".to_owned(), BARRED),
        ("PC\t042".to_owned(), BARRED),
        ("PC\u{a0}042".to_owned(), BARRED),
        ("PC\0".to_owned(), BARRED),
        ("**".to_owned(), BARRED),
        ("PC\u{fffe}".to_owned(), NOT_XML),
        ("PC\u{ffff}".to_owned(), NOT_XML),
        ("12345".to_owned(), DIGITS),
    ];
    // The characters that Microsoft's page lists, in its order.
    let listed = "{|}~[\\]^':;<=>?@!\"#$%`()+/.,*&";
    assert_eq!(listed.len(), 30);
    cases.extend(listed.chars().map(|c| (format!("PC{c}1"), BARRED)));

    for (name, reason) in cases {
        let error = refused_name(&vars_of(&[("OSDComputerName", &name)]));
        assert_eq!(
            error,
            UnattendError::Name {
                variable: "OSDComputerName",
                reason,
                value: Some(name.clone()),
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "`OSDComputerName` is not a computer name that Windows can use, because {reason}: {name:?}"
            )
        );
    }
}

#[test]
fn a_computer_name_that_windows_can_use_passes() {
    for name in [
        "ABCDEFGHIJKLMNO",
        "12345A",
        "PC-0_42",
        "\u{6771}\u{4eac}",
        "*",
    ] {
        let vars = vars_of(&[("OSDComputerName", name)]);

        assert_eq!(check_oobe_vars(&vars), Ok(()), "{name}");
        for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
            let xml = render(&vars, end_state, ADMIN).expect("the template renders");
            assert!(
                xml.contains(&format!("<ComputerName>{name}</ComputerName>")),
                "{xml}"
            );
        }
    }

    // An empty name counts as unset.
    let empty = vars_of(&[("OSDComputerName", "")]);
    assert_eq!(check_oobe_vars(&empty), Ok(()));
    for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
        assert_eq!(
            render(&empty, end_state, ADMIN),
            render(&Vars::new(), end_state, ADMIN)
        );
    }
}

#[test]
fn a_computer_name_that_is_a_list_or_a_secret_fails_and_is_named() {
    let mut vars = Vars::new();
    set(
        &mut vars,
        "OSDComputerName",
        vec!["PC-042".to_owned()],
        Sensitivity::Plain,
    );
    assert_eq!(
        refused_name(&vars).to_string(),
        "`OSDComputerName` holds a list, and the unattend file needs one text"
    );

    for secret in [
        "hunter2 and more",
        "hunter 2",
        "hunter2\u{fffe}",
        "4815162342",
    ] {
        let mut vars = Vars::new();
        set(&mut vars, "OSDComputerName", secret, Sensitivity::Secret);
        let error = refused_name(&vars);

        // The error text would escape U+FFFE, so look for the part before it.
        let secret = secret.trim_end_matches('\u{fffe}');
        assert!(!format!("{error} {error:?}").contains(secret), "{error}");
        assert!(error.to_string().contains("OSDComputerName"));
    }
}

#[test]
fn a_time_zone_that_is_a_list_fails_and_is_named() {
    let mut vars = Vars::new();
    set(
        &mut vars,
        "TimeZoneName",
        vec!["Central Standard Time".to_owned()],
        Sensitivity::Plain,
    );

    for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
        assert_eq!(
            render(&vars, end_state, ADMIN).unwrap_err().to_string(),
            "`TimeZoneName` holds a list, and the unattend file needs one text"
        );
    }
}

#[test]
fn an_unset_system_locale_takes_the_user_locale() {
    let xml = ready_to_use(&[("UserLocale", "de-DE")]);
    assert!(xml.contains("<SystemLocale>de-DE</SystemLocale>"), "{xml}");
    assert!(xml.contains("<UserLocale>de-DE</UserLocale>"), "{xml}");

    let xml = ready_to_use(&[("UserLocale", "de-DE"), ("SystemLocale", "fr-FR")]);
    assert!(xml.contains("<SystemLocale>fr-FR</SystemLocale>"), "{xml}");
    assert!(xml.contains("<UserLocale>de-DE</UserLocale>"), "{xml}");
}

#[test]
fn a_value_is_escaped_for_xml() {
    let xml = ready_to_use(&[("UILanguage", "<a>&b</a>\r\n")]);

    assert!(
        xml.contains("<UILanguage>&lt;a&gt;&amp;b&lt;/a&gt;&#13;\n</UILanguage>"),
        "{xml}"
    );
}

#[test]
fn a_character_that_xml_cannot_hold_fails() {
    for bad in ["\0", "\u{1b}", "\u{fffe}"] {
        let error = render(
            &vars_of(&[("TimeZoneName", bad)]),
            EndState::CustomerOobe,
            ADMIN,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "TimeZoneName holds a character that an XML file cannot hold"
        );
    }

    let password = format!("hunter2{}", '\u{7}');
    let admin = LocalAdmin {
        password: &password,
        ..ADMIN
    };
    let error = render(&Vars::new(), EndState::ReadyToUse, admin).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the local admin password holds a character that an XML file cannot hold"
    );
}

#[test]
fn no_output_holds_what_the_template_must_not_set() {
    const KEY: &str = "AAAAA-BBBBB-CCCCC-DDDDD-EEEEE";
    let vars = vars_of(&[
        ("ProductKey", KEY),
        ("AutoLogon", "true"),
        ("SkipMachineOOBE", "true"),
        ("SkipUserOOBE", "true"),
        ("AdminPassword", "an MDT password"),
    ]);

    for end_state in [EndState::ReadyToUse, EndState::CustomerOobe] {
        for vars in [&vars, &Vars::new()] {
            let xml = render(vars, end_state, ADMIN).expect("the template renders");
            for forbidden in [
                KEY,
                "ProductKey",
                "AutoLogon",
                "SkipMachineOOBE",
                "SkipUserOOBE",
                "an MDT password",
                "AdministratorPassword",
            ] {
                assert!(!xml.contains(forbidden), "{forbidden} in {xml}");
            }
            // The group of the local admin account is `Administrators`.
            assert!(
                !xml.replace("<Group>Administrators</Group>", "")
                    .contains("Administrator"),
                "{xml}"
            );
        }
    }
}

#[test]
fn the_local_admin_account_cannot_be_the_built_in_administrator() {
    for name in ["Administrator", "administrator"] {
        let admin = LocalAdmin { name, ..ADMIN };

        assert_eq!(
            render(&Vars::new(), EndState::ReadyToUse, admin),
            Err(UnattendError::BuiltInAdministrator)
        );
    }
}

#[test]
fn the_fixed_values_pass_the_check() {
    assert_eq!(check_oobe_vars(&Vars::new()), Ok(()));
    for name in HIDE {
        for value in ["true", "false", ""] {
            assert_eq!(check_oobe_vars(&vars_of(&[(name, value)])), Ok(()));
        }
    }
    for value in ["1", "2", "3", ""] {
        assert_eq!(
            check_oobe_vars(&vars_of(&[("ProtectYourPC", value)])),
            Ok(())
        );
    }
}

const HIDE: [&str; 5] = [
    "HideEULAPage",
    "HideLocalAccountScreen",
    "HideOEMRegistrationScreen",
    "HideOnlineAccountScreens",
    "HideWirelessSetupInOOBE",
];

/// `render` fails on the same values, because a step can set a variable after
/// the server's check.
#[test]
fn any_other_value_fails_with_the_variable_and_the_value() {
    let fails = |name: &str, value: &str, expected: String| {
        let vars = vars_of(&[(name, value)]);
        let error = check_oobe_vars(&vars).unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert_eq!(render(&vars, EndState::ReadyToUse, ADMIN), Err(error));
    };

    for name in HIDE {
        for value in ["True", "yes", "1", " true"] {
            fails(
                name,
                value,
                format!("`{name}` accepts only `true`, `false`, not {value:?}"),
            );
        }
    }
    for value in ["0", "4", "true", "3 "] {
        fails(
            "ProtectYourPC",
            value,
            format!("`ProtectYourPC` accepts only `1`, `2`, `3`, not {value:?}"),
        );
    }
}

#[test]
fn a_list_fails() {
    let mut vars = Vars::new();
    set(
        &mut vars,
        "HideEULAPage",
        vec!["true".to_owned()],
        Sensitivity::Plain,
    );

    assert_eq!(
        check_oobe_vars(&vars).unwrap_err().to_string(),
        "`HideEULAPage` holds a list, and the unattend file needs one text"
    );
}

/// The server's tests cover the rest of this check through a registration.
#[test]
fn an_end_state_or_join_profile_that_is_a_list_or_a_secret_fails_and_is_named() {
    for name in ["EndState", "JoinProfile"] {
        let mut vars = Vars::new();
        set(
            &mut vars,
            name,
            vec!["Workgroup".to_owned()],
            Sensitivity::Plain,
        );
        assert_eq!(
            check_deployment_vars(&vars, None).unwrap_err().to_string(),
            format!("`{name}` holds a list, and the unattend file needs one text")
        );

        let mut vars = Vars::new();
        set(&mut vars, name, "hunter2", Sensitivity::Secret);
        let error = check_deployment_vars(&vars, None).unwrap_err();
        assert!(!format!("{error} {error:?}").contains("hunter2"));
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn an_error_leaves_out_a_secret_value() {
    let mut vars = Vars::new();
    set(&mut vars, "ProtectYourPC", "hunter2", Sensitivity::Secret);
    let error = check_oobe_vars(&vars).unwrap_err();

    assert!(!format!("{error} {error:?}").contains("hunter2"));
    assert!(error.to_string().contains("ProtectYourPC"));
}

/// A sequence default can copy a secret into a plain variable through
/// `%Name%`. The quote is a character that the error text would escape.
#[test]
fn an_error_leaves_out_a_plain_value_that_holds_a_secret() {
    for name in [
        "EndState",
        "JoinProfile",
        "OSDComputerName",
        "HideEULAPage",
        "ProtectYourPC",
    ] {
        let mut vars = Vars::new();
        set(&mut vars, "AdminPassword", "hunter\"2", Sensitivity::Secret);
        set(&mut vars, name, "a hunter\"2 copy", Sensitivity::Plain);
        let error = check_deployment_vars(&vars, None).unwrap_err();

        assert!(!format!("{error} {error:?}").contains("hunter"), "{error}");
        assert!(error.to_string().contains(name));
    }
}

#[test]
fn the_built_in_template_has_a_valid_id() {
    let id: UnattendTemplateId = UnattendTemplateId::BUILT_IN.parse().expect("a valid ID");

    assert_eq!(id.as_str(), "standard");
}

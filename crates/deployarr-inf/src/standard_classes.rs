//! The standard device setup classes, from Microsoft's pages on the classes
//! [available to vendors] and [reserved for system use], as last updated on
//! 2026-06-13 and 2025-07-12.
//!
//! [available to vendors]: https://learn.microsoft.com/en-us/windows-hardware/drivers/install/system-defined-device-setup-classes-available-to-vendors
//! [reserved for system use]: https://learn.microsoft.com/en-us/windows-hardware/drivers/install/system-defined-device-setup-classes-reserved-for-system-use

use uuid::{Uuid, uuid};

/// The name of the standard class with this GUID.
pub(crate) fn name(guid: Uuid) -> Option<&'static str> {
    STANDARD_CLASSES
        .iter()
        .find(|(class_guid, _)| *class_guid == guid)
        .map(|(_, name)| *name)
}

/// The GUID and the name of each class, sorted by name.
const STANDARD_CLASSES: &[(Uuid, &str)] = &[
    (uuid!("6bdd1fc1-810f-11d0-bec7-08002be2092f"), "1394"),
    (uuid!("66f250d6-7801-4a64-b139-eea80a450b24"), "1394Debug"),
    (uuid!("7ebefbc0-3200-11d2-b4c2-00a0c9697d07"), "61883"),
    (uuid!("4d36e964-e325-11ce-bfc1-08002be10318"), "Adapter"),
    (uuid!("d45b1c18-c8fa-11d1-9f77-0000f805f530"), "APMSupport"),
    (
        uuid!("c166523c-fe0c-4a94-a586-f1a80cfbbf3e"),
        "AudioEndpoint",
    ),
    (
        uuid!("5989fce8-9cd0-467d-8a6a-5419e31529d4"),
        "AudioProcessingObject",
    ),
    (uuid!("c06ff265-ae09-48f0-812c-16753d7cba83"), "AVC"),
    (uuid!("72631e54-78a4-11d0-bcf7-00aa00b7b32a"), "Battery"),
    (uuid!("53d29ef7-377c-4d14-864b-eb3a85769359"), "Biometric"),
    (uuid!("e0cbf06c-cd8b-4647-bb8a-263b43f0f974"), "Bluetooth"),
    (uuid!("ca3e7ab9-b4c3-4ae6-8251-579ef933890f"), "Camera"),
    (uuid!("4d36e965-e325-11ce-bfc1-08002be10318"), "CDROM"),
    (uuid!("4d36e966-e325-11ce-bfc1-08002be10318"), "Computer"),
    (uuid!("6bdd1fc2-810f-11d0-bec7-08002be2092f"), "Decoder"),
    (uuid!("4d36e967-e325-11ce-bfc1-08002be10318"), "DiskDrive"),
    (uuid!("4d36e968-e325-11ce-bfc1-08002be10318"), "Display"),
    (uuid!("48721b56-6795-11d2-b1a8-0080c72e74a2"), "Dot4"),
    (uuid!("49ce6ac8-6f86-11d2-b1e5-0080c72e74a2"), "Dot4Print"),
    (uuid!("c459df55-db08-11d1-b009-00a0c9081ff6"), "Enum1394"),
    (uuid!("e2f84ce7-8efa-411c-aa69-97454ca4cb57"), "Extension"),
    (uuid!("4d36e969-e325-11ce-bfc1-08002be10318"), "FDC"),
    (uuid!("4d36e980-e325-11ce-bfc1-08002be10318"), "FloppyDisk"),
    (uuid!("4d36e96a-e325-11ce-bfc1-08002be10318"), "HDC"),
    (uuid!("745a17a0-74d3-11d0-b6fe-00a0c90f57da"), "HIDClass"),
    (uuid!("6bdd1fc6-810f-11d0-bec7-08002be2092f"), "Image"),
    (uuid!("6bdd1fc5-810f-11d0-bec7-08002be2092f"), "Infrared"),
    (uuid!("4d36e96b-e325-11ce-bfc1-08002be10318"), "Keyboard"),
    (
        uuid!("8ecc055d-047f-11d1-a537-0000f8753ed1"),
        "LegacyDriver",
    ),
    (uuid!("4d36e96c-e325-11ce-bfc1-08002be10318"), "Media"),
    (
        uuid!("ce5939ae-ebde-11d0-b181-0000f8753ec4"),
        "MediumChanger",
    ),
    (uuid!("4d36e96d-e325-11ce-bfc1-08002be10318"), "Modem"),
    (uuid!("4d36e96e-e325-11ce-bfc1-08002be10318"), "Monitor"),
    (uuid!("4d36e96f-e325-11ce-bfc1-08002be10318"), "Mouse"),
    (uuid!("4d36e970-e325-11ce-bfc1-08002be10318"), "MTD"),
    (
        uuid!("4d36e971-e325-11ce-bfc1-08002be10318"),
        "Multifunction",
    ),
    (
        uuid!("50906cb8-ba12-11d1-bf5d-0000f805f530"),
        "MultiportSerial",
    ),
    (uuid!("4d36e972-e325-11ce-bfc1-08002be10318"), "Net"),
    (uuid!("4d36e973-e325-11ce-bfc1-08002be10318"), "NetClient"),
    (uuid!("4d36e974-e325-11ce-bfc1-08002be10318"), "NetService"),
    (uuid!("4d36e975-e325-11ce-bfc1-08002be10318"), "NetTrans"),
    (uuid!("4d36e976-e325-11ce-bfc1-08002be10318"), "NoDriver"),
    (uuid!("75416e63-5912-4dfa-ae8f-3efaccaffb14"), "NvmeDisk"),
    (uuid!("4d36e977-e325-11ce-bfc1-08002be10318"), "PCMCIA"),
    (uuid!("4658ee7e-f050-11d1-b6bd-00c04fa372a7"), "PNPPrinters"),
    (uuid!("4d36e978-e325-11ce-bfc1-08002be10318"), "Ports"),
    (uuid!("4d36e979-e325-11ce-bfc1-08002be10318"), "Printer"),
    (
        uuid!("4d36e97a-e325-11ce-bfc1-08002be10318"),
        "PrinterUpgrade",
    ),
    (uuid!("1ed2bbf9-11f0-4084-b21f-ad83a8e6dcdc"), "PrintQueue"),
    (uuid!("50127dc3-0f36-415e-a6cc-4cb3be910b65"), "Processor"),
    (uuid!("d48179be-ec20-11d1-b6b8-00c04fa372a7"), "SBP2"),
    (uuid!("4d36e97b-e325-11ce-bfc1-08002be10318"), "SCSIAdapter"),
    (
        uuid!("268c95a1-edfe-11d3-95c3-0010dc4050a5"),
        "SecurityAccelerator",
    ),
    (
        uuid!("d94ee5d8-d189-4994-83d2-f68d7d41b0e6"),
        "Securitydevices",
    ),
    (uuid!("5175d334-c371-4806-b3ba-71fd53c9258d"), "Sensor"),
    (
        uuid!("50dd5230-ba8a-11d1-bf5d-0000f805f530"),
        "SmartCardReader",
    ),
    (
        uuid!("5c4c3332-344d-483c-8739-259e934c9cc8"),
        "SoftwareComponent",
    ),
    (
        uuid!("62f9c741-b25a-46ce-b54c-9bccce08b6f2"),
        "SoftwareDevice",
    ),
    (uuid!("4d36e97c-e325-11ce-bfc1-08002be10318"), "Sound"),
    (uuid!("4d36e97d-e325-11ce-bfc1-08002be10318"), "System"),
    (uuid!("6d807884-7d21-11cf-801c-08002be10318"), "TapeDrive"),
    (uuid!("e6f1aa1c-7f3b-4473-b2e8-c97d8ac71d53"), "UCM"),
    (uuid!("4d36e97e-e325-11ce-bfc1-08002be10318"), "Unknown"),
    (uuid!("36fc9e60-c465-11cf-8056-444553540000"), "USB"),
    (uuid!("88bae032-5a81-49f0-bc3d-a4ff138216d6"), "USBDevice"),
    (uuid!("71a27cdd-812a-11d0-bec7-08002be2092f"), "Volume"),
    (
        uuid!("533c5b84-ec70-11d2-9505-00c04f79deaf"),
        "VolumeSnapshot",
    ),
    (uuid!("25dbce51-6c8f-4a72-8a6d-b54c2b4fc835"), "WCEUSBS"),
    (uuid!("eec5ad98-8080-425f-922a-dabf3de3f69a"), "WPD"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_guid_and_no_name_is_listed_twice() {
        for (at, (guid, name)) in STANDARD_CLASSES.iter().enumerate() {
            for (other_guid, other_name) in &STANDARD_CLASSES[at + 1..] {
                assert_ne!(guid, other_guid);
                assert!(!name.eq_ignore_ascii_case(other_name), "{name}");
            }
        }
    }
}

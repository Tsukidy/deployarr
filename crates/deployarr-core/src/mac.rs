//! A network adapter's MAC address, as the pre-staged records and the PXE
//! settings name one.

use alloc::string::String;
use core::fmt;
use core::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::lookup::{IdentityFact, IdentityKind};

/// A network adapter's MAC address that can name one PC.
///
/// It reads six pairs of hex digits split by `:` or by `-`, in either case,
/// such as `00:15:5d:01:02:03` or `00-15-5D-01-02-03`. It writes them in
/// upper case split by `:`, such as `00:15:5D:01:02:03`. It refuses a value
/// that [`IdentityFact::is_placeholder`] calls a placeholder, such as
/// `00:00:00:00:00:00`, because two PCs could share it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacAddress([u8; 6]);

/// Why text is not a [`MacAddress`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacAddressError {
    /// The text is blank or a known placeholder.
    Placeholder,
    /// The text is not six pairs of hex digits split by `:` or `-`.
    Format,
}

impl fmt::Display for MacAddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Placeholder => {
                "the MAC address is blank or a placeholder that two PCs could share"
            }
            Self::Format => {
                "a MAC address is six pairs of hex digits split by `:` or `-`, such as `00:15:5D:01:02:03`"
            }
        })
    }
}

impl core::error::Error for MacAddressError {}

impl FromStr for MacAddress {
    type Err = MacAddressError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let fact = IdentityFact {
            kind: IdentityKind::Mac,
            value: text.into(),
        };
        if fact.is_placeholder() {
            return Err(MacAddressError::Placeholder);
        }
        let separator = match text.as_bytes().get(2) {
            Some(b':') => ':',
            Some(b'-') => '-',
            _ => return Err(MacAddressError::Format),
        };
        let mut bytes = [0; 6];
        let mut pairs = text.split(separator);
        for byte in &mut bytes {
            let pair = pairs.next().ok_or(MacAddressError::Format)?;
            if pair.len() != 2 || !pair.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return Err(MacAddressError::Format);
            }
            *byte = u8::from_str_radix(pair, 16).map_err(|_| MacAddressError::Format)?;
        }
        if pairs.next().is_some() {
            return Err(MacAddressError::Format);
        }
        Ok(Self(bytes))
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

impl Serialize for MacAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for MacAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_address_reads_either_separator_and_case_and_writes_one_form() {
        for text in [
            "00:15:5d:01:02:03",
            "00-15-5D-01-02-03",
            "00:15:5D:01:02:03",
        ] {
            let mac: MacAddress = text.parse().unwrap();
            assert_eq!(mac.to_string(), "00:15:5D:01:02:03", "{text}");
        }
    }

    #[test]
    fn a_mac_address_refuses_a_placeholder_and_a_bad_form() {
        for text in [
            "",
            "  ",
            "00:00:00:00:00:00",
            "FF-FF-FF-FF-FF-FF",
            "ff:ff:ff:ff:ff:ff",
        ] {
            assert_eq!(
                text.parse::<MacAddress>(),
                Err(MacAddressError::Placeholder),
                "{text:?}"
            );
        }
        for text in [
            "00155D010203",
            "00:15:5D:01:02",
            "00:15:5D:01:02:03:04",
            "00:15-5D:01:02:03",
            "00:15:5D:01:02:0G",
            "0:15:5D:01:02:033",
            "+0:15:5D:01:02:03",
            " 00:15:5D:01:02:03",
        ] {
            assert_eq!(
                text.parse::<MacAddress>(),
                Err(MacAddressError::Format),
                "{text:?}"
            );
        }
    }
}

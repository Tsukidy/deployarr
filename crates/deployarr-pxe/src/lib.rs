//! The PXE service: the proxyDHCP rules and the TFTP server.
//!
//! `docs/architecture/pxe.md#pxe` holds the rules.

#![forbid(unsafe_code)]

pub mod bcd;
pub mod dhcp;
pub mod interface;
pub mod tftp;

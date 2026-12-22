//! Tests of the variable channel's pipe on the Windows that runs them. CI
//! runs them on its Windows job. `tests/var.rs` runs `var get` and `var set`
//! through the channel.

use std::collections::BTreeSet;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
    GetSecurityDescriptorControl, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
};

use super::{
    Address, LOCAL_SYSTEM, LocalMemory, Server, event, handle, pipe_sddl, process_user_sid,
    sid_text,
};

/// The type of an access-allowed ACE. The `windows` crate defines
/// `ACCESS_ALLOWED_ACE_TYPE` under a feature that the agent does not enable.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// The SID of Everyone.
const EVERYONE: &str = "S-1-1-0";

/// The SID of the anonymous logon.
const ANONYMOUS: &str = "S-1-5-7";

/// Reads the DACL of an open channel's pipe back from Windows. Returns
/// whether the DACL is protected, and the SID of each ACE in order.
fn pipe_dacl(server: &Server<'_>) -> (bool, Vec<String>) {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the pipe is open with read access, which holds `READ_CONTROL`,
    // and both pointers are valid places for the results.
    let status = unsafe {
        GetSecurityInfo(
            handle(&server.pipe),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&raw mut dacl),
            None,
            Some(&raw mut descriptor),
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "read the pipe's DACL");
    // `dacl` points into the descriptor, so the descriptor stays until the
    // end.
    let _descriptor = LocalMemory(descriptor.0);
    let mut control = 0_u16;
    let mut revision = 0_u32;
    // SAFETY: `descriptor` is the valid descriptor that the call returned,
    // and both pointers are valid places for the results.
    unsafe { GetSecurityDescriptorControl(descriptor, &raw mut control, &raw mut revision) }
        .expect("read the descriptor's control bits");
    assert!(
        !dacl.is_null(),
        "the pipe has no DACL, which lets everyone in"
    );
    // SAFETY: `dacl` points to the valid ACL in the descriptor.
    let count = unsafe { (*dacl).AceCount };
    let mut sids = Vec::new();
    for index in 0..count {
        let mut ace = std::ptr::null_mut();
        // SAFETY: `dacl` is valid, the index is below its ACE count, and
        // `ace` is a valid place for the result.
        unsafe { GetAce(dacl, u32::from(index), &raw mut ace) }.expect("read the ACE");
        // SAFETY: every ACE starts with a header.
        let header = unsafe { ace.cast::<ACE_HEADER>().read() };
        assert_eq!(
            header.AceType, ACCESS_ALLOWED_ACE_TYPE,
            "ACE {index} is not an access-allowed ACE"
        );
        // SAFETY: an access-allowed ACE is an `ACCESS_ALLOWED_ACE`, and its
        // SID starts at `SidStart`, inside the ACE.
        let sid = PSID(unsafe { &raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart }.cast());
        // SAFETY: the SID is valid and lies in the descriptor, which is
        // still alive.
        sids.push(unsafe { sid_text(sid) }.expect("the SID converts to text"));
    }
    (control & SE_DACL_PROTECTED.0 != 0, sids)
}

#[test]
fn only_the_agents_account_and_local_system_can_open_the_pipe() {
    let stop = event().expect("the stop event opens");
    let server = Server::open(&Address::unique(), &stop).expect("the channel opens");

    let (protected, sids) = pipe_dacl(&server);

    assert!(protected, "the pipe's DACL is not protected");
    let user = process_user_sid().expect("read the agent's user SID");
    let expected = BTreeSet::from([user.as_str(), LOCAL_SYSTEM]);
    let found: BTreeSet<&str> = sids.iter().map(String::as_str).collect();
    assert_eq!(found, expected, "the ACEs' SIDs");
    assert_eq!(sids.len(), expected.len(), "one ACE for each SID: {sids:?}");
    assert!(!found.contains(EVERYONE), "{sids:?}");
    assert!(!found.contains(ANONYMOUS), "{sids:?}");
}

#[test]
fn local_system_gets_one_ace() {
    assert_eq!(pipe_sddl(LOCAL_SYSTEM), "D:P(A;;GA;;;S-1-5-18)");
    assert_eq!(
        pipe_sddl("S-1-5-21-1-2-3-500"),
        "D:P(A;;GA;;;S-1-5-21-1-2-3-500)(A;;GA;;;S-1-5-18)"
    );
}

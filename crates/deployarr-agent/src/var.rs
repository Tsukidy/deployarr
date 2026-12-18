//! The channel through which a step's processes read and set task sequence
//! variables, with `deployarr-agent var get` and `deployarr-agent var set`.
//!
//! [`serve`] opens a channel for one `RunCommand` or `RunPowerShell` step and
//! closes it when the step ends. The channel is a named pipe that rejects
//! remote clients. Its address is a pipe name that no other step shares, and
//! it reaches the step's processes in the [`ADDRESS_VAR`] environment
//! variable. [`run_cli`] is the client that the two commands run.
//!
//! Each connection carries one request and one response. A request is a
//! byte, `GET` or `SET`, then for `SET` a byte, `PLAIN` or `SECRET`, then
//! the name, then for `SET` the value. A response is a byte, `ANSWERED` or
//! `REFUSED`, then the value that `var get` asked for, empty text for
//! `var set`, or the reason for a refusal. Each text is a little-endian
//! `u32` byte count and then that many bytes of UTF-8.
//!
//! `docs/architecture/agent.md#agent` and
//! `docs/architecture/task-sequence-engine.md#variables` hold the rules.
//!
//! No error or message holds a variable's value, because a value can be a
//! secret.

use std::ffi::{OsString, c_void};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_core::store::{ReadOnlyError, Sensitivity, Value};
use deployarr_core::variable::VarName;
use deployarr_engine::StepVars;
use windows::Win32::Foundation::{
    E_FAIL, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
    LocalFree, WAIT_EVENT, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent, WaitForMultipleObjects,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

#[cfg(test)]
mod tests;

/// The environment variable that gives a step's processes the address of
/// the step's channel.
pub const ADDRESS_VAR: &str = "DEPLOYARR_VAR_CHANNEL";

/// What every channel's address starts with.
const ADDRESS_PREFIX: &str = r"\\.\pipe\deployarr-var-";

/// A request to read a variable.
const GET: u8 = 1;
/// A request to set a variable.
const SET: u8 = 2;
/// The agent did what the request asked.
const ANSWERED: u8 = 0;
/// The agent refused the request, and the text says why.
const REFUSED: u8 = 1;
/// A `SET` request that keeps the variable's sensitivity.
const PLAIN: u8 = 0;
/// A `SET` request that marks the variable secret.
const SECRET: u8 = 1;

/// The longest text a request can hold, in bytes. A command line holds at
/// most 32,767 UTF-16 units, so no `var set` with the value as an argument
/// comes near it. `var set <name> -` refuses longer standard input before it
/// sends a request. The limit keeps a process that is not the client from
/// making the agent hold an endless request.
const MAX_REQUEST_TEXT: usize = 1 << 20;

/// The pipe's buffer size in each direction, and the most the server reads
/// at once.
const BUFFER: usize = 64 * 1024;

/// How long the client waits for a busy channel before it tries again, in
/// milliseconds.
const BUSY_WAIT_MS: u32 = 1000;

/// The SID of LocalSystem, the account that the agent's service runs as.
const LOCAL_SYSTEM: &str = "S-1-5-18";

const USAGE: &str =
    "usage: deployarr-agent var get <name>\n       deployarr-agent var set [--secret] <name> <value>
       deployarr-agent var set [--secret] <name> -

With `-`, `var set` reads the value from standard input and removes one line
ending at its end. `--secret` marks the variable secret.";

/// The address of an open channel: the name of its pipe.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address(String);

impl Address {
    /// A pipe name that no other channel of this agent run uses, and that
    /// no other run of the agent is likely to reuse.
    fn unique() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        Self(format!(
            "{ADDRESS_PREFIX}{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the channel was doing when a Windows call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Open,
    Serve,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open the step's variable channel",
            Self::Serve => "serve the step's variable channel",
        })
    }
}

/// A Windows call failed, so the channel did not open, or it stopped
/// answering while the step ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelError {
    pub stage: Stage,
    pub error: windows::core::Error,
}

impl ChannelError {
    /// The error's HRESULT, which the step can fail with. It is never 0.
    pub fn code(&self) -> i32 {
        match self.error.code().0 {
            0 => E_FAIL.0,
            code => code,
        }
    }
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { stage, error } = self;
        write!(f, "could not {stage}: {error}")
    }
}

impl std::error::Error for ChannelError {}

/// Opens a channel to `vars`, runs `step` with its address, and closes the
/// channel when `step` returns.
///
/// `step` starts the step's process with the address in [`ADDRESS_VAR`],
/// such as through [`crate::process::run_command`], and returns when the
/// step's own process exits. It runs on another thread, while the channel
/// answers on this one, so `var get` and `var set` see and change `vars` at
/// once. A value that `var set` sets records the step as its source.
///
/// Once this returns, the pipe is closed, and a client that uses the old
/// address fails. A process that the step left running can no longer read or
/// set variables.
///
/// # Errors
///
/// A [`ChannelError`] when the channel cannot open, and then `step` does not
/// run. Also when a Windows call fails while the channel answers. Then
/// `step` has run, but a `var get` or `var set` that it made may have failed.
pub fn serve<R: Send>(
    vars: &mut StepVars<'_>,
    step: impl FnOnce(&Address) -> R + Send,
) -> Result<R, ChannelError> {
    let address = Address::unique();
    let stop = event().map_err(|error| ChannelError {
        stage: Stage::Open,
        error,
    })?;
    let server = Server::open(&address, &stop)?;
    std::thread::scope(|scope| {
        let stepping = scope.spawn(|| {
            // Stops the server even when `step` panics.
            let _stop = StopOnDrop(&stop);
            step(&address)
        });
        // The server closes the pipe when it stops, even when it fails while
        // the step still runs. Then a client fails at once instead of
        // waiting for an answer that never comes.
        let served = server.run(vars);
        match stepping.join() {
            Ok(result) => served.map(|()| result),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// Sets the stop event when it drops.
struct StopOnDrop<'a>(&'a OwnedHandle);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        // SAFETY: the event is open. `SetEvent` fails only for a handle that
        // is not an open event, so there is no error to handle.
        let _ = unsafe { SetEvent(handle(self.0)) };
    }
}

/// The server end of one channel.
struct Server<'a> {
    pipe: OwnedHandle,
    /// The event that each overlapped call on the pipe signals.
    io: OwnedHandle,
    /// The event that [`StopOnDrop`] sets when the step ends.
    stop: &'a OwnedHandle,
}

/// Why the server stopped answering one client.
enum Halt {
    /// The client went away or sent a request that the server cannot read.
    /// The server goes on with the next client.
    Client,
    /// The step ended.
    Stopped,
    /// A Windows call failed.
    Failed(windows::core::Error),
}

/// A request, as the client sent it.
enum Request {
    Get {
        name: Vec<u8>,
    },
    Set {
        sensitivity: Sensitivity,
        name: Vec<u8>,
        value: Vec<u8>,
    },
}

impl<'a> Server<'a> {
    fn open(address: &Address, stop: &'a OwnedHandle) -> Result<Self, ChannelError> {
        let fail = |error| ChannelError {
            stage: Stage::Open,
            error,
        };
        let name = HSTRING::from(address.as_str());
        let buffer = u32::try_from(BUFFER).expect("the buffer size fits in a u32");
        let descriptor = pipe_security().map_err(fail)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>())
                .expect("the structure's size fits in a u32"),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `name` is a NUL-terminated string, and `attributes` and the
        // descriptor it points to outlive the call.
        //
        // The first instance flag makes the call fail if any process already
        // made a pipe with this name, and one instance means that no other
        // process can add one. So every client that opens the name reaches
        // this server. The descriptor lets only the agent's account and
        // LocalSystem open it, so no other account can hold that instance.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                buffer,
                buffer,
                0,
                Some(&raw const attributes),
            )
        };
        if pipe.is_invalid() {
            return Err(fail(windows::core::Error::from_thread()));
        }
        // SAFETY: `CreateNamedPipeW` succeeded, so the handle is open, and
        // nothing else owns it.
        let pipe = unsafe { OwnedHandle::from_raw_handle(pipe.0) };
        Ok(Self {
            pipe,
            io: event().map_err(fail)?,
            stop,
        })
    }

    /// Answers clients one at a time until the stop event is set, and then
    /// closes the pipe.
    fn run(self, vars: &mut StepVars<'_>) -> Result<(), ChannelError> {
        loop {
            match self.connect().and_then(|()| self.answer(vars)) {
                Ok(()) | Err(Halt::Client) => {}
                Err(Halt::Stopped) => return Ok(()),
                Err(Halt::Failed(error)) => {
                    return Err(ChannelError {
                        stage: Stage::Serve,
                        error,
                    });
                }
            }
            // SAFETY: the pipe is open.
            unsafe { DisconnectNamedPipe(handle(&self.pipe)) }.map_err(|error| ChannelError {
                stage: Stage::Serve,
                error,
            })?;
        }
    }

    /// Waits for a client to connect.
    fn connect(&self) -> Result<(), Halt> {
        // SAFETY: the pipe is open, and `io` keeps the overlapped structure
        // in place until the call completes.
        match self
            .io(|overlapped| unsafe { ConnectNamedPipe(handle(&self.pipe), Some(overlapped)) })?
        {
            Ok(_) => Ok(()),
            // A client connected before the call.
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => Ok(()),
            // A client connected and closed its end before the call.
            Err(error) if error.code() == ERROR_NO_DATA.to_hresult() => Err(Halt::Client),
            Err(error) => Err(Halt::Failed(error)),
        }
    }

    /// Reads one request, answers it, and waits for the client to close its
    /// end.
    fn answer(&self, vars: &mut StepVars<'_>) -> Result<(), Halt> {
        let response = match self.read_request()? {
            Some(request) => respond(request, vars),
            None => Err("the agent does not know this request".to_owned()),
        };
        self.write_all(&encode_response(&response))?;
        // Disconnecting discards what the client has not read yet, so the
        // server waits for the client to close its end first. The read ends
        // then with an error, or when the client sends more than its request.
        // Either way the client is done.
        let mut byte = [0_u8; 1];
        // SAFETY: the pipe is open, and `io` keeps `byte` and the overlapped
        // structure in place until the call completes.
        let _ = self.io(|overlapped| unsafe {
            ReadFile(
                handle(&self.pipe),
                Some(&mut byte[..]),
                None,
                Some(overlapped),
            )
        })?;
        Ok(())
    }

    /// Reads a request. `None` means that its first byte names no request.
    fn read_request(&self) -> Result<Option<Request>, Halt> {
        let kind = self.read_exact(1)?[0];
        let request = match kind {
            GET => Request::Get {
                name: self.read_text()?,
            },
            SET => {
                let sensitivity = match self.read_exact(1)?[0] {
                    PLAIN => Sensitivity::Plain,
                    SECRET => Sensitivity::Secret,
                    _ => return Ok(None),
                };
                Request::Set {
                    sensitivity,
                    name: self.read_text()?,
                    value: self.read_text()?,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(request))
    }

    /// Reads a byte count and then that many bytes.
    fn read_text(&self) -> Result<Vec<u8>, Halt> {
        let count = self.read_exact(4)?;
        let count = u32::from_le_bytes(count.try_into().expect("four bytes"));
        let count = usize::try_from(count).map_err(|_| Halt::Client)?;
        if count > MAX_REQUEST_TEXT {
            return Err(Halt::Client);
        }
        self.read_exact(count)
    }

    /// Reads exactly `count` bytes. The buffer grows only as bytes arrive.
    fn read_exact(&self, count: usize) -> Result<Vec<u8>, Halt> {
        let mut data = Vec::new();
        let mut chunk = vec![0_u8; count.min(BUFFER)];
        while data.len() < count {
            let want = (count - data.len()).min(chunk.len());
            let slice = &mut chunk[..want];
            // SAFETY: the pipe is open, and `io` keeps `slice` and the
            // overlapped structure in place until the call completes.
            let read = self.io(|overlapped| unsafe {
                ReadFile(handle(&self.pipe), Some(slice), None, Some(overlapped))
            })?;
            // A failed read means that the client closed its end.
            let read = match read {
                Ok(read) if read > 0 => read as usize,
                _ => return Err(Halt::Client),
            };
            data.extend_from_slice(&chunk[..read]);
        }
        Ok(data)
    }

    fn write_all(&self, mut data: &[u8]) -> Result<(), Halt> {
        while !data.is_empty() {
            let slice = &data[..data.len().min(BUFFER)];
            // SAFETY: the pipe is open, and `io` keeps `slice` and the
            // overlapped structure in place until the call completes.
            let written = self.io(|overlapped| unsafe {
                WriteFile(handle(&self.pipe), Some(slice), None, Some(overlapped))
            })?;
            match written {
                Ok(written) if written > 0 => data = &data[written as usize..],
                _ => return Err(Halt::Client),
            }
        }
        Ok(())
    }

    /// Starts one overlapped call on the pipe with `start` and waits until it
    /// completes or the stop event is set.
    ///
    /// When the stop event comes first, it cancels the call. It returns only
    /// after the call has completed or been canceled, so the buffer and the
    /// overlapped structure stay valid for as long as Windows uses them.
    /// Returns the call's byte count, or its error.
    fn io(
        &self,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> Result<windows::core::Result<u32>, Halt> {
        let mut overlapped = OVERLAPPED {
            hEvent: handle(&self.io),
            ..OVERLAPPED::default()
        };
        match start(&raw mut overlapped) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_IO_PENDING.to_hresult() => {}
            // The call did not start, so Windows does not use the buffer.
            Err(error) => return Ok(Err(error)),
        }
        // SAFETY: both events are open.
        let waited = unsafe {
            WaitForMultipleObjects(&[handle(&self.io), handle(self.stop)], false, INFINITE)
        };
        let wait_error = windows::core::Error::from_thread();
        if waited != WAIT_OBJECT_0 {
            // SAFETY: the pipe is open, and `overlapped` names the call. The
            // call fails when the call has already completed, and the wait
            // below covers both cases.
            let _ = unsafe { CancelIoEx(handle(&self.pipe), Some(&raw const overlapped)) };
        }
        let mut count = 0_u32;
        // SAFETY: the pipe is open, and `overlapped` names a call that has
        // started. Waiting returns once it has completed or been canceled.
        let result = unsafe {
            GetOverlappedResult(
                handle(&self.pipe),
                &raw const overlapped,
                &raw mut count,
                true,
            )
        }
        .map(|()| count);
        match waited {
            WAIT_OBJECT_0 => Ok(result),
            WAIT_EVENT(1) => Err(Halt::Stopped),
            _ => Err(Halt::Failed(wait_error)),
        }
    }
}

/// A manual-reset event that starts unset.
fn event() -> windows::core::Result<OwnedHandle> {
    // SAFETY: the call needs no input.
    let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
    // SAFETY: `CreateEventW` succeeded, so the handle is open, and nothing
    // else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(event.0) })
}

fn handle(owned: &OwnedHandle) -> HANDLE {
    HANDLE(owned.as_raw_handle())
}

/// Memory that Windows allocated with `LocalAlloc`. Dropping it frees it.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: Windows allocated the memory with `LocalAlloc`, and nothing
        // else frees it. `LocalFree` returns the handle only when it fails,
        // and then there is nothing to do.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// The pipe's security descriptor, in SDDL, for the agent's account `user`.
///
/// The DACL is protected, so it inherits nothing, and it allows full access
/// only to `user` and LocalSystem. Everyone, the anonymous logon, and every
/// other account get no access, where the default descriptor of
/// `CreateNamedPipeW` gives Everyone and the anonymous logon read access.
fn pipe_sddl(user: &str) -> String {
    if user == LOCAL_SYSTEM {
        format!("D:P(A;;GA;;;{LOCAL_SYSTEM})")
    } else {
        format!("D:P(A;;GA;;;{user})(A;;GA;;;{LOCAL_SYSTEM})")
    }
}

/// The pipe's security descriptor, which [`pipe_sddl`] describes.
fn pipe_security() -> windows::core::Result<LocalMemory> {
    let sddl = HSTRING::from(pipe_sddl(&process_user_sid()?));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is a NUL-terminated string that outlives the call, and
    // `descriptor` is a valid place for the result.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }?;
    Ok(LocalMemory(descriptor.0))
}

/// The user SID of the agent process's token, as text. A step's processes
/// run under the same token, so they have the same user SID.
fn process_user_sid() -> windows::core::Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: the process handle is the pseudo handle of this process, and
    // `token` is a valid place for the opened token.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }?;
    // SAFETY: `OpenProcessToken` succeeded, so the handle is open, and
    // nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut size = 0_u32;
    // SAFETY: the token is open with `TOKEN_QUERY`. With no buffer, the call
    // fails and gives the size it needs in `size`.
    let _ = unsafe { GetTokenInformation(handle(&token), TokenUser, None, 0, &raw mut size) };
    // `u64` items keep the `TOKEN_USER` at the start aligned.
    let mut buffer = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the token is open with `TOKEN_QUERY`, and `buffer` holds at
    // least `size` bytes.
    unsafe {
        GetTokenInformation(
            handle(&token),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &raw mut size,
        )
    }?;
    // SAFETY: the call succeeded, so the buffer starts with a `TOKEN_USER`,
    // and its SID lies in the buffer, which outlives this use.
    let user = unsafe { buffer.as_ptr().cast::<TOKEN_USER>().read() };
    // SAFETY: the SID is valid and lies in `buffer`, which is still alive.
    unsafe { sid_text(user.User.Sid) }
}

/// The text form of `sid`, such as `S-1-5-18`.
///
/// # Safety
///
/// `sid` points to a valid SID.
unsafe fn sid_text(sid: PSID) -> windows::core::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the caller passes a valid SID, and `text` is a valid place for
    // the result.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }?;
    let _free = LocalMemory(text.0.cast());
    // SAFETY: the call succeeded, so `text` is a NUL-terminated string.
    unsafe { text.to_string() }.map_err(|_| E_FAIL.into())
}

/// Does what `request` asks. The text is the value that `var get` asked for,
/// or the reason for a refusal. Neither reason holds a value.
///
/// `var get` reads through [`StepVars::read`], so a step from an add-on's
/// expansion gets a refusal for a secret that the host holds.
fn respond(request: Request, vars: &mut StepVars<'_>) -> Result<String, String> {
    match request {
        Request::Get { name } => {
            let name = parse_name(name)?;
            let var = vars.read(&name).map_err(|error| error.to_string())?;
            match var.map(|var| var.value()) {
                None => Err(format!("`{name}` is not set")),
                Some(Value::Scalar(value)) => Ok(value.clone()),
                Some(Value::List(_)) => Err(format!(
                    "`{name}` holds a list, and `var get` prints only a single value"
                )),
            }
        }
        Request::Set {
            sensitivity,
            name,
            value,
        } => {
            let name = parse_name(name)?;
            let value =
                String::from_utf8(value).map_err(|_| "the value is not valid UTF-8".to_owned())?;
            // The store keeps a secret variable secret, whatever the request
            // says.
            vars.set(name, value, sensitivity)
                .map_err(|error: ReadOnlyError| error.to_string())?;
            Ok(String::new())
        }
    }
}

fn parse_name(name: Vec<u8>) -> Result<VarName, String> {
    String::from_utf8(name)
        .map_err(|_| "the variable name is not valid UTF-8".to_owned())?
        .parse()
        .map_err(|error| format!("{error}"))
}

fn encode_response(response: &Result<String, String>) -> Vec<u8> {
    let (status, text) = match response {
        Ok(value) => (ANSWERED, value.as_str()),
        Err(reason) => (REFUSED, reason.as_str()),
    };
    let mut data = vec![status];
    if push_text(&mut data, text).is_none() {
        data = vec![REFUSED];
        push_text(&mut data, "the value is too long for the variable channel")
            .expect("the message fits");
    }
    data
}

/// Appends `text` with its byte count. `None` when the count does not fit in
/// a `u32`.
fn push_text(data: &mut Vec<u8>, text: &str) -> Option<()> {
    let count = u32::try_from(text.len()).ok()?;
    data.extend(count.to_le_bytes());
    data.extend(text.as_bytes());
    Some(())
}

/// Why `var get` or `var set` failed.
#[derive(Debug)]
pub enum ClientError {
    /// [`ADDRESS_VAR`] is not set.
    NoAddress,
    /// [`ADDRESS_VAR`] does not name a channel.
    BadAddress,
    /// No channel has the address, because its step has ended.
    Closed,
    /// The request is too long for the channel.
    TooLong,
    /// `var set <name> -` could not read its standard input.
    Stdin(io::Error),
    /// `var set <name> -` read standard input that is not valid UTF-8.
    StdinNotUtf8,
    /// The channel failed, or the agent closed it before it answered.
    Io(io::Error),
    /// The agent sent a response that the client cannot read.
    BadResponse,
    /// The agent refused the request, for this reason.
    Refused(String),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAddress => write!(
                f,
                "`{ADDRESS_VAR}` is not set. Only the processes of a running `RunCommand` or `RunPowerShell` step can read and set variables"
            ),
            Self::BadAddress => write!(f, "`{ADDRESS_VAR}` does not name a variable channel"),
            Self::Closed => write!(
                f,
                "the variable channel that `{ADDRESS_VAR}` names is closed. A step's channel closes when the step ends"
            ),
            Self::TooLong => f.write_str("the request is too long for the variable channel"),
            Self::Stdin(error) => write!(f, "could not read standard input: {error}"),
            Self::StdinNotUtf8 => f.write_str("standard input is not valid UTF-8"),
            Self::Io(error) => write!(f, "the variable channel failed: {error}"),
            Self::BadResponse => f.write_str("the agent sent a response that is not valid"),
            Self::Refused(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for ClientError {}

/// Reads the variable `name` through the channel that [`ADDRESS_VAR`]
/// names.
///
/// # Errors
///
/// A [`ClientError`] when the channel cannot be reached, or when the agent
/// refuses, such as for a name that is not set or that holds a list.
pub fn get(name: &str) -> Result<String, ClientError> {
    let mut request = vec![GET];
    push_text(&mut request, name).ok_or(ClientError::TooLong)?;
    call(&request)
}

/// Sets the variable `name` to `value` through the channel that
/// [`ADDRESS_VAR`] names. The value records the step as its source.
///
/// [`Sensitivity::Secret`] marks the variable secret. With
/// [`Sensitivity::Plain`], the variable keeps the sensitivity it has, so a
/// secret variable stays secret.
///
/// # Errors
///
/// A [`ClientError`] when the channel cannot be reached, or when the agent
/// refuses, such as for a name that starts with `_`.
pub fn set(name: &str, value: &str, sensitivity: Sensitivity) -> Result<(), ClientError> {
    let sensitivity = match sensitivity {
        Sensitivity::Plain => PLAIN,
        Sensitivity::Secret => SECRET,
    };
    let mut request = vec![SET, sensitivity];
    push_text(&mut request, name).ok_or(ClientError::TooLong)?;
    push_text(&mut request, value).ok_or(ClientError::TooLong)?;
    call(&request).map(drop)
}

fn call(request: &[u8]) -> Result<String, ClientError> {
    let mut pipe = connect()?;
    pipe.write_all(request).map_err(ClientError::Io)?;
    let mut status = [0_u8; 1];
    pipe.read_exact(&mut status).map_err(ClientError::Io)?;
    let mut count = [0_u8; 4];
    pipe.read_exact(&mut count).map_err(ClientError::Io)?;
    let count = u64::from(u32::from_le_bytes(count));
    // The buffer grows only as bytes arrive.
    let mut text = Vec::new();
    pipe.take(count)
        .read_to_end(&mut text)
        .map_err(ClientError::Io)?;
    if text.len() as u64 != count {
        return Err(ClientError::Io(io::ErrorKind::UnexpectedEof.into()));
    }
    let text = String::from_utf8(text).map_err(|_| ClientError::BadResponse)?;
    match status[0] {
        ANSWERED => Ok(text),
        REFUSED => Err(ClientError::Refused(text)),
        _ => Err(ClientError::BadResponse),
    }
}

/// Opens the channel that [`ADDRESS_VAR`] names, and waits while another
/// client of the same step uses it.
fn connect() -> Result<File, ClientError> {
    let address = match std::env::var(ADDRESS_VAR) {
        Ok(address) => address,
        Err(std::env::VarError::NotPresent) => return Err(ClientError::NoAddress),
        Err(std::env::VarError::NotUnicode(_)) => return Err(ClientError::BadAddress),
    };
    // Only a channel's pipe, never a file that the variable might name.
    if !address.starts_with(ADDRESS_PREFIX) {
        return Err(ClientError::BadAddress);
    }
    loop {
        // Identification lets the agent see who the client is, but not act
        // as the client.
        let opened = File::options()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(&address);
        match opened {
            Ok(pipe) => return Ok(pipe),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.0.cast_signed()) => {
                // Another client holds the channel. The wait ends when it is
                // free, when the time passes, or at once when the channel is
                // gone. The next open tells which.
                let name = HSTRING::from(address.as_str());
                // SAFETY: the name is a NUL-terminated string that outlives
                // the call.
                let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), BUSY_WAIT_MS) };
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ClientError::Closed);
            }
            Err(error) => return Err(ClientError::Io(error)),
        }
    }
}

/// Runs `deployarr-agent var`, with `args` as the words after `var`.
///
/// `var get <name>` prints the value and a line break. `var set [--secret]
/// <name> <value>` and `var set [--secret] <name> -` print nothing. Each
/// exits with code 0 when it works. When it fails, it prints the reason to
/// standard error and exits with code 1. A form that it does not know prints
/// the usage text and exits with code 1.
pub fn run_cli(args: &[OsString]) -> ExitCode {
    let Some(args) = args
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("deployarr-agent var: an argument is not valid Unicode");
        return ExitCode::FAILURE;
    };
    let result = match args.as_slice() {
        ["get", name] => get(name).and_then(|value| {
            let mut out = io::stdout().lock();
            writeln!(out, "{value}")
                .and_then(|()| out.flush())
                .map_err(ClientError::Io)
        }),
        ["set", words @ ..] => match parse_set(words) {
            Some(SetArgs {
                sensitivity,
                name,
                value: "-",
            }) => read_value(io::stdin().lock()).and_then(|value| set(name, &value, sensitivity)),
            Some(SetArgs {
                sensitivity,
                name,
                value,
            }) => set(name, value, sensitivity),
            None => {
                eprintln!("{USAGE}");
                return ExitCode::FAILURE;
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("deployarr-agent var {}: {error}", args[0]);
            ExitCode::FAILURE
        }
    }
}

/// The words after `var set`, as [`parse_set`] reads them.
struct SetArgs<'a> {
    sensitivity: Sensitivity,
    name: &'a str,
    /// The value, or `-` for standard input.
    value: &'a str,
}

/// Reads the words after `var set`: `[--secret] <name> <value>`, where the
/// value can be `-`. `None` for any other form.
///
/// Before the name, a word that starts with `--` is a flag, and `--secret`
/// is the only one. A value of `--secret` is the flag after the name, so it
/// is refused too.
fn parse_set<'a>(words: &[&'a str]) -> Option<SetArgs<'a>> {
    let (sensitivity, words) = match words {
        ["--secret", rest @ ..] => (Sensitivity::Secret, rest),
        _ => (Sensitivity::Plain, words),
    };
    match *words {
        [name, value] if !name.starts_with("--") && value != "--secret" => Some(SetArgs {
            sensitivity,
            name,
            value,
        }),
        _ => None,
    }
}

/// Reads a value for `var set <name> -` from `input`, to its end, and
/// removes one line ending, `\r\n` or `\n`, at the end.
///
/// No error holds a byte of the input.
fn read_value(input: impl Read) -> Result<String, ClientError> {
    // Room for the longest value and a line ending, and one byte more, which
    // tells a value that is too long.
    let limit = MAX_REQUEST_TEXT + 3;
    let mut value = Vec::new();
    input
        .take(limit as u64)
        .read_to_end(&mut value)
        .map_err(ClientError::Stdin)?;
    if value.ends_with(b"\r\n") {
        value.truncate(value.len() - 2);
    } else if value.ends_with(b"\n") {
        value.truncate(value.len() - 1);
    }
    if value.len() > MAX_REQUEST_TEXT {
        return Err(ClientError::TooLong);
    }
    String::from_utf8(value).map_err(|_| ClientError::StdinNotUtf8)
}

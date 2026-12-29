//! A deployment on the running Windows: where its files live, how the two
//! forms of the install command create it, from a local sequence file or
//! from the server's answer to a registration, how the agent runs it with the
//! engine and restarts Windows when a step asks for it, and what the end of a
//! run does to the service and the Deployarr folder.
//!
//! `docs/architecture/agent.md#agent` and
//! `docs/architecture/task-sequence-engine.md#state-on-disk-and-resume` hold
//! the rules.
//!
//! No error holds text from the state file or a substituted template, because
//! that text can hold a secret.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::FileTypeExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use deployarr_core::action::{ContentRef, ReadinessDefaults};
use deployarr_core::agent_api::{AgentConfig, DeploymentResult, Registered};
use deployarr_core::image::Images;
use deployarr_core::plan::{Expansions, PlanErrors, plan};
use deployarr_core::sequence::{AuthoredSequence, ParseError};
use deployarr_core::store::Vars;
use deployarr_engine::{
    CmTrace, ContentSource, DeploymentId, Event, EventSink, FileStorage, LoadError, RunState,
    SaveError, Severity, StepFolders, Stop, load, save,
};
use time::{OffsetDateTime, UtcOffset};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, SetLastError, WIN32_ERROR,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::core::HSTRING;

use crate::content::{Content, ContentFolder};
use crate::executor::{NoSecrets, NoServer, WindowsExecutor};
use crate::folder::{self, FolderError};
use crate::probe::WindowsProbe;
use crate::reboot::Reboot;
use crate::registration::{
    RegisterError, ServerFile, ServerFileError, temporary_file, write_replacing,
};
use crate::report::{self, EndReports, Reporter, ServerEvents, Settings};
use crate::server::{CaError, ConfigError, ServerClient, ServerContent, read_config};
use crate::service::{self, ServiceControl};
use crate::setup::{SetupWait, WindowsSetup};

#[cfg(test)]
mod tests;

/// The CMTrace log's file name, in [`Paths::log`].
pub const LOG_FILE: &str = "deployarr-agent.log";

/// The component that each line of the agent's CMTrace log names.
pub(crate) const LOG_COMPONENT: &str = "deployarr-agent";

/// The name of the agent config file's copy in the Deployarr folder.
pub const CONFIG_FILE: &str = "agent.toml";

/// The name of the empty file in the state folder that marks a deployment
/// that came through the handoff from WinPE.
pub const HANDOFF_FILE: &str = "handoff";

/// Where a deployment's files live.
///
/// The agent protects `root` and `log` with [`folder::ensure`] before it
/// reads or writes anything in them. It then refuses a `state` or `scripts`
/// that is a junction or a symbolic link, with
/// [`folder::refuse_reparse_point`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The Deployarr folder, which holds `state` and `scripts`. A finished
    /// run and the remove command delete it with everything in it.
    pub root: PathBuf,
    /// The folder of the state file and the journal.
    pub state: PathBuf,
    /// The folder that each `RunPowerShell` step's script is written to.
    pub scripts: PathBuf,
    /// The folder of the CMTrace log.
    pub log: PathBuf,
}

impl Paths {
    /// The fixed paths on the running Windows: `<system drive>\Deployarr`,
    /// with `state` and `scripts` in it, and `<Windows folder>\Temp\Deployarr`,
    /// such as `C:\Deployarr\state` and `C:\Windows\Temp\Deployarr`.
    ///
    /// # Errors
    ///
    /// Any error from `GetSystemWindowsDirectoryW`.
    pub fn system() -> io::Result<Self> {
        let windows = windows_directory()?;
        let drive: PathBuf = windows
            .components()
            .take_while(|part| {
                matches!(
                    part,
                    std::path::Component::Prefix(_) | std::path::Component::RootDir
                )
            })
            .collect();
        let root = drive.join("Deployarr");
        Ok(Self {
            state: root.join("state"),
            scripts: root.join("scripts"),
            root,
            log: windows.join("Temp").join("Deployarr"),
        })
    }

    /// The copy of the agent config file in the Deployarr folder, which
    /// `install --config` writes.
    pub fn config_file(&self) -> PathBuf {
        self.root.join(CONFIG_FILE)
    }

    /// The file beside the state file that keeps the credential, the content
    /// manifest, and the log's start of a deployment that the server sent.
    pub fn server_file(&self) -> PathBuf {
        self.state.join(ServerFile::NAME)
    }

    /// The file beside the state file that the handoff from WinPE writes.
    /// While it exists, a run waits for Windows Setup before its first step.
    pub fn handoff_file(&self) -> PathBuf {
        self.state.join(HANDOFF_FILE)
    }

    /// Refuses `state` or `scripts` when it is a reparse point, with
    /// [`folder::refuse_reparse_point`]. Through one, the agent would read and
    /// write outside `root`, where the DACL of `root` guards nothing.
    fn refuse_reparse_points(&self) -> Result<(), FolderError> {
        folder::refuse_reparse_point(&self.state)?;
        folder::refuse_reparse_point(&self.scripts)
    }

    /// The paths in `dir`, for tests.
    #[cfg(test)]
    pub(crate) fn in_folder(dir: &Path) -> Self {
        let root = dir.join("Deployarr");
        Self {
            state: root.join("state"),
            scripts: root.join("scripts"),
            root,
            log: dir.join("log"),
        }
    }
}

/// The Windows folder, such as `C:\Windows`, from
/// `GetSystemWindowsDirectoryW`.
pub(crate) fn windows_directory() -> io::Result<PathBuf> {
    let mut buffer = vec![0_u16; 260];
    loop {
        // SAFETY: `buffer` is a valid place for the folder's units.
        let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut buffer)) } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            return Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])));
        }
        // The buffer was too small, and `length` counts the NUL.
        buffer.resize(length, 0);
    }
}

/// Why the install command could not create a deployment.
#[derive(Debug)]
pub enum CreateError {
    /// The sequence file could not be read.
    Read(io::Error),
    /// The agent config file could not be read, or it does not parse.
    Config(ConfigError),
    /// The server sent no deployment to run.
    Register(RegisterError),
    /// The copy of the agent config file could not be written.
    CopyConfig(io::Error),
    /// The file with the credential and the manifest could not be written.
    ServerFile(ServerFileError),
    Parse(ParseError),
    Plan(PlanErrors),
    /// The Deployarr folder or the log folder could not be created, or the
    /// agent refuses it or a folder in the Deployarr folder.
    Protect(FolderError),
    /// The state folder already holds a state file.
    Exists(PathBuf),
    /// The agent could not find out whether the state folder holds a state
    /// file.
    FindStateFile(PathBuf, io::Error),
    /// A file that an interrupted `install --config` left could not be
    /// deleted. The error names the file.
    Leftover(io::Error),
    /// The random bytes of the deployment ID could not be made.
    Random(windows::core::Error),
    /// The state folder could not be created.
    Folder(io::Error),
    Save(SaveError),
}

impl fmt::Display for CreateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the sequence file: {error}"),
            Self::Config(error) => write!(f, "{error}"),
            Self::Register(error) => write!(f, "{error}"),
            Self::CopyConfig(error) => write!(f, "cannot copy the agent config file: {error}"),
            Self::ServerFile(error) => write!(f, "{error}"),
            Self::Parse(error) => write!(f, "the sequence file does not parse: {error}"),
            Self::Plan(errors) => write!(f, "the sequence does not plan: {errors}"),
            Self::Protect(error) => write!(f, "{error}"),
            Self::Exists(path) => write!(
                f,
                "{} already holds a deployment, so the agent does not create another",
                path.display()
            ),
            Self::FindStateFile(path, error) => {
                write!(f, "cannot look for {}: {error}", path.display())
            }
            Self::Leftover(error) => write!(
                f,
                "cannot delete a file that an interrupted install left: {error}"
            ),
            Self::Random(error) => write!(f, "cannot make a deployment ID: {error}"),
            Self::Folder(error) => write!(f, "cannot create the state folder: {error}"),
            Self::Save(error) => write!(f, "cannot write the state file: {error}"),
        }
    }
}

impl std::error::Error for CreateError {}

/// Creates a deployment of the sequence in the file `sequence`: parses it,
/// plans it with no expansions and no images, makes a new deployment ID, and
/// saves the run's first state in `paths.state`.
///
/// Before it looks for a state file, it creates or checks `paths.root` and
/// `paths.log` with [`folder::ensure`]. It then refuses a `paths.state` or
/// `paths.scripts` that is a junction or a symbolic link.
///
/// With no state file, it deletes what an interrupted [`create_from_server`]
/// left, [`Paths::server_file`] and [`Paths::config_file`] with the temporary
/// file of each, before it saves the state. A local deployment beside
/// [`Paths::server_file`] would look like one from the server.
///
/// The run starts with no variables. With no server in M1, this is where the
/// deployment ID comes from, and the state file keeps it.
///
/// # Errors
///
/// A [`CreateError`]. It fails before it writes or deletes anything when it
/// cannot check for a state file ([`CreateError::FindStateFile`]), when the
/// state folder already holds a state file, and before it reads or writes
/// anything in a folder that [`folder::ensure`] refuses. It fails with
/// [`CreateError::Protect`] for a `paths.state` or `paths.scripts` that is a
/// link, and leaves the link and its target as they are. It creates no
/// deployment when it cannot delete a leftover file.
pub fn create(sequence: &Path, paths: &Paths) -> Result<DeploymentId, CreateError> {
    let text = fs::read_to_string(sequence).map_err(CreateError::Read)?;
    let sequence = AuthoredSequence::from_json(&text).map_err(CreateError::Parse)?;
    let program = plan(
        &sequence,
        &Expansions::new(),
        &Images::new(),
        &ReadinessDefaults::default(),
    )
    .map_err(CreateError::Plan)?;
    folder::ensure(&paths.root).map_err(CreateError::Protect)?;
    folder::ensure(&paths.log).map_err(CreateError::Protect)?;
    paths
        .refuse_reparse_points()
        .map_err(CreateError::Protect)?;
    refuse_a_deployment(paths)?;
    for file in [paths.server_file(), paths.config_file()] {
        delete(&temporary_file(&file)).map_err(CreateError::Leftover)?;
        delete(&file).map_err(CreateError::Leftover)?;
    }
    let deployment = new_deployment_id().map_err(CreateError::Random)?;
    fs::create_dir_all(&paths.state).map_err(CreateError::Folder)?;
    let mut storage = FileStorage::new(&paths.state);
    save(
        &mut storage,
        &RunState::new(deployment, program, Vars::new()),
    )
    .map_err(CreateError::Save)?;
    Ok(deployment)
}

/// Refuses a state folder that holds a state file, or that the agent cannot
/// check for one. A failed check says nothing about the file, and the caller
/// would delete or replace the files of the deployment that it belongs to.
fn refuse_a_deployment(paths: &Paths) -> Result<(), CreateError> {
    let state_file = paths.state.join(FileStorage::STATE);
    match state_file.try_exists() {
        Ok(false) => Ok(()),
        Ok(true) => Err(CreateError::Exists(state_file)),
        Err(error) => Err(CreateError::FindStateFile(state_file, error)),
    }
}

/// Creates a deployment that the server sends: reads the agent config file
/// at `config_file`, registers with `register`, and keeps what the server
/// sent in the Deployarr folder.
///
/// Before it looks for a state file, it creates or checks `paths.root` and
/// `paths.log` with [`folder::ensure`]. It then refuses a `paths.state` or
/// `paths.scripts` that is a junction or a symbolic link, because the
/// credential would go to the link's target. It registers only when the state
/// folder holds no state file, because a second registration of a PC whose
/// agent has made no call yet replaces the deployment's credential.
///
/// It then writes the agent config file's copy, [`Paths::config_file`], with
/// the bytes it read. It writes the credential, the content manifest, and the
/// length of the CMTrace log, where this deployment's lines start, to
/// [`Paths::server_file`], beside the state file, and last the run's first
/// state, with the deployment ID, the program, and the variables that the
/// server sent. So the state file goes last, and a crash before it leaves no
/// deployment. The next install registers again, and the server answers the
/// same deployment with a new credential.
///
/// # Errors
///
/// A [`CreateError`]. It fails before it writes anything when it cannot check
/// for a state file ([`CreateError::FindStateFile`]), when the agent
/// config file does not parse, when the state folder already holds a state
/// file, and in a folder that [`folder::ensure`] refuses. It fails with
/// [`CreateError::Protect`] for a `paths.state` or `paths.scripts` that is a
/// link, and leaves the link and its target as they are. When the
/// registration or a later write fails, it deletes only what it made, with
/// the function that [`undo_for`] gives, so a registration that sends no
/// deployment, such as a [`RegisterError::NoMatch`], leaves no state,
/// credential, or copy of the config file. A `config_file` that is itself
/// [`Paths::config_file`] stays with its bytes.
pub fn create_from_server(
    config_file: &Path,
    paths: &Paths,
    register: impl FnOnce(&AgentConfig) -> Result<Registered, RegisterError>,
) -> Result<DeploymentId, CreateError> {
    let text = fs::read_to_string(config_file)
        .map_err(|error| CreateError::Config(ConfigError::Read(error)))?;
    let config: AgentConfig = toml::from_str(&text)
        .map_err(|error| CreateError::Config(ConfigError::Parse(Box::new(error))))?;
    folder::ensure(&paths.root).map_err(CreateError::Protect)?;
    folder::ensure(&paths.log).map_err(CreateError::Protect)?;
    // This returns with no `undo_create`, which would delete the link.
    paths
        .refuse_reparse_points()
        .map_err(CreateError::Protect)?;
    refuse_a_deployment(paths)?;
    let undo = undo_for(config_file, paths);
    let result = register(&config)
        .map_err(CreateError::Register)
        .and_then(|registered| keep(&text, registered, paths));
    if result.is_err() {
        undo(paths);
    }
    result
}

/// Writes the agent config file's copy, the file beside the state file, and
/// then the run's first state.
fn keep(config: &str, registered: Registered, paths: &Paths) -> Result<DeploymentId, CreateError> {
    write_replacing(&paths.config_file(), config.as_bytes()).map_err(CreateError::CopyConfig)?;
    fs::create_dir_all(&paths.state).map_err(CreateError::Folder)?;
    ServerFile {
        credential: registered.credential,
        manifest: registered.manifest,
        log_start: log_length(&paths.log.join(LOG_FILE)),
    }
    .write(&paths.server_file())
    .map_err(CreateError::ServerFile)?;
    let deployment = registered.deployment_id;
    save(
        &mut FileStorage::new(&paths.state),
        &RunState::new(deployment, registered.program, registered.variables),
    )
    .map_err(CreateError::Save)?;
    Ok(deployment)
}

/// The length of the CMTrace log `path` in bytes, which is 0 when there is no
/// log yet. `None` when it cannot be read. The install then goes on, and the
/// whole log goes to the server.
fn log_length(path: &Path) -> Option<u64> {
    match fs::metadata(path) {
        Ok(meta) => Some(meta.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(0),
        Err(_) => None,
    }
}

/// What undoes a [`create_from_server`] with the agent config file
/// `config_file`: [`undo_create_but_config`] when that file is itself
/// [`Paths::config_file`], and [`undo_create`] when it is another file.
///
/// It opens [`Paths::config_file`], so call it only after [`folder::ensure`]
/// accepted `paths.root`, and before [`create_from_server`] replaces that file
/// with a copy. The `register` of [`create_from_server`] runs between the two.
pub fn undo_for(config_file: &Path, paths: &Paths) -> fn(&Paths) {
    if is_same_file(config_file, &paths.config_file()) {
        undo_create_but_config
    } else {
        undo_create
    }
}

/// Whether `given` and `kept` are one file, in whatever way each path is
/// written, such as a relative path or another letter case. When `kept`
/// exists and the files cannot be compared, it says that they are, so that the
/// undo deletes no file of the technician's.
fn is_same_file(given: &Path, kept: &Path) -> bool {
    let kept = match File::open(kept) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        result => result,
    };
    // An ID is sure to name one file only while the file is open, so both
    // files stay open for the comparison.
    let ids = File::open(given).and_then(|given| {
        let kept = kept?;
        Ok(file_id(&given)? == file_id(&kept)?)
    });
    ids.unwrap_or(true)
}

/// The volume's serial number and the file's index on it, which together name
/// one file.
fn file_id(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the call, and `info` is a valid place for
    // the result.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &raw mut info) }?;
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

/// Undoes [`create`] and [`create_from_server`] after an install that fails,
/// so that no credential stays and the next install is not refused.
///
/// It deletes only what the install command makes: the state file,
/// [`Paths::server_file`], [`Paths::config_file`], and the temporary file of
/// each. After a [`create_from_server`] that got [`Paths::config_file`] itself
/// as its config file, [`undo_create_but_config`] keeps that file, and
/// [`undo_for`] picks between the two. Then it deletes `paths.state` and
/// `paths.root`, each only when it is empty. Every other file and folder
/// stays, because a technician can keep the sequence file and its `content`
/// folder in the Deployarr folder.
///
/// The state file goes first, so a crash after it leaves only files that the
/// next install deletes or replaces. A delete that fails stops no other
/// delete. The function returns no error, because the one to report is why
/// the install failed.
///
/// The deletes follow no junction or symbolic link. In a `paths.root` that is
/// one, nothing is deleted. A `paths.state` that is one is deleted as a link,
/// and its target stays, as with [`remove`].
pub fn undo_create(paths: &Paths) {
    undo(paths, false);
}

/// [`undo_create`] that keeps [`Paths::config_file`], because the technician
/// gave that file to `install --config`. It holds no credential. The
/// Deployarr folder stays too, because it is not empty.
pub fn undo_create_but_config(paths: &Paths) {
    undo(paths, true);
}

fn undo(paths: &Paths, keep_config: bool) {
    // `is_dir` is false for a junction or a link to a folder.
    let is_folder =
        |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir());
    if !is_folder(&paths.root) {
        return;
    }
    let server_file = paths.server_file();
    let config_file = paths.config_file();
    if is_folder(&paths.state) {
        for file in [
            paths.state.join(FileStorage::STATE),
            paths.state.join(FileStorage::TEMP),
            temporary_file(&server_file),
            server_file,
        ] {
            let _ = fs::remove_file(file);
        }
    }
    let _ = fs::remove_file(temporary_file(&config_file));
    if !keep_config {
        let _ = fs::remove_file(config_file);
    }
    // `remove_dir` deletes only an empty folder, or a link and not its
    // target.
    let _ = fs::remove_dir(&paths.state);
    let _ = fs::remove_dir(&paths.root);
}

/// Deletes the Deployarr folder `paths.root` with everything in it, so that
/// the install command can create a deployment again. The CMTrace log in
/// `paths.log` stays.
///
/// It deletes every entry of the folder but `paths.state` first, such as
/// `scripts` and the agent config file. Then it deletes every entry of
/// `paths.state` but the state file, then the state file, then the empty
/// state folder, and then the empty Deployarr folder. So the state file is
/// the last file to go. A delete that stops part way leaves it, and it keeps
/// the install command from creating a deployment beside the leftovers. A
/// file or folder that is already gone is not an error, so the delete can
/// run again after a crash.
///
/// The delete stays inside the folder. A junction or a symbolic link in it
/// is deleted as a link, and its target stays. A Deployarr folder that is
/// itself a junction or a symbolic link is refused, as [`folder::ensure`]
/// refuses it, and nothing is deleted.
///
/// # Errors
///
/// An error that names the path that could not be deleted.
pub fn remove(paths: &Paths) -> io::Result<()> {
    let root = &paths.root;
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(at(root, error)),
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(at(
                root,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the folder is a junction or a symbolic link, so the agent does not delete it",
                ),
            ));
        }
        Ok(_) => {}
    }
    delete_all_but(root, &paths.state)?;
    let state_file = paths.state.join(FileStorage::STATE);
    let state_is_folder = match fs::symlink_metadata(&paths.state) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        result => result
            .map_err(|error| at(&paths.state, error))?
            .file_type()
            .is_dir(),
    };
    if state_is_folder {
        delete_all_but(&paths.state, &state_file)?;
        delete(&state_file)?;
    }
    delete(&paths.state)?;
    gone(root, fs::remove_dir(root))
}

/// Deletes every entry of the folder `dir` but `keep`, with [`delete`]. A
/// folder that is already gone is not an error. The caller checks that `dir`
/// is not a link.
fn delete_all_but(dir: &Path, keep: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result.map_err(|error| at(dir, error))?,
    };
    for entry in entries {
        let path = entry.map_err(|error| at(dir, error))?.path();
        if path != keep {
            delete(&path)?;
        }
    }
    Ok(())
}

/// Deletes the file, folder, or link `path` without following a link. A
/// folder goes with everything in it, and a link inside it goes as a link.
/// A path that is already gone is not an error.
fn delete(path: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result.map_err(|error| at(path, error))?.file_type(),
    };
    let result = if kind.is_symlink_dir() {
        // `RemoveDirectoryW` deletes the junction or the link, not its
        // target.
        fs::remove_dir(path)
    } else if kind.is_dir() {
        // `remove_dir_all` deletes a junction or a link inside the folder as
        // a link.
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    gone(path, result)
}

/// `result`, with a path that is already gone as success, and any other
/// error naming `path`.
fn gone(path: &Path, result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(|error| at(path, error)),
    }
}

/// `error` with `path` in its text. A path holds no secret.
fn at(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// A new version 4 UUID, from `BCryptGenRandom`.
fn new_deployment_id() -> windows::core::Result<DeploymentId> {
    let mut bytes = [0_u8; 16];
    // SAFETY: `bytes` is a valid place for the random bytes.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok()?;
    Ok(DeploymentId(
        uuid::Builder::from_random_bytes(bytes).into_uuid(),
    ))
}

/// Why the agent could not run a deployment, or how its run stopped short of
/// the end.
#[derive(Debug)]
pub enum RunError {
    /// The `run` command found [`Paths::server_file`], so the deployment came
    /// from the server and only the service runs it.
    FromServer,
    /// The `run` command could not find out whether the deployment came from
    /// the server.
    FindServerFile(PathBuf, io::Error),
    /// The agent could not find out whether the deployment came through the
    /// handoff from WinPE.
    FindHandoffFile(PathBuf, io::Error),
    /// The Deployarr folder or the log folder could not be created, or the
    /// agent refuses it or a folder in the Deployarr folder.
    Protect(FolderError),
    /// The state folder holds no state file.
    NoDeployment(PathBuf),
    Load(LoadError),
    /// Another agent is running the same deployment.
    AlreadyRunning(DeploymentId),
    /// The deployment's named mutex could not be created.
    Lock(windows::core::Error),
    /// The reboot marker could not be read.
    ReadMarker(io::Error),
    /// The reboot marker exists, so Windows has not restarted since the
    /// deployment asked for a restart.
    RestartPending(DeploymentId),
    /// A step asked for a restart, and the state is saved, but the reboot
    /// marker could not be written, so the agent did not restart Windows.
    WriteMarker(io::Error),
    /// A step asked for a restart, the state is saved, and the reboot marker
    /// is written, but Windows refused to restart.
    Reboot(io::Error),
    /// The CMTrace log could not be opened.
    Log(io::Error),
    /// The copy of the agent config file of a deployment that the server
    /// sent could not be read, or it does not parse.
    Config(ConfigError),
    /// The agent config file's CA certificate cannot be used as a root.
    Ca(CaError),
    /// The file with the credential and the manifest could not be read.
    ServerFile(ServerFileError),
    /// The event queue file or the file of the events that the server
    /// accepted could not be read, or the queue file could not be opened.
    Events(io::Error),
    /// The run stopped before the end, for the reason that the text gives.
    /// The text holds no secret.
    Stopped(String),
    /// The deployment finished, but the agent could not delete its service.
    DeleteService(DeploymentId, io::Error),
    /// The deployment finished, and the service is gone, but the agent could
    /// not delete the Deployarr folder or something in it.
    DeleteFolder(DeploymentId, io::Error),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FromServer => write!(
                f,
                "the deployment came from the server and runs in the {} service, so the run command does not run it. To delete the deployment, run deployarr-agent remove as administrator.",
                service::NAME
            ),
            Self::FindServerFile(path, error) | Self::FindHandoffFile(path, error) => {
                write!(f, "cannot look for {}: {error}", path.display())
            }
            Self::Protect(error) => write!(f, "{error}"),
            Self::NoDeployment(path) => write!(
                f,
                "{} holds no deployment. The install command creates one.",
                path.display()
            ),
            Self::Load(error) => write!(f, "cannot load the state file: {error}"),
            Self::AlreadyRunning(deployment) => write!(
                f,
                "another agent is running deployment {}, so this agent stops",
                deployment.0
            ),
            Self::Lock(error) => write!(f, "cannot create the deployment's mutex: {error}"),
            Self::ReadMarker(error) => write!(f, "cannot read the reboot marker: {error}"),
            Self::RestartPending(deployment) => write!(
                f,
                "the reboot marker exists, so Windows has not restarted since deployment {} asked for a restart. The agent resumes the deployment only after Windows restarts, which clears the marker.",
                deployment.0
            ),
            Self::WriteMarker(error) => write!(
                f,
                "a step asked for a restart, and the state file is saved, but the agent cannot write the reboot marker, so it does not restart Windows: {error}. Restart Windows to continue the deployment."
            ),
            Self::Reboot(error) => write!(
                f,
                "a step asked for a restart, and the state file and the reboot marker are written, but Windows does not restart: {error}. Restart Windows to continue the deployment."
            ),
            Self::Log(error) => write!(f, "cannot open the log: {error}"),
            Self::Config(error) => write!(f, "{error}"),
            Self::Ca(error) => write!(f, "{error}"),
            Self::ServerFile(error) => write!(f, "{error}"),
            Self::Events(error) => write!(f, "cannot open the event queue: {error}"),
            Self::Stopped(reason) => f.write_str(reason),
            Self::DeleteService(deployment, error) => write!(
                f,
                "deployment {} finished, but the agent cannot delete the {} service: {error}. Run deployarr-agent remove as administrator to delete the service and the Deployarr folder.",
                deployment.0,
                service::NAME
            ),
            Self::DeleteFolder(deployment, error) => write!(
                f,
                "deployment {} finished, and the {} service is gone, but the agent cannot delete the Deployarr folder: {error}. Run deployarr-agent remove as administrator to delete it.",
                deployment.0,
                service::NAME
            ),
        }
    }
}

impl std::error::Error for RunError {}

/// How a run ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The deployment reached the end of its program.
    Finished(DeploymentId),
    /// A step asked for a restart, and Windows is restarting. The run goes
    /// on after the restart.
    Restarting(DeploymentId),
}

impl Ended {
    pub fn deployment(self) -> DeploymentId {
        match self {
            Self::Finished(deployment) | Self::Restarting(deployment) => deployment,
        }
    }
}

/// The agent's CMTrace log.
pub(crate) type Log = CmTrace<File, fn() -> OffsetDateTime>;

/// Runs the deployment with [`run`] and the content folder `dir`, as the
/// `run` command does in the console.
///
/// It refuses a deployment that the server sent, which it knows by
/// [`Paths::server_file`]. The refusal comes before the run opens the log,
/// takes the deployment's mutex, or changes anything. The service does not
/// come through here.
///
/// # Errors
///
/// [`RunError::FromServer`] for a deployment that the server sent, and any
/// error of [`run`].
pub fn run_from_folder(
    dir: &Path,
    paths: &Paths,
    reboot: &mut dyn Reboot,
    service: &mut dyn ServiceControl,
) -> Result<Ended, RunError> {
    let server_file = paths.server_file();
    match server_file.try_exists() {
        Ok(false) => {}
        Ok(true) => return Err(RunError::FromServer),
        Err(error) => return Err(RunError::FindServerFile(server_file, error)),
    }
    run(&Content::Folder(dir.to_owned()), paths, reboot, service)
}

/// Runs the deployment whose state is in `paths.state` with the engine, the
/// Windows probe, and the process runner, from where its state file says.
///
/// It creates or checks `paths.log` with [`folder::ensure`] before it opens
/// the log, and `paths.root` before it loads the state, so a folder that the
/// check refuses fails the run with [`RunError::Protect`] before the agent
/// reads or writes anything in it. Before it loads the state, it also refuses
/// a `paths.state` or `paths.scripts` that is a junction or a symbolic link,
/// with the same error. A refusal of any of these three goes to the log.
///
/// It takes the deployment's named mutex first, so a second agent for the
/// same deployment stops with [`RunError::AlreadyRunning`]. Then it refuses
/// to resume while `reboot`'s marker exists, with
/// [`RunError::RestartPending`]. It keeps the PC awake while it runs. It
/// appends the run's events to the CMTrace log in `paths.log`, and a line
/// about how the run ended, or why it could not start. `content` says where
/// each `ContentRef` is read from: a folder, or the server that sent the
/// deployment, through the agent config file's copy and the credential and
/// manifest beside the state file.
///
/// While [`Paths::handoff_file`] exists, the deployment came through the
/// handoff from WinPE, and the run waits for Windows Setup with [`SetupWait`]
/// before it runs a step. A wait that fails fails the deployment.
///
/// When a step asks for a restart, the engine has already saved the state.
/// The run then writes `reboot`'s marker, asks Windows to restart, and
/// returns [`Ended::Restarting`]. The next run after the restart goes on from
/// the saved state.
///
/// For a deployment that the server sent, each event also goes to the
/// server through [`ServerEvents`], and a [`Reporter`] sends a heartbeat on a
/// timer. No step waits for the server. When the deployment finishes or
/// fails, the run sends the events that are still queued, the result, and
/// this deployment's part of the CMTrace log, before it changes `service` or
/// the folder. It shortens a failure's reason that is too large to send, with
/// a note at its end, and the log holds the whole reason. A report that still
/// fails after its retries leaves a warning in the log, and the run goes on.
///
/// When the deployment finishes, the run deletes `service`, and then the
/// Deployarr folder `paths.root` with [`remove`]. The log stays. When the
/// deployment fails, or a save fails, the run sets `service` to start on
/// demand, so the next boot does not resume it, and keeps the folder. Any
/// other error leaves both as they are.
///
/// # Errors
///
/// A [`RunError`] when the run cannot start, or when it stops before the end
/// without a restart: the deployment failed, a save failed, or the marker or
/// the restart failed. A finished run fails when the service or the
/// Deployarr folder cannot be deleted.
pub fn run(
    content: &Content,
    paths: &Paths,
    reboot: &mut dyn Reboot,
    service: &mut dyn ServiceControl,
) -> Result<Ended, RunError> {
    run_with_settings(content, paths, reboot, service, Settings::AGENT)
}

/// [`run`] with the reports' timing in `settings`, so a test can wait less.
pub(crate) fn run_with_settings(
    content: &Content,
    paths: &Paths,
    reboot: &mut dyn Reboot,
    service: &mut dyn ServiceControl,
    settings: Settings,
) -> Result<Ended, RunError> {
    let mut setup = WindowsSetup;
    let wait = SetupWait::agent(&mut setup);
    run_with_setup(content, paths, reboot, service, settings, wait)
}

/// [`run_with_settings`] with `wait` as the wait for Windows Setup, so a test
/// can drive it.
pub(crate) fn run_with_setup(
    content: &Content,
    paths: &Paths,
    reboot: &mut dyn Reboot,
    service: &mut dyn ServiceControl,
    settings: Settings,
    wait: SetupWait<'_>,
) -> Result<Ended, RunError> {
    folder::ensure(&paths.log).map_err(RunError::Protect)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log.join(LOG_FILE))
        .map_err(RunError::Log)?;
    // SAFETY: the call reads the calling thread's ID and needs no input.
    let thread = unsafe { GetCurrentThreadId() };
    let mut log: Log = CmTrace::new(file, LOG_COMPONENT, thread, local_now);
    let mut reporter = None;
    let result = run_with_log(
        content,
        paths,
        reboot,
        &mut log,
        settings,
        wait,
        &mut reporter,
    );
    match &result {
        Ok(Ended::Finished(deployment)) => log.note(
            Severity::Info,
            &format!("Deployment {} finished", deployment.0),
        ),
        Ok(Ended::Restarting(deployment)) => log.note(
            Severity::Info,
            &format!(
                "Deployment {} restarts Windows, and goes on after the restart",
                deployment.0
            ),
        ),
        Err(error) => log.note(Severity::Error, &error.to_string()),
    }
    let end = match &result {
        Ok(Ended::Finished(_)) => Some(DeploymentResult::Succeeded),
        Err(RunError::Stopped(reason)) => Some(DeploymentResult::Failed {
            reason: reason.clone(),
        }),
        _ => None,
    };
    // A run that restarts Windows or stops on another error drops the
    // reporter, and the next run sends what the queue still holds.
    if let (Some(reporter), Some(end)) = (reporter, end) {
        report_end(reporter, end, paths, &mut log);
    }
    match result {
        Ok(Ended::Finished(deployment)) => clean_up(deployment, paths, service, &mut log),
        Err(RunError::Stopped(_)) => {
            match service.set_demand_start() {
                Ok(()) => log.note(
                    Severity::Info,
                    &format!(
                        "The {} service, if it is installed, now starts only on demand, so the next boot does not resume the deployment. The Deployarr folder stays. deployarr-agent remove deletes both.",
                        service::NAME
                    ),
                ),
                Err(error) => log.note(
                    Severity::Warning,
                    &format!(
                        "cannot set the {} service to start on demand, so it resumes the deployment at the next boot: {error}",
                        service::NAME
                    ),
                ),
            }
            result
        }
        result => result,
    }
}

/// Sends the reports at the end of a run with `reporter`: the events that are
/// still queued, `result`, and the CMTrace log as it is now, from where this
/// deployment's lines start. A result that is too large is shortened first,
/// with a warning that the uploaded log holds too. Each report that fails, and
/// each event that the server refused, leaves a warning in the log, which
/// stays on the PC.
fn report_end(reporter: Reporter, result: DeploymentResult, paths: &Paths, log: &mut Log) {
    let (result, warning) = report::fit_result(result, report::RESULT_BYTES);
    if let Some(warning) = warning {
        log.note(Severity::Warning, &warning);
    }
    let log_file = paths.log.join(LOG_FILE);
    // The run has read the file before. If it cannot be read now, the whole
    // log goes, so no line of this deployment is lost.
    let start = ServerFile::read(&paths.server_file())
        .ok()
        .and_then(|file| file.log_start);
    let bytes = match report::read_log(&log_file, start) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            log.note(
                Severity::Warning,
                &format!("cannot read the log to upload it to the server: {error}"),
            );
            None
        }
    };
    let EndReports {
        events,
        left_out,
        result,
        log: upload,
    } = reporter.finish(&result, bytes.as_deref());
    let mut sent = left_out.is_empty();
    for warning in left_out {
        log.note(Severity::Warning, &warning);
    }
    if let Err(error) = events {
        sent = false;
        log.note(
            Severity::Warning,
            &format!(
                "cannot send the deployment's last events to the server: {error}. This log holds them."
            ),
        );
    }
    if let Err(error) = result {
        sent = false;
        log.note(
            Severity::Warning,
            &format!("cannot send the deployment's result to the server: {error}"),
        );
    }
    match upload {
        Some(Err(error)) => {
            sent = false;
            log.note(
                Severity::Warning,
                &format!(
                    "cannot upload this log to the server: {error}. The log stays in {}.",
                    paths.log.display()
                ),
            );
        }
        None => sent = false,
        Some(Ok(())) => {}
    }
    if sent {
        log.note(
            Severity::Info,
            "Sent the deployment's events, its result, and this log to the server",
        );
    }
}

/// Deletes the service and then the Deployarr folder after a finished run.
/// Each delete can run again after a crash. With the service gone first, a
/// crash between the two leaves only the folder, which
/// `deployarr-agent remove` deletes. A failed delete of the service keeps the
/// folder, so a service that is still installed finds the finished
/// deployment at the next boot and tries again.
fn clean_up(
    deployment: DeploymentId,
    paths: &Paths,
    service: &mut dyn ServiceControl,
    log: &mut Log,
) -> Result<Ended, RunError> {
    let result = service
        .delete()
        .map_err(|error| RunError::DeleteService(deployment, error))
        .and_then(|()| remove(paths).map_err(|error| RunError::DeleteFolder(deployment, error)));
    match &result {
        Ok(()) => log.note(
            Severity::Info,
            &format!(
                "Deleted the {} service, if it was installed, and the Deployarr folder {}",
                service::NAME,
                paths.root.display()
            ),
        ),
        Err(error) => log.note(Severity::Error, &error.to_string()),
    }
    result.map(|()| Ended::Finished(deployment))
}

fn run_with_log(
    content: &Content,
    paths: &Paths,
    reboot: &mut dyn Reboot,
    log: &mut Log,
    settings: Settings,
    mut wait: SetupWait<'_>,
    reporter: &mut Option<Reporter>,
) -> Result<Ended, RunError> {
    folder::ensure(&paths.root).map_err(RunError::Protect)?;
    paths.refuse_reparse_points().map_err(RunError::Protect)?;
    let mut storage = FileStorage::new(&paths.state);
    let state_file = || RunError::NoDeployment(paths.state.join(FileStorage::STATE));
    let deployment = load(&mut storage)
        .map_err(RunError::Load)?
        .ok_or_else(state_file)?
        .deployment;
    let _lock = DeploymentLock::take(deployment)?;
    // The agent that wrote the marker held the mutex until after it wrote
    // it, so this check cannot miss a marker that an earlier run wrote.
    if reboot.marker_exists().map_err(RunError::ReadMarker)? {
        return Err(RunError::RestartPending(deployment));
    }
    // Another agent may have run more of the deployment before this one took
    // the mutex, so load the state again.
    let mut state = load(&mut storage)
        .map_err(RunError::Load)?
        .ok_or_else(state_file)?;
    let awake = KeepAwake::start();
    log.note(
        Severity::Info,
        &format!(
            "Deployment {} runs from instruction {}",
            deployment.0, state.pc.0
        ),
    );
    if awake.is_none() {
        log.note(
            Severity::Warning,
            "SetThreadExecutionState failed, so the PC may sleep during the run",
        );
    }
    let (content, server) = source(content, paths, deployment, settings)?;
    let mut events = server.map(|(started, events)| {
        *reporter = Some(started);
        events
    });
    if let Some(events) = events.as_mut() {
        note_warnings(log, events);
    }
    // The reports have started, so the server gets heartbeats during the wait.
    let handoff_file = paths.handoff_file();
    if handoff_file
        .try_exists()
        .map_err(|error| RunError::FindHandoffFile(handoff_file, error))?
    {
        wait.wait(&state.vars, &mut |line| log.note(Severity::Info, line))
            .map_err(|error| RunError::Stopped(format!("the deployment failed: {error}")))?;
    }
    let mut executor = WindowsExecutor::new(content.clone(), &paths.scripts);
    // Each step's folder is `<scripts>\<node ID>`, beside the scripts.
    let mut secrets = NoSecrets;
    let mut folders = StepFolders::new(&paths.scripts, &content, &mut secrets);
    let stop = deployarr_engine::run(
        &mut state,
        &mut executor,
        &mut NoServer,
        &mut folders,
        &WindowsProbe,
        &mut storage,
        &mut Tee {
            log: &mut *log,
            server: events.as_mut(),
        },
    );
    if let Some(error) = events.as_mut().and_then(ServerEvents::take_error) {
        log.note(
            Severity::Warning,
            &format!(
                "cannot write an event to the event queue file, so a crash or a restart before the server accepts it loses it from the server: {error}"
            ),
        );
    }
    if let Some(events) = events.as_mut() {
        // No later code writes a warning of a run that restarts Windows, so
        // the reports stop first, and leave out no event after this.
        if matches!(stop, Stop::Reboot { .. }) {
            drop(reporter.take());
        }
        note_warnings(log, events);
    }
    let reason = match stop {
        Stop::Finished => return Ok(Ended::Finished(deployment)),
        // The engine saved the state before it stopped, so the order is the
        // save, the marker, and then the restart. The mutex stays held until
        // after both.
        Stop::Reboot { .. } => {
            reboot.write_marker().map_err(RunError::WriteMarker)?;
            reboot.reboot().map_err(RunError::Reboot)?;
            return Ok(Ended::Restarting(deployment));
        }
        Stop::Failed(failure) => format!("the deployment failed: {failure}"),
        Stop::SaveFailed(error) => format!("the run stopped: {error}"),
    };
    // A failure's text can quote a template or a condition, so it goes
    // through the redactor, as the engine's own events do.
    Err(RunError::Stopped(
        state.vars.redactor().redact(&reason).into_owned(),
    ))
}

/// Writes the warnings about events that were too large to send whole, or that
/// the server refused, to the log.
fn note_warnings(log: &mut Log, events: &mut ServerEvents) {
    for warning in events.take_warnings() {
        log.note(Severity::Warning, &warning);
    }
}

/// The sink of a run's events: the CMTrace log, and for a deployment that
/// the server sent, the server too.
struct Tee<'a> {
    log: &'a mut Log,
    server: Option<&'a mut ServerEvents>,
}

impl EventSink for Tee<'_> {
    fn event(&mut self, event: &Event) {
        self.log.event(event);
        if let Some(server) = self.server.as_mut() {
            server.event(event);
            note_warnings(self.log, server);
        }
    }
}

/// The content source of a run. The server's source is boxed because its
/// client is much larger than a folder path.
#[derive(Debug, Clone)]
enum Source {
    Folder(ContentFolder),
    Server(Box<ServerContent>),
}

impl ContentSource for Source {
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>> {
        match self {
            Self::Folder(folder) => folder.read(content),
            Self::Server(server) => server.read(content),
        }
    }
}

/// The content source that `content` names for `deployment`. For the server,
/// it reads the agent config file's copy and the file beside the state file,
/// and starts the reports with `settings`.
fn source(
    content: &Content,
    paths: &Paths,
    deployment: DeploymentId,
    settings: Settings,
) -> Result<(Source, Option<(Reporter, ServerEvents)>), RunError> {
    match content {
        Content::Folder(dir) => Ok((Source::Folder(ContentFolder::new(dir)), None)),
        Content::Server => {
            let config = read_config(&paths.config_file()).map_err(RunError::Config)?;
            let client = ServerClient::new(&config).map_err(RunError::Ca)?;
            let file = ServerFile::read(&paths.server_file()).map_err(RunError::ServerFile)?;
            let reports = Reporter::start(
                client.clone(),
                deployment,
                file.credential.clone(),
                &paths.state,
                settings,
            )
            .map_err(RunError::Events)?;
            let source = Source::Server(Box::new(ServerContent::new(
                client,
                deployment,
                file.credential,
                file.manifest,
            )));
            Ok((source, Some(reports)))
        }
    }
}

/// The named mutex `Global\DeployarrAgent-<deployment ID>`, which only one
/// agent holds. Dropping it closes the handle.
struct DeploymentLock {
    _mutex: OwnedHandle,
}

impl DeploymentLock {
    fn name(deployment: DeploymentId) -> HSTRING {
        HSTRING::from(format!("Global\\DeployarrAgent-{}", deployment.0))
    }

    /// Creates the mutex. Another agent's mutex already exists when the
    /// create reports `ERROR_ALREADY_EXISTS`, or when it is refused access
    /// to a mutex that `OpenMutexW` then finds.
    fn take(deployment: DeploymentId) -> Result<Self, RunError> {
        let name = Self::name(deployment);
        // SAFETY: the call takes a plain error code.
        unsafe { SetLastError(WIN32_ERROR(0)) };
        // SAFETY: `name` is NUL-terminated and outlives the call. The mutex
        // gets default security.
        match unsafe { CreateMutexW(None, false, &name) } {
            Ok(handle) => {
                let existed = WIN32_ERROR::from_thread() == ERROR_ALREADY_EXISTS;
                // SAFETY: `CreateMutexW` succeeded, so the handle is open,
                // and nothing else owns it.
                let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                if existed {
                    return Err(RunError::AlreadyRunning(deployment));
                }
                Ok(Self { _mutex: handle })
            }
            Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                // SAFETY: `name` is NUL-terminated and outlives the call.
                match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
                    Ok(handle) => {
                        // SAFETY: `OpenMutexW` succeeded, so the handle is
                        // open, and nothing else owns it.
                        drop(unsafe { OwnedHandle::from_raw_handle(handle.0) });
                        Err(RunError::AlreadyRunning(deployment))
                    }
                    Err(open) if open.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                        Err(RunError::AlreadyRunning(deployment))
                    }
                    Err(_) => Err(RunError::Lock(error)),
                }
            }
            Err(error) => Err(RunError::Lock(error)),
        }
    }
}

/// Keeps the PC awake with `SetThreadExecutionState(ES_CONTINUOUS |
/// ES_SYSTEM_REQUIRED)` until it drops. It must drop on the thread that
/// started it.
pub(crate) struct KeepAwake;

impl KeepAwake {
    /// `None` when the call fails.
    pub(crate) fn start() -> Option<Self> {
        // SAFETY: the call takes flags and needs no other input.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        (previous.0 != 0).then_some(Self)
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: the call takes flags and needs no other input.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// `GetTimeZoneInformation` returns this when daylight saving time is in
/// effect.
const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

/// `GetTimeZoneInformation` returns this when it fails.
const TIME_ZONE_ID_INVALID: u32 = u32::MAX;

/// The local time for the CMTrace log, with the offset of the time zone that
/// is in effect. When the time zone cannot be read, the time is UTC.
pub(crate) fn local_now() -> OffsetDateTime {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let utc = i128::try_from(nanos)
        .ok()
        .and_then(|nanos| OffsetDateTime::from_unix_timestamp_nanos(nanos).ok())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: `zone` is a valid place for the time zone's information.
    let id = unsafe { GetTimeZoneInformation(&raw mut zone) };
    if id == TIME_ZONE_ID_INVALID {
        return utc;
    }
    // The bias is in minutes, and UTC = local time + bias.
    let bias = zone.Bias
        + if id == TIME_ZONE_ID_DAYLIGHT {
            zone.DaylightBias
        } else {
            zone.StandardBias
        };
    UtcOffset::from_whole_seconds(-bias * 60).map_or(utc, |offset| utc.to_offset(offset))
}

# Core data shapes

The task sequence model lives in `deployarr-core`, a `no_std` crate with no I/O. See [Crate layout](crate-layout.md#crate-layout). The server, the agent, and the web UI all use it. These sketches show the shape, not final code.

```rust
pub struct TaskSequence<A> {   // A is the action type that a step holds
	pub id: TaskSequenceId,   // upper-case, like "W11-PRO-STD"
	pub version: u32,         // every save creates a new version
	pub name: String,
	pub default_vars: DefaultVars,   // no two entries name the same variable
	pub root: Group<A>,
}

pub type AuthoredSequence = TaskSequence<Action>;   // what an admin edits and the server stores

pub enum Node<A> {
	Group(Group<A>),
	Step(Step<A>),
}

pub struct NodeMeta {
	pub id: NodeId,           // stable UUID. Survives a rename or a move
	pub name: String,
	pub enabled: bool,
	pub continue_on_error: bool,
	pub condition: Option<Condition>,
}

pub struct Group<A> {
	pub meta: NodeMeta,
	pub children: Vec<Node<A>>,
}

pub struct Step<A> {
	pub meta: NodeMeta,
	pub run_in: RunIn,        // WinPe, FullOs, or Either. Checked against the action at save
	pub action: A,
}

pub enum Action {   // what a stored step holds. See Task sequences stay loadable
	Builtin(BuiltinAction),   // written in JSON exactly as a built-in action
	AddOn(AddOnStep),
	ApplyJoinProfile { stage: JoinStage },   // OfflineImage or FullOs
}

pub enum BuiltinAction {   // everything the agent runs
	RunCommand { command: Template, working_dir: Option<Template>, exit: ExitCodes, limits: StepLimits, files: StepFiles },
	RunPowerShell { script: ContentRef, args: Vec<Template>, exit: ExitCodes, limits: StepLimits, files: StepFiles },
	SetVariable { name: SettableVarName, value: Template },   // the name cannot start with `_`
	Restart { into: RestartTarget },
	PartitionDisk { layout: DiskLayoutId, disk: DiskSelector },
	ApplyOsImage { image: OsImageRef },
	ApplyDrivers { selection: DriverSelection },
	ApplyUnattend { template: UnattendTemplateId },
	InstallApplications { apps: AppSelection },   // One(AppId) or FromList(VarName)
	InstallUpdates {              // full OS only. Windows Update or WSUS. See Windows Update
		source: UpdateSource,
		missing: MissingUpdatePolicy,
		max_passes: NonZeroU8,    // default 7
		exclude: Vec<UpdateExclusion>,   // default empty
		timeouts: UpdateTimeouts,
	},
	VerifyDrivers { policy: MissingDriverPolicy },
	EnableBitLocker { method: EncryptionMethod, full_disk: bool, wait_secs: Option<NonZeroU32>, tpm_failure: TpmFailure },   // full OS only
	SuspendBitLocker { restarts: SuspendRestarts },   // full OS only. Never decrypts
	CheckReadiness { checks: ReadinessChecks },   // defaults follow the image's kind. See Readiness check
	ActivateWindows { online: bool },   // full OS only. Installs the product key typed in WinPE
	ServerCall { send: Vec<VarName>, limits: StepLimits },   // add-on steps expand to it
	AddProvisioningPackage { package: SecretRef, limits: StepLimits },   // the one action that takes a secret
}

pub struct StepFile {   // a file the agent writes to the step's private folder
	pub name: FileName,
	pub content: ContentRef,   // content only, never a secret
}

pub struct ExitCodes {          // read with success() and reboot(). No code is in both lists
	success: NonEmpty<i32>,   // Default [0]
	reboot: Vec<i32>,         // success, then a reboot. Default [3010, 1641]
}

pub struct StepLimits {
	pub max_runtime_secs: Option<NonZeroU32>,   // whole seconds. Default none
	pub rerun_if_interrupted: bool,   // default false
}

pub enum Condition {
	All(NonEmpty<Condition>),
	Any(NonEmpty<Condition>),
	Not(Box<Condition>),
	Var { name: VarName, test: Test<NonEmptyTemplate> },
	Registry(RegistryCondition),   // a key, or a REG_DWORD, REG_QWORD, REG_SZ, or REG_EXPAND_SZ value
	File { path: PathTemplate, version: Option<Comparison<FileVersion>>, modified: Option<Comparison<Timestamp>> },
	Folder { path: PathTemplate, modified: Option<Comparison<Timestamp>> },
	InstalledMsi(MsiProduct),   // ProductCode or UpgradeCode. Full OS only
	Wmi { namespace: WmiNamespace, query: QueryTemplate, ignore_failure: bool },   // full OS only
}

pub struct RegistryCondition {   // read with key(), value(), value_type(), and test(). A test that takes data, or a value type, needs a value
	key: RegKeyTemplate,
	value: Option<RegValueName>,   // none tests the key
	value_type: Option<RegType>,   // the type the value must have. None takes any type
	test: Test<RegData>,
}

// An operator with its operand. Exists and NotExists take none, and every other operator takes one
pub enum Test<T> { Exists, NotExists, Equals(T), NotEquals(T), Less(T), LessEqual(T), Greater(T), GreaterEqual(T), Like(T) }

pub enum CompareOp { Equals, NotEquals, Less, LessEqual, Greater, GreaterEqual }   // for file versions and timestamps
```

Each MDT step type that does real work becomes a typed `BuiltinAction` variant with typed parameters. `RunCommand` and `RunPowerShell` cover everything else. MDT passes every step's settings as untyped variables and command lines, so a typo becomes a runtime failure. With typed actions, the editor and the server reject a bad step when you save it.

The MDT importer's rules for steps are in [Core data shapes](mdt-importer.md#core-data-shapes) on the MDT importer page. They cover a step's `<defaultVarList>` entries, what the importer's notes may name, placeholders, a Set Task Sequence Variable step's variable name, the `disable` and `runIn` attributes, and the OS fold.

An importer note belongs to one step or group, which it names by its `NodeId`, and holds text that the importer writes. A note is not a field of `NodeMeta` or of any other task sequence type, so the model and the [JSON format](#json-format) hold no notes. The note travels beside the sequence. `importer.import` returns the notes with the sequence, and the host keeps them with the draft and with each version saved from it (see [Extension points](add-ons.md#extension-points)). The owner chose this on [#517](https://github.com/Tsukidy/deployarr/issues/517#issuecomment-7520197763).

The condition types match what MDT's engine evaluates, except MDT's OS condition. MDT also has make, model, location, and computer conditions, which compare by substring, so a gateway of `10.0.0.1` also matches `10.0.0.10`. deployarr expresses those as `Var` conditions on gathered facts, which compare exactly.

Add-ons extend this model in three ways. A stored step can hold a step from an add-on. The `ApplyJoinProfile` join slot marks where the deployment's join profile adds its steps. The agent's actions gain `ServerCall`, `AddProvisioningPackage`, and step files. The task sequence types take the action type as a parameter, and the program holds only built-in actions. [Task sequences stay loadable](add-ons.md#task-sequences-stay-loadable) shows these shapes.

## Parameter types

```rust
pub struct NodeId(pub Uuid);
pub struct Template(String);              // the text as written. Substitution happens at run time
pub struct NonEmptyTemplate(Template);    // a Template that is not empty
pub struct PathTemplate(Template);        // a File or Folder path: a Template that is not empty
pub struct RegKeyTemplate(Template);      // a Registry key: a Template that is not empty, with a full hive name when the hive is fixed text
pub struct QueryTemplate(Template);       // a WMI query: a Template that is not empty
pub struct WmiNamespace(String);          // a WMI namespace that is not empty. Never substituted
pub struct SettableVarName(VarName);      // a VarName that does not start with `_`
pub struct VarAssignment { pub name: SettableVarName, pub value: Template }
pub struct DefaultVars(Vec<VarAssignment>);   // read with as_slice(). No two names are equal in any case
pub struct StepFiles(Vec<StepFile>);      // read with as_slice(). No two names are equal in any case
pub struct FileName(String);              // one Windows file name, never a path
pub struct SecretRef { pub source: SecretSource, pub field: FieldKey }   // a secret file field of the add-on that expanded the step
pub struct JoinPasswordRef(String);       // names a Domain join profile's password, which the server stores
pub struct NonEmpty<T>(Vec<T>);           // a list with at least one item

pub enum RunIn { WinPe, FullOs, Either }
pub enum RestartTarget { WinPe, InstalledOs }
pub enum DiskSelector { FirstInternal }   // the default
pub enum DriverSelection { Auto, Profile, ProfileAll }
pub enum MissingDriverPolicy { Fail, Warn, Ignore }
pub enum MissingUpdatePolicy { Fail, Warn, Ignore }      // default Warn
pub enum UpdateSource { WindowsUpdate, Wsus(WsusUrl) }   // default WindowsUpdate
pub enum UpdateExclusion { Kb(NonZeroU32), UpdateId(Uuid) }
pub enum AppSelection { One(AppId), FromList(VarName) }
pub enum SecretSource { StepConfig, JoinProfile, AddOnSettings }   // AddOnSettings is `addon_settings` in JSON

pub struct ReadinessChecks {   // None is an unset check, which takes the image kind's default
	pub memory: Option<MemoryCheck>,
	pub disk: Option<DiskCheck>,
	pub processor: Option<ProcessorCheck>,
	pub uefi: Option<CheckMode>,
	pub tpm_2_0: Option<CheckMode>,
	pub secure_boot: Option<CheckMode>,
}

pub struct MemoryCheck { pub min_mib: u32, pub mode: CheckMode }        // mebibytes
pub struct DiskCheck { pub min_gb: u32, pub mode: CheckMode }           // decimal gigabytes
pub struct ProcessorCheck { pub min_cores: u32, pub mode: CheckMode }   // processor cores
// Server config holds the defaults for each image kind. The server ships these:
// Windows 11: 4096 MiB, 64 GB, and 2 cores, each Fail, with uefi and tpm_2_0 Fail.
// Windows 10 and Server: 2048 MiB, 32 GB, and 1 core, each Fail, with uefi and tpm_2_0 Warn.
// secure_boot is Warn for every kind. See Readiness check

pub enum CheckMode { Fail, Warn, Off }

pub enum EncryptionMethod { OsDefault, Aes128, Aes256, XtsAes128, XtsAes256 }   // default OsDefault
pub enum TpmFailure { Fail, Skip }   // default Fail
pub struct SuspendRestarts(u8);      // 1 to 15. Default 1

pub struct UpdateTimeouts {          // whole seconds, for one phase of one pass
	pub search_secs: NonZeroU32,     // default 3600
	pub download_secs: NonZeroU32,   // default 7200
	pub install_secs: NonZeroU32,    // default 7200
}

pub struct Comparison<T> { pub op: CompareOp, pub value: T }
pub struct FileVersion { pub major: u16, pub minor: u16, pub build: u16, pub revision: u16 }
pub struct Timestamp(pub OffsetDateTime);
pub enum MsiProduct { ProductCode(Uuid), UpgradeCode(Uuid) }
pub struct RegValueName(String);          // a registry value name that is not empty
pub enum RegType { None, Sz, ExpandSz, Binary, Dword, MultiSz, Qword }   // REG_NONE to REG_QWORD
pub enum RegData { String(RegText), Integer(u64) }   // compared by the `Var` rules
pub struct RegText(String);               // registry data as text that is not empty
```

- `NodeId` wraps a UUID. The core crate never generates a random ID, so it leaves out the `uuid` crate's `v4` feature. On `wasm32-unknown-unknown`, `uuid` stops a build that has `v4` unless the build also turns on one of its randomness features: `js`, `rng-getrandom`, or `rng-rand`. `plan` derives the IDs of the steps of each expansion with the `v5` feature, which needs no randomness. See [Task sequences stay loadable](add-ons.md#task-sequences-stay-loadable).
- `TaskSequenceId` holds one or more of `A` to `Z`, digits, `_`, or `-`.
- `VarName` holds 1 to 256 ASCII letters, digits, `_`, or `-`. Two names that differ only in case are equal. The name keeps the spelling its author wrote. The length, the character classes, and the case rule are MDT's. The ASCII limit is deployarr's choice. See [Variables](task-sequence-engine.md#variables).
- `SettableVarName` is a `VarName` that does not start with `_`. `SetVariable` and the entries of `default_vars` take it, so a sequence cannot set a name that belongs to the agent. Conditions and `FromList` take a `VarName`, so they can still read one.
- `StepFiles` keeps its list private, and `StepFiles::new` rejects two files whose names are equal in any case, because Windows does not assume that names differ by case alone ([Naming Files, Paths, and Namespaces](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)). The JSON is a plain array of files.
- `DefaultVars` keeps its list private, and `DefaultVars::new` rejects two entries whose names are equal in any case. Code that builds a sequence, such as an importer or the editor, therefore cannot write a `default_vars` list that the parser would reject. The JSON is a plain array of entries. `DefaultVars::apply` applies the entries to a `Vars` as the server does, in list order and with no process environment, as [Variables](task-sequence-engine.md#variables) says. When an entry fails, it leaves the `Vars` as it found them, so no caller sees a list that applied in part (design decision).
- `NonEmpty<T>` holds at least one item. `All`, `Any`, and the success list of `ExitCodes` use it, so none of them can be empty.
- `DiskLayoutId`, `OsImageRef`, `UnattendTemplateId`, `ContentRef`, `AppId`, and `JoinPasswordRef` are strings that reject an empty value.
- A `SecretRef` names a secret file field of the add-on that expanded the step, never the secret's value. The server holds the secret. In JSON it is an object such as `{"source": "step_config", "field": "package"}`. `source` is `step_config`, `join_profile`, or `addon_settings`, and `field` is a form field key (see [Configuration, secrets, and data](add-ons.md#configuration-secrets-and-data)). The owner chose this shape on [#189](https://github.com/Tsukidy/deployarr/issues/189#issuecomment-6961472433).
- A `SecretRef` holds no add-on ID. The server finds the add-on and the config from the deployment and the node, as it does for `ServerCall`, so a reference cannot name another add-on's field. `plan` checks that the source fits the step that the expansion replaces. See [Task sequences stay loadable](add-ons.md#task-sequences-stay-loadable).
- The parser rejects a `SecretRef` with an unknown key, an unknown source such as `add_on_settings`, or an empty field key. It also rejects a bare string, the shape that `SecretRef` had before [#189](https://github.com/Tsukidy/deployarr/issues/189). Each error gives the full path, such as `root.children[1].step.action.add_provisioning_package.package.source`.
- A `JoinPasswordRef` names the join account's password in a `Domain` join profile, a secret that the server stores with the profile. A `Domain` profile belongs to the base, not to an add-on, so its password gets its own type and stays a non-empty string in JSON (owner decision on [#189](https://github.com/Tsukidy/deployarr/issues/189#issuecomment-6961472433)). See [Directory join](directory-join.md#directory-join).
- A step file's `FileName` holds 1 to 255 ASCII letters, digits, `.`, `_`, or `-`, and does not end with `.`. The part before its first `.` is not a name that Windows reserves for a device, such as `NUL`, in any case. Windows treats `NUL.txt` as `NUL` and advises against a name that ends with a period ([Naming Files, Paths, and Namespaces](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)). A step file's name is therefore one file in the step folder and never a path.
- `DiskSelector` has one rule so far, the only internal, non-removable disk. A PC with two or more such disks has no target disk, as [Disk layout and boot files](disk-layout-and-boot-files.md#disk-layout-and-boot-files) says.
- `MemoryCheck`, `DiskCheck`, and `ProcessorCheck` each hold a minimum and a `mode`, so the JSON for one is an object such as `{"min_mib": 4096, "mode": "fail"}`. The `uefi`, `tpm_2_0`, and `secure_boot` checks have no minimum, so each is a bare `CheckMode`, such as `"warn"`.
- `min_mib` is in mebibytes of 2^20 bytes, so the Windows 11 default 4096 is 4 GiB, and the Windows 10 and Server default 2048 is 2 GiB. `min_gb` is in decimal gigabytes of 10^9 bytes, the unit that disks are sold in, because a disk sold as 64 GB holds less than 64 GiB. `min_cores` counts processor cores.
- `max_runtime_secs` is a whole number of seconds and is never zero, because a zero limit fails every run. An earlier sketch had `max_runtime: Option<Duration>`. serde writes a `Duration` as an object with `secs` and `nanos`. deployarr limits a step in whole seconds, so the limit is one JSON integer and the field name carries the unit.
- `wait_secs` in `EnableBitLocker` follows the same rule. `SuspendRestarts` keeps its count private, and `SuspendRestarts::new` rejects a count outside 1 to 15. Its JSON is a bare integer. [BitLocker](bitlocker.md#bitlocker) gives the meaning of each setting.
- `UpdateTimeouts` follows the same rules as `max_runtime_secs`. Each limit is whole seconds and never zero, and `max_passes` is never zero either. See [Windows Update](windows-update.md#windows-update).
- `WsusUrl` is an `http` or `https` URL, such as `https://wsus.example.com:8531`. The parser rejects an empty value, any other scheme, and a URL with user information such as `user:pass@`, so a credential never reaches the registry or a log. `UpdateExclusion::Kb` holds a KB article number without the `KB` prefix, and `UpdateId` holds an update ID, written as a GUID without braces.
- The `WsusUrl` parser reads the authority from after `//` up to the first `/`, `?`, or `#` ([RFC 3986, section 3.2](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.2)).
- The owner decided that the parser rejects an `@` anywhere in a `WsusUrl` ([#173](https://github.com/Tsukidy/deployarr/issues/173#issuecomment-6964618653)). An `@` in the authority ends user information ([RFC 3986, section 3.2.1](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.2.1)). A user name or password with an unencoded `#`, `/`, or `?` ends the authority early, so its `@` falls after the authority. The rule still rejects that URL, as in `https://admin:123#x@wsus.example.com`. The rule is stricter than RFC 3986, which allows an `@` in a path, a query, or a fragment ([RFC 3986, section 3.3](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.3), [section 3.4](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.4), [section 3.5](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.5)).
- The parser rejects a `WsusUrl` with no host. An `http` or `https` URI must name one ([RFC 9110, section 4.2.1](https://www.rfc-editor.org/rfc/rfc9110.html#section-4.2.1), [section 4.2.2](https://www.rfc-editor.org/rfc/rfc9110.html#section-4.2.2)).
- The parser rejects a `[` without its `]`, a bracket anywhere else in the URL, and text after the `]` other than a `:` and a port. Brackets appear only around an IP literal host ([RFC 3986, section 3.2.2](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.2.2)).
- The parser rejects an IP literal that is not an IPv6 address, such as `https://[hello]:8531`. RFC 3986 also allows a future format that starts with a version flag, such as `[v1.fe]`. It advises an application that does not know the version flag to return an error (the same section). deployarr knows no version flag, so the parser rejects that format too.
- The parser rejects a port that holds anything but digits. A port is a decimal number ([RFC 3986, section 3.2.3](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.2.3)).
- The parser rejects a port above 65535. An `http` or `https` port is a TCP port ([RFC 9110, section 4.2.1](https://www.rfc-editor.org/rfc/rfc9110.html#section-4.2.1), [section 4.2.2](https://www.rfc-editor.org/rfc/rfc9110.html#section-4.2.2)). A TCP port is 16 bits ([RFC 9293, section 3.1](https://www.rfc-editor.org/rfc/rfc9293.html#section-3.1)).
- An empty port after the `:` means the scheme's default port (the same RFC 9110 sections), so the parser accepts it.
- The parser rejects a second `#`, as in `https://wsus.example.com/#a#b`. The first `#` starts the fragment, and a fragment holds only path characters, `/`, and `?` ([RFC 3986, section 3.5](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.5)). No path character is a `#` ([section 3.3](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.3)).
- The parser accepts only ASCII letters, digits, and the symbols `-._~:/?#[]@!$&'()*+,;=%`. A URI holds only those characters ([RFC 3986, section 2](https://www.rfc-editor.org/rfc/rfc3986.html#section-2), [section 2.2](https://www.rfc-editor.org/rfc/rfc3986.html#section-2.2), [section 2.3](https://www.rfc-editor.org/rfc/rfc3986.html#section-2.3)). The parser therefore rejects a space, a control character, a character outside ASCII, and the symbols `"`, `<`, `>`, `\`, `^`, `` ` ``, `{`, `|`, and `}`. A URL written with a Windows backslash, as in `https://wsus.example.com\path`, fails.
- The parser rejects a `%` without two hex digits after it. A `%` in a URI starts a percent-encoded byte ([RFC 3986, section 2.1](https://www.rfc-editor.org/rfc/rfc3986.html#section-2.1)).
- The parser accepts the scheme in any case, as [RFC 3986, section 3.1](https://www.rfc-editor.org/rfc/rfc3986.html#section-3.1) asks. The owner decided that the serializer normalizes only the scheme ([#173](https://github.com/Tsukidy/deployarr/issues/173#issuecomment-6964618653)). It writes the scheme in lower case, its canonical form. It keeps the host, the port, the path, and the rest of the URL as the author wrote them.
- No `WsusUrl` error repeats the text. No error at `source` repeats a string written there either. serde's errors repeat an unknown source, such as a URL in place of `{"wsus": ...}`, and a value after `windows_update`, so the parser writes its own errors for both.
- `ExitCodes` holds `i32` values. Windows returns a process's exit code as a 32-bit `DWORD` ([GetExitCodeProcess](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getexitcodeprocess)), and an `i32` holds those 32 bits. An exit code at or above `0x80000000` is written as its signed value, so `0x80070005` is `-2147024891`. The unsigned spelling fails to parse. An HRESULT is a `LONG`, a 32-bit signed integer ([Windows Data Types](https://learn.microsoft.com/en-us/windows/win32/winprog/windows-data-types)), so the signed value is also the HRESULT's own value.
- `ExitCodes` keeps its fields private, and `ExitCodes::new` rejects a code that is in both `success` and `reboot`. A code means success, or success and then a reboot, never both.
- `Test<T>` carries an operator together with its operand. `Exists` and `NotExists` take no operand, and every other operator takes one, so a `Var` or `Registry` condition can neither lack the operand it needs nor carry one that it ignores. A `Var` condition compares against a `NonEmptyTemplate`, because `NotExists` is the test for an empty variable.
- A `File` or `Folder` condition's path is a `PathTemplate`, a `Registry` condition's key is a `RegKeyTemplate`, and a `Wmi` condition's query is a `QueryTemplate`. Each is a `Template` that rejects empty text, so `RegistryCondition::new` cannot build a condition with an empty key, and code that builds a sequence, such as an importer or the editor, cannot hold an empty path, key, or query. Each type has its own error, which names its text, such as `a registry key must not be empty`. A `NonEmptyTemplate` is not used here, because its error speaks of text to compare against. Text of only white space is not empty. The JSON of each is a string, as for a `Template`. The owner chose to reject empty text on [#327](https://github.com/Tsukidy/deployarr/issues/327#issuecomment-7015275901). [Conditions](task-sequence-engine.md#conditions) gives what the agent does with a path, key, or query that substitutes to empty text.
- `RegKeyTemplate` also rejects a key whose hive is fixed text and is not one of the four full hive names. The hive is fixed text when no `%` comes before the key's first `\`, or when the key has neither `%` nor `\`. Such a key must start with `HKEY_LOCAL_MACHINE\`, `HKEY_CURRENT_USER\`, `HKEY_CURRENT_CONFIG\`, or `HKEY_USERS\`, with ASCII letters in any case. So `HKLM\SOFTWARE`, `HKLM\%Sub%`, `HKEY_CLASSES_ROOT\.txt`, `HKEY_LOCAL_MACHINE`, a key of only white space, and a key with white space before its hive name fail. `RegistryCondition::new` takes a `RegKeyTemplate`, so it cannot build a condition with such a key either. The error is `RegKeyError`. Its `Empty` variant keeps the message `a registry key must not be empty`, and empty text gives it, not `Hive`. A key such as `%Root%\SOFTWARE` or `%Key%` passes, and the agent checks its hive after substitution. [Conditions](task-sequence-engine.md#conditions) gives the rule. The owner chose it on [#355](https://github.com/Tsukidy/deployarr/issues/355#issuecomment-7022628632).
- A `Wmi` condition's namespace is a `WmiNamespace`, a string that rejects empty text, as `RegValueName` does. It is not a `Template`, because the agent never substitutes the namespace. Code that builds a sequence, such as an importer or the editor, therefore cannot hold an empty namespace. Its error is `a WMI namespace must not be empty`. Text of only white space is not empty. The JSON is a string. The owner chose to reject an empty namespace on [#323](https://github.com/Tsukidy/deployarr/issues/323#issuecomment-7015212947). [Conditions](task-sequence-engine.md#conditions) gives why the agent needs no run-time check for one.
- `RegistryCondition` keeps its fields private, and `RegistryCondition::new` rejects a test other than `Exists` or `NotExists` that names no value, because a key has no data to compare. With no value name, `Exists` and `NotExists` test the key. `RegValueName` and `RegText` reject empty text, so a `Registry` condition never names an empty value and never compares against empty text. Code that builds a sequence therefore cannot write a `registry` condition that the parser would reject.
- `RegistryCondition::new` also rejects a value type on a condition that names no value, because a key has no type. Its message says that a value type needs a value name. When the test also takes data, `new` returns the comparison's error instead. MDT ignores `Type` on a test of the key, so this loses nothing that MDT can express (see [Conditions](task-sequence-engine.md#conditions)).
- `RegType` names the type that a `Registry` condition's value must have. Its seven variants, `None`, `Sz`, `ExpandSz`, `Binary`, `Dword`, `MultiSz`, and `Qword`, stand for `REG_NONE`, `REG_SZ`, `REG_EXPAND_SZ`, `REG_BINARY`, `REG_DWORD`, `REG_MULTI_SZ`, and `REG_QWORD`, the seven types that MDT maps a condition's `Type` to (`TsCore!0x1801ab134`). Their type numbers are 0, 1, 2, 3, 4, 7, and 11 ([MS-RPRN Registry Type Values](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rprn/25cce700-7fcf-4bb6-a2f3-0f6d08430a55)). MDT's mapping returns the same numbers (`TsCore!0x1801ab134`). The owner chose the optional value type on [#277](https://github.com/Tsukidy/deployarr/issues/277#issuecomment-6988081213). [Conditions](task-sequence-engine.md#conditions) gives how the evaluator uses it.
- `Comparison<T>` takes only the six operators of `CompareOp`, so a file version or timestamp comparison cannot use `Like`, `Exists`, or `NotExists`.
- `Comparison<T>` has named `op` and `value` fields. An earlier sketch had the tuple `(CompareOp, T)`. serde writes a tuple as a JSON array, so a parse error would point at `version[1]`. With named fields it points at `version.value`.
- `FileVersion` is written as `a.b.c.d` and orders by its four fields.
- `Timestamp` is written in RFC 3339, such as `2026-01-31T08:00:00Z`. An earlier sketch had `DateTime` and named no format. RFC 3339 requires a UTC offset, so every value names one instant.
- The core crate parses a `Timestamp` with the `time` crate and writes the text itself, because `time`'s formatter needs `std`. It writes the same text that `time` writes. A fraction of a second loses its trailing zeros, and a zero offset is `Z`.
- `MsiProduct` is written as a GUID without braces. `RegData` is written as a bare JSON string or integer.
- A `Registry` condition reads `REG_DWORD`, `REG_QWORD`, `REG_SZ`, and `REG_EXPAND_SZ` values. `REG_DWORD` is a 32-bit number and `REG_QWORD` a 64-bit number ([Registry value types](https://learn.microsoft.com/en-us/windows/win32/sysinfo/registry-value-types)), and Windows declares `DWORD` and `QWORD` as unsigned ([Windows Data Types](https://learn.microsoft.com/en-us/windows/win32/winprog/windows-data-types)). `RegData::Integer` therefore holds a `u64`, which holds every value of both types, and a negative number fails to parse.

## JSON format

A task sequence is stored and sent as one JSON document. `TaskSequence::from_json` parses it into the types above.

- The top-level `schema_version` is 1. The parser rejects any other version.
- Field names and variant names are in snake case, such as `continue_on_error` and `win_pe`. `RunPowerShell` is written as `run_powershell`, `EnableBitLocker` as `enable_bitlocker`, `SuspendBitLocker` as `suspend_bitlocker`, and the secret source `AddOnSettings` as `addon_settings`. A `RegType` is written as the snake case of its Windows name: `reg_none`, `reg_sz`, `reg_expand_sz`, `reg_binary`, `reg_dword`, `reg_multi_sz`, or `reg_qword` (owner decision on [#277](https://github.com/Tsukidy/deployarr/issues/277#issuecomment-6989845415)). The parser takes no other spelling, so MDT's `REG_SZ` fails.
- A variant with data is an object with one key, the variant's name, such as `{"run_command": {"command": "ipconfig"}}`. A variant without data is a string, such as `"win_pe"`. Each node in `children` is `{"group": ...}` or `{"step": ...}`. This is serde's externally tagged form. The other choice puts a `"type"` key inside the object. serde buffers such an object before it reads the variant, so the path of a parse error stops at `action` and does not reach the field that failed.
- A field that the document omits takes its default when it has one above: `exit`, `limits`, `disk`, `checks`, every field of `install_updates`, `method`, `full_disk`, `tpm_failure`, `restarts`, and each field inside them. The six checks inside `checks` are `Option` fields, so an omitted check is unset, as the next rule says for every `Option` field. The fields inside a set `memory`, `disk`, or `processor` check have no default. A set check that leaves out its minimum or its `mode` fails at the check, such as `checks.memory`, and the error names the missing field ([Readiness check](readiness-check.md#readiness-check)). An omitted `files` list of a `RunCommand` or `RunPowerShell` action is empty (design decision), so a sequence written before step files existed still parses, and a command with no file needs no list. An omitted `Option` field is none. Every other field is required.
- An unknown field is an error, so a misspelled field name never passes as a default.
- A saved or exported sequence holds no importer notes. A note travels beside the sequence (see [Core data shapes](#core-data-shapes)), so a `notes` field is an unknown field, and the parser rejects it.
- The serializer writes every field, defaults included. A stored sequence then keeps its meaning if a default changes later.
- The checks of a `CheckReadiness` step are the exception. The serializer writes an unset check as `null`, and it stays unset. The server fills it from server config when it plans a deployment, so a stored sequence that leaves a check unset follows a later change to that default. This follows from the owner's answers on [#519](https://github.com/Tsukidy/deployarr/issues/519#issuecomment-7563553148) and [#519](https://github.com/Tsukidy/deployarr/issues/519#issuecomment-7563999878). See [Readiness check](readiness-check.md#readiness-check).
- A parse error gives the path of the field that failed, such as `root.children[0].step.action.run_command.exit.success[1]`, and the reason.
- A value that is valid but not in canonical form still parses, and the serializer writes it back in canonical form. The parser accepts a GUID only as 32 hex digits in groups of 8-4-4-4-12 separated by hyphens, in any letter case, with or without one pair of braces. The serializer writes it in lower case without braces. The parser rejects every other GUID form, such as the URN form `urn:uuid:e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21` and the 32 hex digits without hyphens, though the `uuid` crate's own parser accepts both. The owner chose this, because the accepted forms are easy to widen later and hard to narrow once imported JSON relies on them ([#235](https://github.com/Tsukidy/deployarr/issues/235#issuecomment-6981770390)). Node IDs, `MsiProduct` codes, update IDs, and deployment IDs all parse through this one rule. A deployment ID is `deployarr_core::deployment::DeploymentId`, the one type that the agent API's `deployment_id` fields and the engine's state file both hold. A `WsusUrl` whose scheme is in upper case, such as `HTTPS://`, is written with `https://`. A file version part with leading zeros, such as `010`, is written as `10`. A timestamp with a lower-case `t` or `z`, a space in place of `T`, or a `+00:00` offset is written with `T` and `Z`. Any other offset is kept. A `Var` or `Registry` test of `{"exists": null}` is written as `"exists"`, and `{"not_exists": null}` as `"not_exists"`.
- A `Var` or `Registry` condition writes its operator and operand under `test`, by the variant rule above. `"test": "exists"` takes no operand, and `"test": {"greater_equal": 26100}` takes one. A file version or timestamp comparison keeps the `op` and `value` fields.
- A `registry` condition's value type is its `value_type` field. A condition with no value type leaves the field out or sets it to `null`, so a sequence written before the field existed still parses, and `schema_version` stays 1. The serializer writes `value_type` on every `registry` condition, as `null` when there is none, as it writes `value`.
- The parser also rejects the states below. Each error path names the field that holds the state:
  - An empty success list, at `exit.success`. MDT's engine has no default, so an empty `successCodeList` fails every exit code, including 0 ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#instruction-table-and-failure-handling)).
  - A code in both `success` and `reboot`, at the code in the list that comes second, such as `exit.reboot[0]`. An omitted list takes its default first. `{"success": [0, 3010]}` with no `reboot` therefore fails at `exit`, because the default `reboot` holds 3010.
  - An empty `All` or `Any`, at `all` or `any`. MDT treats an empty OR as true, which is rarely what the author meant ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#conditions)).
  - An operand on `exists` or `not_exists`, a missing operand on any other operator, or an empty `Var` operand, at the operator, such as `test.exists`.
  - `Like`, `Exists`, or `NotExists` in a file version or timestamp comparison, at `op`.
  - A negative registry integer, at the operator that holds it.
  - A `registry` test other than `exists` or `not_exists` that names no value, because a key has no data to compare. With `value` left out, the error is at `registry`, as a clash with the default of an omitted `reboot` list fails at `exit`. With `"value": null`, it is at `registry.value` or at the operator under `registry.test`, whichever the document holds second, as a code in both exit lists fails at the second one. MDT fails a comparison without a value name when it runs (`TsCore!0x1801a6bec`).
  - A `value_type` on a `registry` condition that names no value, because a key has no type. The error paths follow the rule for a comparison that names no value. With `value` left out, the error is at `registry`. With `"value": null`, it is at `registry.value` or at `registry.value_type`, whichever the document holds second. The message says that a value type needs a value name. When the test also takes data, the parser reports the problem that it finds first, and the comparison when it finds both at once, as when `value` is left out or comes last.
  - A `value_type` that is not one of the seven names, such as `reg_link`, at `registry.value_type`.
  - A `value` of `""`, at `registry.value`, for every test. A test of the key leaves out `value` or sets it to `null`. MDT reads an empty value name as no value name, so its `Exists` tests the key and its comparisons fail (`TsCore!0x1801a6bec`).
  - String registry data of `""`, at the operator that holds it, such as `registry.test.equals`. This covers `like` too, as for a `Var` operand. MDT fails a comparison against empty data when it runs, and checks only the six comparisons (`TsCore!0x1801a6bec`).
  - A `path` of `""` in a `file` or `folder` condition, at `file.path` or `folder.path`. MDT fails a File or Folder condition whose path is empty after its expansion and trim when it runs (`TsCore!0x1801a2c77`, `TsCore!0x1801a3eb6`).
  - A `key` of `""` in a `registry` condition, at `registry.key`. MDT fails a Registry condition whose key is empty after its expansion and trim when it runs (`TsCore!0x1801a747a`).
  - A `key` in a `registry` condition whose hive is fixed text and is not one of the four full hive names, such as `HKLM\SOFTWARE`, at `registry.key` (see [Parameter types](#parameter-types)). MDT fails such a Registry condition when it runs (`TsCore!0x1801ab5c0`). See [Conditions](task-sequence-engine.md#conditions).
  - A `query` of `""` in a `wmi` condition, at `wmi.query`. MDT fails a WMI condition whose query is empty after its expansion and trims when it runs, whatever its ignore-query-failure flag says (`TsCore!0x1801aa872`).
  - A `namespace` of `""` in a `wmi` condition, at `wmi.namespace`. MDT fails a WMI condition whose namespace is empty after its expansion and trim when it runs, before it opens the namespace, whatever its ignore-query-failure flag says (`TsCore!0x1801aa7c6`).
  - A `SuspendBitLocker` count outside 1 to 15, at `restarts`.
  - A `SetVariable` step or a `default_vars` entry that names a variable that starts with `_`, at its `name`.
  - Two `default_vars` entries that name the same variable, in any case, at the second entry's name, such as `default_vars[1].name`.
  - Two step files with the same name, in any case, at the second file's name, such as `files[1].name`.
- The compiler rejects a `run_in` that the action cannot honor when the sequence is saved, so that the error names the node. See [Compile the tree into a flat program](task-sequence-engine.md#compile-the-tree-into-a-flat-program).
- The parser reads a join slot whose `run_in` does not fit its stage, and a `ServerCall` or `AddProvisioningPackage` step outside an add-on's expansion. `validate` rejects both when the sequence is saved, and `plan` rejects both when a deployment is planned. See [Task sequences stay loadable](add-ons.md#task-sequences-stay-loadable).

`crates/deployarr-core/tests/data/windows-11-pro.json` is a sample that uses every condition, and every action that `deployarr-core` implements but the ones that come from add-ons: the add-on step, the join slot, `ServerCall`, and `AddProvisioningPackage`.

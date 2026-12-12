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

MDT's editor saves most of a step's settings in the step's `<defaultVarList>` ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#task-sequence-editor-model)). The MDT importer, `deployarr.mdt-import` (see [Planned add-ons](add-ons.md#planned-add-ons)), treats those entries by how it converts the step. For a step that becomes a typed action, the entries fill the action's parameters, so `DriverInjectionMode` `AUTO` becomes the `ApplyDrivers` selection `Auto` (see [Selection](drivers.md#selection)). For a step that it imports as a placeholder, it drops the entries and adds a note that names each variable. Entries never become the sequence's `default_vars`, and the model has no step-scoped variables. MDT applies a step's list before it evaluates the step's condition, and it clears the list when the step ends. A lookup reads a step's value only when the global value is empty ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). As sequence-wide `default_vars`, the entries would leak into later steps and their conditions. The importer rules in this paragraph are triage's recommendation, which the owner accepted on [#181](https://github.com/Tsukidy/deployarr/issues/181#issuecomment-6961360165).

The owner later decided what a note holds and what happens to an entry that matches no parameter ([#181](https://github.com/Tsukidy/deployarr/issues/181#issuecomment-6966808671)). The MDT paths in this list are relative to `Source/MDT.8456` in the [MDT 8456 sources](../research/mdt-8456.md#sources).

- When the importer converts a step to a typed action, it drops each entry that matches no parameter of that action and names it in a note on the converted step, as a placeholder's note does. Restart computer's `Message` and `MessageTimeout` match no parameter of `Restart`, and Install Applications' `ApplicationSuccessCodes` matches no parameter of `InstallApplications` (`Templates/Client.xml:345-352, 387-393`).
- A note names each dropped variable and holds no values. A value can be a secret. MDT's editor saves a Run Command Line step's run-as password in plain text as `SMSTSRunCommandLineUserPassword` ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#task-sequence-editor-model)), and MDT's `CaptureOnly.xml` template holds that variable, with an empty value, in a step's `<defaultVarList>` (`Templates/CaptureOnly.xml:43-51`).
- Every importer note follows one rule for what it may name and what it never quotes. The owner chose it on [#513](https://github.com/Tsukidy/deployarr/issues/513#issuecomment-7519434224). Other notes point to this rule when they say that they hold no values.
  - A note may name the node, by its name and by its path in the draft. It may also name the MDT step or condition type, a parameter or attribute name, the MDT operator that the importer matched, the value type that the importer wrote, a variable name, a File or Folder path, a Registry key, a Registry value name, and a WMI namespace.
  - A note also says what the importer did and why. So it may name the deployarr rule that the node broke or would break, or the error that MDT reports. These come from deployarr and MDT, not from the text of the sequence.
  - A variable name, a path, a key, a value name, and a namespace are names, not values. A note never expands a `%VAR%` reference in one.
  - A note never quotes a `<defaultVarList>` entry's value, a Variable test's `Value`, a Registry test's `Data`, a File `Version`, a File or Folder `DateTime`, operator text, a Registry test's `Type` text, a WMI query, WMI flag text or attribute text, or the `Architecture`, `Version`, `Suite`, or `Operator` of an MDT OS condition. `Type` text is a value, as the owner chose on [#539](https://github.com/Tsukidy/deployarr/issues/539#issuecomment-7560671587), so a note quotes no part of it, not even a variable name in a `%VAR%` reference.
  - The reason is that a secret in an MDT sequence sits in a value, such as the run-as password in the item above, which a `<defaultVarList>` entry holds. The importer substitutes nothing, so a name, a path, a key, or a namespace holds only the text that the sequence's author wrote, with any `%VAR%` reference unexpanded. A kept condition holds the same text in the draft, and logs show templates before substitution, as [Variables](task-sequence-engine.md#variables) says. Where the importer leaves out a condition, the note is the only place in the draft that shows which path or key the dropped test read.

An importer note belongs to one step or group, which it names by its `NodeId`, and holds text that the importer writes. A note is not a field of `NodeMeta` or of any other task sequence type, so the model and the [JSON format](#json-format) hold no notes. The note travels beside the sequence. `importer.import` returns the notes with the sequence, and the host keeps them with the draft and with each version saved from it (see [Extension points](add-ons.md#extension-points)). The owner chose this on [#517](https://github.com/Tsukidy/deployarr/issues/517#issuecomment-7520197763).

The MDT importer builds a step that it imports as a placeholder by these rules. The owner chose them on [#509](https://github.com/Tsukidy/deployarr/issues/509#issuecomment-7519469300). The rule for each MDT step type says whether the importer imports the step as a placeholder, such as the rule below for a Set Task Sequence Variable step whose variable name the importer cannot convert.

- A placeholder holds `RunCommand`. No `BuiltinAction` variant exists for placeholders. Its `command` names the MDT step type, from the step's `type` attribute, such as `SMS_TaskSequence_SetVariableAction` (`Templates/CaptureOnly.xml:5`, relative to `Source/MDT.8456` in the [MDT 8456 sources](../research/mdt-8456.md#sources)), and says that the step is a placeholder. MDT's templates also hold steps with no `type` attribute, such as `Check BIOS` (`Templates/Client.xml:40`). For such a step, the `command` says that the step has none (design decision). The `command` holds no values, so it quotes no `<defaultVarList>` entry and no MDT command line. Its `working_dir` is none, its `exit` and `limits` take their defaults, and its `files` is empty.
- A placeholder gets its `run_in` from the `runIn` rule below for an action that allows `WinPe`, `FullOs`, and `Either`, because `RunCommand` allows all three (see [Compile the tree into a flat program](task-sequence-engine.md#compile-the-tree-into-a-flat-program)). So the `runIn` rule never disables a placeholder for naming the environment where its action cannot run.
- A placeholder keeps the MDT step's name and `continueOnError`, as `name` and `continue_on_error`, and its place in the sequence. It keeps the condition that the importer's other rules and the OS fold in [Conditions](task-sequence-engine.md#conditions) leave, as the rules there that the owner chose on [#337](https://github.com/Tsukidy/deployarr/issues/337#issuecomment-7015266219) and [#358](https://github.com/Tsukidy/deployarr/issues/358#issuecomment-7016434334) keep a condition. A rule that leaves out a condition still leaves out the placeholder's condition. Examples are the operator text rules that the owner chose on [#312](https://github.com/Tsukidy/deployarr/issues/312#issuecomment-6993283308), the OS fold rule for a test that cannot fold or a condition that becomes false, and the #358 rule for a step with `run_in` `WinPe` whose condition holds an `InstalledMsi` or `Wmi` condition. A placeholder keeps no other MDT step setting, such as `successCodeList`, `startIn`, or the `<action>` command line, because its action does none of the MDT step's work.
- The importer sets `enabled` to false on every placeholder, whatever MDT's `disable` attribute says. A placeholder counts as one that an importer rule disabled. That includes a placeholder whose `disable` text is `true`, which is the exception to the `disable` rule below for a node that MDT disabled. A placeholder holds `RunCommand`, so disabling it removes no `ApplyOsImage`, `PartitionDisk`, `Restart`, add-on step, or join slot from program order. So disabling a placeholder never makes `validate` fail a later node, and the rules in [Conditions](task-sequence-engine.md#conditions) for a node that an importer rule disabled, which the owner chose on #337, disable no node because of it. A later node that fails because the MDT step became a placeholder fails whether or not the placeholder is enabled. The rules in Conditions for a node that the MDT sequence itself makes `validate` fail, which the owner chose on #358, cover that node. Their note on that node names the placeholder, by its name and by its path in the draft, and says that the importer imported the MDT step as a placeholder, which the owner chose on [#557](https://github.com/Tsukidy/deployarr/issues/557#issuecomment-7568072822). No PC runs a placeholder, the draft stays savable, and the admin sees the step at import. This follows the rules that disable a node and add a note, which the owner chose on #312, [#341](https://github.com/Tsukidy/deployarr/issues/341#issuecomment-7022536804), and [#365](https://github.com/Tsukidy/deployarr/issues/365#issuecomment-7508082019).
- The importer adds a note on the placeholder. The note says that the importer did not convert the step and disabled it. It names the MDT step type and each dropped `<defaultVarList>` variable. When the OS fold made the step's whole condition true, the note also says that the OS fold removed the condition, by the OS fold rule in [Conditions](task-sequence-engine.md#conditions). The note holds no values, by the rule above. The importer adds one note on the step that gives every reason, such as the reason that the rules below give for a Set Task Sequence Variable step.
- These rules depart from MDT for a step that MDT does not disable. MDT's engine keeps a disabled step in its table with a flag ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#instruction-table-and-failure-handling)), and evaluates a condition when the run reaches its group or step ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#conditions)). So MDT runs an enabled step when the run reaches it and its condition holds. deployarr never runs a placeholder until an admin replaces its action and turns it back on.

The MDT importer reads the variable name of MDT's Set Task Sequence Variable step by these rules. The owner chose them on [#365](https://github.com/Tsukidy/deployarr/issues/365#issuecomment-7508082019). The importer turns that step into `SetVariable`, whose `name` is a `SettableVarName`, a `VarName` that does not start with `_`. A `VarName` holds 1 to 256 ASCII letters, digits, `_`, or `-` (see [Parameter types](#parameter-types)). The host validates the sequence that an importer returns (see [Extension points](add-ons.md#extension-points)), so the importer cannot copy a name that `SettableVarName` rejects. These rules cover only the name. They do not cover the step's value.

- The importer reads the name from the step's `<defaultVarList>`, as it reads the step's other settings. MDT keeps the name in a `<defaultVarList>` variable called `VariableName`. MDT's `CaptureOnly.xml` template holds a `SMS_TaskSequence_SetVariableAction` step with a `VariableName` entry, and the step runs `ZTISetVariable.wsf`, which sets the variable that `VariableName` names (`Templates/CaptureOnly.xml:5-11`, `scripts/ZTISetVariable.wsf:64-65`, relative to `Source/MDT.8456` in the [MDT 8456 sources](../research/mdt-8456.md#sources)). ConfigMgr names this step's property `VariableName` too ([ConfigMgr 2509 step catalog](../research/configmgr-2509-osd/task-sequence-steps.md#properties-and-the-task-sequence-variables-they-set)).
- The importer trims white space, as [Conditions](task-sequence-engine.md#conditions) defines it, at both ends of the name. When the trimmed name is a valid `SettableVarName`, the importer fills `SetVariable`'s `name` with it. It changes nothing else in the name. MDT's variable store takes a name of 1 to 256 letters, digits, `_`, or `-` after trimming ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). MDT trims the name twice before the store keys it. The COM object's `put_Value` checks the name with `CheckVariableName` (`TsCore!0x18012c52c`), which checks a copy of the name that `CCM::Utility::String::trimLeft` and `trimRight` trimmed. These two remove exactly U+0020, U+0009, U+000D, and U+000A, the white space that the importer trims ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#ccmcoredll-string-helpers)). When the check passes, `put_Value` passes the name, as the script gave it, to the store's `setValue`, which converts it to UTF-8 and trims it again before it uses it as the key. This trim drops each byte at either end that is not greater than `0x20` as a signed byte (`TsCore!0x180136e7c`, [MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). The check refuses a name that holds a unit other than `_` or `-` for which `iswalnum` returns 0. `msvcr120.dll`'s `iswalnum` passes no control character from U+0000 to U+001F or from U+007F to U+009F, so the check refuses every other control character ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). So for an ASCII name that the check passes, the store keys the variable by the name after the importer's trim. That MDT's step sets its variable through `put_Value` is inferred, because the reference did not trace how a VBScript assignment reaches `put_Value`. The two trims can then differ only for a character outside ASCII at an end of the name, which the key trim drops. The check passes most letters and digits outside ASCII, such as `é` (U+00E9), so the key trim drops such a character at an end of the name, and the store refuses a name made only of them ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). The importer cannot convert a name that holds such a character, by the cases below. The owner chose the same trim for a Variable condition's name on [#341](https://github.com/Tsukidy/deployarr/issues/341#issuecomment-7022536804).
- The importer cannot convert any other name. These are the cases, each after the trim:
  - An empty name, such as one made only of white space, or a step whose `<defaultVarList>` holds no name entry.
  - A name that starts with `_`.
  - A name that holds `%`, such as a `%VAR%` reference. If MDT expands such a name, it does so only when the step runs, so the importer cannot know the result.
  - A name longer than 256 characters.
  - A name with any other character, such as a space or a `.` inside it, or a letter outside ASCII. A character that the trim keeps at an end, such as U+00A0, counts too.
- For a name that it cannot convert, the importer imports the step as a placeholder, by the placeholder rules above. So the step holds `RunCommand`, its `enabled` is false, and it keeps its place in the sequence. The step counts as one that an importer rule disabled. The placeholder rules above say how the rules in [Conditions](task-sequence-engine.md#conditions) for such a node, which the owner chose on [#337](https://github.com/Tsukidy/deployarr/issues/337#issuecomment-7015266219), and for a node that the MDT sequence itself makes `validate` fail, which the owner chose on [#358](https://github.com/Tsukidy/deployarr/issues/358#issuecomment-7016434334), treat the nodes after it. This follows the [#341](https://github.com/Tsukidy/deployarr/issues/341#issuecomment-7022536804) rule for a Variable condition's name, and the rules that disable a node and add a note, which the owner chose on [#312](https://github.com/Tsukidy/deployarr/issues/312#issuecomment-6993283308), [#327](https://github.com/Tsukidy/deployarr/issues/327#issuecomment-7015275901), [#331](https://github.com/Tsukidy/deployarr/issues/331#issuecomment-7002491396), and [#356](https://github.com/Tsukidy/deployarr/issues/356#issuecomment-7016389919). The draft stays savable, and the admin sees the problem at import, before any PC runs the step.
- The importer adds a note on the step. The note says that the importer did not convert the step because its variable name is not a valid deployarr variable name that a sequence can set. It says which case above applies: the name is empty, starts with `_`, holds `%`, is longer than 256 characters, or holds another character. It names the variable name after the trim, as the #341 note does, because a name is not a value. It holds no values, so it leaves out the step's value, as the notes above do. The placeholder also gets the placeholder note above, which names the MDT step type and each dropped `<defaultVarList>` variable. The importer adds one note on the step that gives every reason.
- These rules depart from MDT. MDT runs the step when the run reaches it. deployarr runs the step only after an admin fixes it and turns it back on.
  - For the names other than one that holds `%`, the [MDT 8456 reference](../research/mdt-8456.md#result-for-each-name) records MDT's result in Lite Touch. MDT's step sets the variable in the engine's store, in `VARIABLES.DAT`, and in its script's own process environment ([MDT 8456 reference](../research/mdt-8456.md#where-the-script-stores-the-variable)). The store refuses an empty name, a name that starts with `_`, a name longer than 256 characters, and a name with another character, unless each such character is a letter or digit outside ASCII that its check passes. It then stores nothing, and the script hides the error ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables), [MDT 8456 reference](../research/mdt-8456.md#where-the-script-stores-the-variable)).
    - For a name that starts with `_`, a name longer than 256 characters, and a name with another character, MDT's step most likely reports success, except as the next items say. MDT's engine does not set the variable. Only `VARIABLES.DAT` keeps it, and MDT's scripts can read it there.
    - For a name made only of white space, MDT's engine refuses the name, `VARIABLES.DAT` keeps it with the white space as its name, and the step most likely reports success (inferred).
    - For a name that is empty before the trim, or a step with no `VariableName` entry, and for a name that holds `=`, MDT's engine refuses the name and `VARIABLES.DAT` keeps it. MDT's step then most likely fails, because the process environment refuses the name too ([WinPE 10.1.26100.9457 reference](../research/winpe-10.1.26100.9457.md#process-environment-names)). A name whose only `=` is its first character before the trim is the exception, and for it the step most likely reports success.
    - For most names that hold `'`, MDT's step most likely fails, and no store keeps the variable (inferred). A name that still forms a valid query after `SetDat` upper-cases it instead overwrites another variable in `VARIABLES.DAT`, or adds itself there when it matches none (inferred).
    - MDT's engine takes most letters and digits outside ASCII, such as `é`, and so sets the variable. It drops such a character at either end of the name, so it can set the variable under a shorter name. So for a name that MDT's engine takes this way, MDT's engine holds a variable that deployarr's disabled placeholder never sets.
    - For the other names, deployarr's disabled placeholder loses no variable that MDT's engine would hold. Under MDT, except for a name that holds `'`, a script that reads the variable through `ZTIUtility.vbs` still gets the value from `VARIABLES.DAT`. The engine's own lookups, such as a Variable condition or `%VAR%` expansion in a command line, find no value (inferred).
    - The reference did not analyze the case where MDT's `SetDat` falls back from MSXML 6.0 to an older MSXML. So these rules make no claim about MDT's result for a name that holds `'` in that case.
  - For a name that holds `%`, MDT most likely expands `%VAR%` in the name before it sets the variable (inferred). MDT's step script reads `VariableName` through the task sequence environment COM object, `Microsoft.SMS.TSEnvironment` (`scripts/ZTISetVariable.wsf:64-65`, `scripts/ZTIUtility.vbs:877, 891-898, 1115-1123`), and scripts always receive expanded values from it ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#variables)). MDT can set the variable that the expanded name gives, and deployarr sets none.

The MDT importer reads MDT's `disable` and `runIn` attributes by these rules. The owner chose them on [#364](https://github.com/Tsukidy/deployarr/issues/364#issuecomment-7022596778). A `<group>` and a `<step>` carry `disable`, and a `<step>` carries `runIn`. `Client.xml` uses the `runIn` values `WinPE` and `WinPEandFullOS` ([MDT 8456 reference](../research/mdt-8456.md#task-sequence-format)).

- The importer first trims white space, as [Conditions](task-sequence-engine.md#conditions) defines it, at both ends of the `disable` and `runIn` text. It trims a WMI condition's ignore-query-failure text the same way. That MDT trims these two attributes is inferred. MDT's condition parser reads its attributes through `CCM::Utility::XML::Node::getAttribute`, which returns the attribute node's MSXML `text` property, and Microsoft documents that `text` trims white space at both ends ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#conditions)). The reference does not record how MDT's step and group parsers read `disable` and `runIn`. If they read them the same way, MDT most likely trims them too.
- After the trim, the importer sets `enabled` to false only when the `disable` text is exactly `true`, in that letter case. Any other text, and no `disable` attribute, leaves the node enabled. This follows MDT, which keeps a disabled group or step in its instruction table with a flag, and sets the flag only when `disable` is exactly `true` (`TsCore!0x18019d2b8`, `TsCore!0x18019dacc`, [MDT 8450 binaries reference](../research/mdt-8450-binaries.md#instruction-table-and-failure-handling)). A group that the importer disables this way takes its children with it, because the compiler drops disabled nodes.
  - When the trimmed text is `true` in another letter case, such as `True`, the importer leaves the node enabled and adds a note on it. MDT leaves that node enabled too, and its author most likely meant to disable it.
  - A node that the importer disables this way is a node that MDT disabled, not one that an importer rule disabled. In [Conditions](task-sequence-engine.md#conditions), the rules for a node that the MDT sequence itself makes `validate` fail, which the owner chose on [#358](https://github.com/Tsukidy/deployarr/issues/358#issuecomment-7016434334), cover the nodes after it. The rules for a node that an importer rule disabled, which the owner chose on [#337](https://github.com/Tsukidy/deployarr/issues/337#issuecomment-7015266219), do not. A placeholder is the exception. It counts as one that an importer rule disabled whatever its `disable` text says, by the placeholder rules above.
- For a step whose action allows `WinPe`, `FullOs`, and `Either`, such as `RunCommand` or `Restart`, the importer reads the trimmed `runIn` text. `WinPE` becomes `WinPe`, and `FullOS` becomes `FullOs`. Any other text, `WinPEandFullOS` included, and no `runIn` attribute become `Either`. This follows MDT, which limits a step only for `runIn` `WinPE` or `FullOS`. A step with `WinPE` that MDT's engine reaches in the full OS, or with `FullOS` that it reaches in WinPE, fails with error `0x80070032`. Any other value places no limit (`TsManager!0x1400327cc`, [MDT 8450 binaries reference](../research/mdt-8450-binaries.md#instruction-table-and-failure-handling)).
  - The importer matches `WinPE` and `FullOS` exactly, in that letter case. That MDT matches them exactly is inferred from the reference's wording. The reference records no letter case rule for `runIn`.
  - That a missing `runIn` places no limit in MDT is inferred, because the reference records no read of a missing `runIn`.
  - When the trimmed text matches `WinPE` or `FullOS` only in another letter case, such as `winpe`, the step gets `Either`, and the importer adds a note on it. The note says that MDT's letter case rule for `runIn` is not recorded, so MDT may limit the step to that environment.
- For a step whose action allows one `run_in`, the importer gives the action that `run_in`, whatever `runIn` says. Each action in the table in [Compile the tree into a flat program](task-sequence-engine.md#compile-the-tree-into-a-flat-program) allows either one value or all three. So an `ApplyOsImage` step gets `WinPe`, and an `InstallApplications` step gets `FullOs`.
  - When the trimmed `runIn` names the other environment by the exact match above, such as `WinPE` on a step that becomes `InstallApplications`, the importer also sets `enabled` to false and adds a note on the step. The step keeps the condition that the rules in [Conditions](task-sequence-engine.md#conditions) leave, including the OS fold that the owner chose on [#291](https://github.com/Tsukidy/deployarr/issues/291#issuecomment-7508081722). When the fold made the step's whole condition true, the step stays disabled with no condition, and the note also says that the OS fold removed the condition. The owner chose this on [#515](https://github.com/Tsukidy/deployarr/issues/515#issuecomment-7519444939). MDT fails such a step with `0x80070032` when its engine reaches it in the environment that the action needs, and the action cannot run in the other one.
  - `WinPEandFullOS`, no `runIn`, and any other text place no limit in MDT, so such a step stays enabled. MDT's editor gives every step that it adds `runIn="WinPEandFullOS"`, whatever the step does ([MDT 8450 binaries reference](../research/mdt-8450-binaries.md#task-sequence-editor-model)). So an image step that the editor added and that the importer makes `ApplyOsImage` gets `WinPe` and stays enabled, with no note.
  - The letter case note from the item above applies to these steps too. A step whose `runIn` names the other environment only in another letter case, such as `winpe` on a step that becomes `InstallApplications`, stays enabled.
  - A step that the importer disables this way counts as one that an importer rule disabled, so the rules in [Conditions](task-sequence-engine.md#conditions) for such a node cover the nodes after it.
- Every imported step, a placeholder included, therefore gets a `run_in` that its action allows. A placeholder holds `RunCommand`, so it gets its `run_in` from the item above for an action that allows all three values. The `run_in` rule in `validate` checks disabled nodes too (see [Compile the tree into a flat program](task-sequence-engine.md#compile-the-tree-into-a-flat-program)), and no imported step fails it, enabled or not. The rules in [Conditions](task-sequence-engine.md#conditions) for a node that the MDT sequence itself makes `validate` fail rely on this.
- Each note names the node, the attribute, and what the importer did. It holds no values, as the notes above do.
- These rules may depart from MDT in three places:
  - If MDT does not trim `disable` and `runIn`, text with white space around `true`, `WinPE`, or `FullOS` gives a different result than in MDT. Both readings are inferred, as the first item says.
  - The `runIn` rule may treat a letter case variant, such as `winpe`, as placing no limit where MDT limits the step (inferred). A step whose action allows all three values gets `Either`. A step whose action allows one value stays enabled, where MDT may fail it with `0x80070032`. The note shows each such step.
  - The importer disables a step whose `runIn` names the environment where its action cannot run. MDT runs such a step when its engine reaches it in the environment that its `runIn` names. No deployarr action runs it there, so deployarr never runs it until an admin fixes it and turns it back on.

The condition types match what MDT's engine evaluates, except MDT's OS condition. The MDT importer evaluates an OS condition at import time and folds its result into the node's condition, by the rule in [Conditions](task-sequence-engine.md#conditions). MDT also has make, model, location, and computer conditions, which compare by substring, so a gateway of `10.0.0.1` also matches `10.0.0.10`. deployarr expresses those as `Var` conditions on gathered facts, which compare exactly.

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
- `DefaultVars` keeps its list private, and `DefaultVars::new` rejects two entries whose names are equal in any case. Code that builds a sequence, such as an importer or the editor, therefore cannot write a `default_vars` list that the parser would reject. The JSON is a plain array of entries.
- `NonEmpty<T>` holds at least one item. `All`, `Any`, and the success list of `ExitCodes` use it, so none of them can be empty.
- `DiskLayoutId`, `OsImageRef`, `UnattendTemplateId`, `ContentRef`, `AppId`, and `JoinPasswordRef` are strings that reject an empty value.
- A `SecretRef` names a secret file field of the add-on that expanded the step, never the secret's value. The server holds the secret. In JSON it is an object such as `{"source": "step_config", "field": "package"}`. `source` is `step_config`, `join_profile`, or `addon_settings`, and `field` is a form field key (see [Configuration, secrets, and data](add-ons.md#configuration-secrets-and-data)). The owner chose this shape on [#189](https://github.com/Tsukidy/deployarr/issues/189#issuecomment-6961472433).
- A `SecretRef` holds no add-on ID. The server finds the add-on and the config from the deployment and the node, as it does for `ServerCall`, so a reference cannot name another add-on's field. `plan` checks that the source fits the step that the expansion replaces. See [Task sequences stay loadable](add-ons.md#task-sequences-stay-loadable).
- The parser rejects a `SecretRef` with an unknown key, an unknown source such as `add_on_settings`, or an empty field key. It also rejects a bare string, the shape that `SecretRef` had before [#189](https://github.com/Tsukidy/deployarr/issues/189). Each error gives the full path, such as `root.children[1].step.action.add_provisioning_package.package.source`.
- A `JoinPasswordRef` names the join account's password in a `Domain` join profile, a secret that the server stores with the profile. A `Domain` profile belongs to the base, not to an add-on, so its password gets its own type and stays a non-empty string in JSON (owner decision on [#189](https://github.com/Tsukidy/deployarr/issues/189#issuecomment-6961472433)). See [Directory join](directory-join.md#directory-join).
- A step file's `FileName` holds 1 to 255 ASCII letters, digits, `.`, `_`, or `-`, and does not end with `.`. The part before its first `.` is not a name that Windows reserves for a device, such as `NUL`, in any case. Windows treats `NUL.txt` as `NUL` and advises against a name that ends with a period ([Naming Files, Paths, and Namespaces](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)). A step file's name is therefore one file in the step folder and never a path.
- `DiskSelector` has one rule so far, the first internal, non-removable disk.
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
- A value that is valid but not in canonical form still parses, and the serializer writes it back in canonical form. The parser accepts a GUID only as 32 hex digits in groups of 8-4-4-4-12 separated by hyphens, in any letter case, with or without one pair of braces. The serializer writes it in lower case without braces. The parser rejects every other GUID form, such as the URN form `urn:uuid:e2b6a5f1-4c3d-4b2a-9f8e-7d6c5b4a3f21` and the 32 hex digits without hyphens, though the `uuid` crate's own parser accepts both. The owner chose this, because the accepted forms are easy to widen later and hard to narrow once imported JSON relies on them ([#235](https://github.com/Tsukidy/deployarr/issues/235#issuecomment-6981770390)). Node IDs, `MsiProduct` codes, and update IDs all parse through this one rule. A `WsusUrl` whose scheme is in upper case, such as `HTTPS://`, is written with `https://`. A file version part with leading zeros, such as `010`, is written as `10`. A timestamp with a lower-case `t` or `z`, a space in place of `T`, or a `+00:00` offset is written with `T` and `Z`. Any other offset is kept. A `Var` or `Registry` test of `{"exists": null}` is written as `"exists"`, and `{"not_exists": null}` as `"not_exists"`.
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

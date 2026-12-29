# Order lookup

## Identity facts

The agent reads SMBIOS directly with `GetSystemFirmwareTable('RSMB')` and parses it in the `deployarr-smbios` crate. MDT reads the serial number from `Win32_BIOS`, which is the SMBIOS type 1 system serial. Your orders record the motherboard serial, which is SMBIOS type 2, so deployarr reads types 1, 2, and 3 and keeps them as separate facts.

Custom-built PCs often carry placeholder values such as "To Be Filled By O.E.M.", "Default string", "System Serial Number", or the all-zero UUID. The identity matcher drops known placeholders, so two PCs that share a placeholder never match the same order. MDT only drops blank values.

The agent sends each value as the firmware holds it. It leaves out a serial or a UUID that the table does not hold. `Gathered::identity` in `deployarr_agent::gather` holds these facts.

- System serial, baseboard serial, and chassis serial: the text of the table. The chassis serial comes from the type 3 structure that gives the chassis type, the first one that is not a docking station or a peripheral chassis ([Chassis and VM facts](agent.md#chassis-and-vm-facts)). So a dock's serial never names the PC, and neither does the serial of a blade enclosure that comes later in the table (design decision).
- UUID: 32 upper case hex digits in groups of 8, 4, 4, 4, and 12 with `-` between them, and no braces, such as `00112233-4455-6677-8899-AABBCCDDEEFF`. Upper case matches the way deployarr writes a MAC address (design decision).
  - The first three groups are little-endian numbers in the table, and the last two groups are in byte order ([DSP0134 3.7.0](https://www.dmtf.org/sites/default/files/standards/documents/DSP0134_3.7.0.pdf), 7.2.1). So the table's bytes `33 22 11 00 55 44 77 66 88 99 AA BB CC DD EE FF` give the text above.
  - DHCP option 97 holds the table's 16 bytes after its type byte on the lab's BIOS VM ([iPXE option 97](../research/pxe-lab/ipxe-option-97.md#result)). So a comparison of the fact with option 97 decodes the option's bytes in the same way. That other firmware sends the same bytes is inferred.
- MAC addresses: see [Agent](agent.md#agent).

## Lookup chain

The server tries resolvers in a configured order and stops at the first one that returns a task sequence:

```rust
pub enum Resolver {
	PreStaged,          // machines table in deployarr's own database
	AddOn(AddOnRef),    // a resolver that an add-on declares, such as SQL order lookup by identity
	ManualList,         // the technician picks a task sequence
}
```

The chain's rules belong to the base program. An add-on resolver only answers when the chain calls it.

- In M2, the server runs only the `PreStaged` resolver, and answers no match when it finds no record. A pre-staged record is matched on the MAC address. The agent sends its adapters' MAC addresses, which it reads with `GetAdaptersAddresses` ([Owner input on #7, Q1](https://github.com/Tsukidy/deployarr/issues/7#issuecomment-7851081839)). [Pre-staged records](server.md#pre-staged-records) gives the record's form.
- The default chain is `PreStaged`, then `ManualList`. A server with no add-on runs that chain and opens no database connection besides its own SQLite file. The base binary holds the SQL drivers and uses none until an add-on asks for a connection.
- Installing an add-on does not change the chain. An admin adds its resolvers on the Order lookup screen. With the SQL order lookup add-on, the usual chain is `PreStaged`, then "by identity" on the baseboard serial, then "by order number", then `ManualList`.
- An admin can reorder the chain or remove any resolver. When the chain is saved, the server rejects an empty chain and a resolver that no installed add-on declares.
- The server runs the chain from the top each time the agent sends new prompt answers, so the chain keeps no state between calls (design decision).
- The server skips the resolver of an add-on that is not Enabled, such as one that is disabled, incompatible, revoked, or missing. The trace names the add-on's state.
- An identity resolver gets only the PC's usable identity facts, with known placeholders dropped. With none left, the server skips it. See [Add-on resolvers and wipe authority](add-ons.md#add-on-resolvers-and-wipe-authority).
- A resolver that declares a prompt and has no answer yet sends its prompt to the agent. The agent renders it. See [What runs on the PC](add-ons.md#what-runs-on-the-pc).
- A timeout, a trap, a refused host call, or a match without wipe authority counts as an error. The trace shows it, and the chain moves to the next resolver.
- The server checks that a matched task sequence exists. A variable that a match sets has a lookup match as its origin. A lookup match names its resolver, and for an add-on resolver also the add-on.

The SQL order lookup add-on maps an order row's OS identifier to a task sequence through an editable table in its settings, for example `W11-PRO -> W11-PRO-STD`. Other columns can map to variables, such as the computer name or an application list. The map lives in the add-on, not in the base, so the base never sees an OS identifier. The add-on's resolver returns a task sequence, which the server then checks (owner decision on [#130](https://github.com/Tsukidy/deployarr/issues/130)).

A barcode scanner acts as a keyboard, so a prompt in the WinPE screen, such as the order number, accepts scanner input with no extra code.

When no resolver returns a task sequence, the agent shows the PC's identity facts on a no-match screen and waits. It does not touch the disk.

## Data sources

The order database is reached only from the server. The agent never holds database credentials. MDT puts them in `CustomSettings.ini`.

A data source is a SQL connection that an add-on declares and an admin fills in on the add-on's settings page. The add-on host owns it. The host stores the address, the account, the password, and the CA certificate, opens the connection, and keeps the pool. The add-on holds only the connection's name. See [SQL connections](add-ons.md#sql-connections).

```rust
#[async_trait]
pub trait DataSource {   // inside the add-on host. No add-on sees this type
	async fn query(&self, query: &NamedQuery, params: &Params) -> Result<Vec<Row>, DataSourceError>;
}
```

- SQL Server uses `tiberius`. It signs in with a SQL login, or with Windows authentication when the deployarr server runs on Windows. No research source covers Windows authentication from a Linux server ([Spin 4.3.0 reference](../research/spin-4.3.0.md#open-questions)), and the roadmap lists the choice as an [open question](../roadmap.md#open-questions).
- PostgreSQL, MySQL, and MariaDB use `sqlx`. Recent `sqlx` releases dropped SQL Server support, which is why SQL Server has its own driver.
- An admin writes each query with named parameters, such as `SELECT os_code, order_no FROM orders WHERE board_serial = :board_serial`. The query is a `sql_text` setting of the add-on. The add-on names it and never supplies SQL. The server rewrites the names into each engine's placeholder syntax and always binds values. Values are never pasted into the SQL text.
- On MySQL and MariaDB, a named query must be a `SELECT`, which may start with a `WITH` clause. The add-on host applies the `SELECT` check in [Write guards](#write-guards) to the `sql_text` value when an admin saves the add-on's settings. Only text that passes the check becomes a `NamedQuery`.
- A lookup error or an empty result moves to the next resolver and appears in the trace. MDT logs the error and continues as if nothing happened.
- The order database is read-only to deployarr. The setup guide requires a database account that can only read. That account is the guard that holds on every engine. The engine guards and the `SELECT` check in [Write guards](#write-guards) are a second guard, and each one has limits.

### Write guards

The test results below come from runs on 2026-11-12 and 2026-11-13 with an account that may write, on PostgreSQL 16.15, MySQL 8.0.46, and MariaDB 10.11.14. Comments on [#77](https://github.com/Tsukidy/deployarr/issues/77) record the setup and every result, in the [first runs](https://github.com/Tsukidy/deployarr/issues/77#issuecomment-6839109962) and the [compound statement runs](https://github.com/Tsukidy/deployarr/issues/77#issuecomment-6845427631). The [triage on #118](https://github.com/Tsukidy/deployarr/issues/118#issuecomment-6855355335) records the runs behind the `SELECT` check below, on the same MySQL and MariaDB releases. Without a guard, that account's `INSERT`, `TRUNCATE`, and `DROP TABLE` changed the data on each engine.

The server sends each named query to PostgreSQL, MySQL, and MariaDB as one prepared statement. PostgreSQL and MySQL accept one statement in each prepared statement ([Extended Query](https://www.postgresql.org/docs/16/protocol-flow.html#PROTOCOL-FLOW-EXT-QUERY), [mysql_stmt_prepare()](https://dev.mysql.com/doc/c-api/8.0/en/mysql-stmt-prepare.html), [PREPARE Statement](https://dev.mysql.com/doc/refman/8.0/en/prepare.html)). On those two engines, a query text that holds a second statement fails before it runs. MariaDB also refused a text with two statements. A MariaDB compound statement still holds several statements in one, as shown below.

Sent as plain text, a second statement can end the guard's transaction or reset the session. It can then write. On PostgreSQL, `COMMIT; DROP TABLE orders` went as one query inside `BEGIN READ ONLY` and dropped the table. On MySQL and MariaDB, `SET SESSION TRANSACTION READ WRITE; DROP TABLE orders` went as one query under the guard below and dropped the table. Sent as a prepared statement, each text failed and changed nothing.

The guard on each engine:

- PostgreSQL. The server runs each named query in its own transaction. It opens the transaction with `BEGIN READ ONLY` and rolls it back after the query. A read-only transaction refuses `INSERT`, `UPDATE`, and `DELETE` on a table that is not temporary. It also refuses `TRUNCATE` and every `CREATE`, `ALTER`, and `DROP` command ([SET TRANSACTION](https://www.postgresql.org/docs/16/sql-set-transaction.html)). It refused every write to the database that the tests tried, including a `CALL` of a procedure that writes. A transaction per query also holds where a setting made once per connection does not. In one test, a named query ran `SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE`. Under a once-per-connection setting, the next named query on that connection then dropped a table. Under a transaction per query, the same `DROP TABLE` failed.
- MySQL and MariaDB. Before each named query, the server sets the session's transaction access mode with `SET SESSION TRANSACTION READ ONLY`. After each named query, it runs `ROLLBACK`, which ends any transaction that the query left open. Under this guard, `INSERT`, `DELETE`, `TRUNCATE`, `DROP TABLE`, and a `CALL` of a procedure that runs `TRUNCATE` each failed with error 1792 and changed nothing. Before the server sends a named query, it also applies the `SELECT` check below.
- SQL Server. deployarr relies on the read-only account alone. SQL Server has no engine-level read-only setting to fall back on (inferred in [Add-on design attacks, item 2](../research/addon-design-attacks-wasmtime-50.0.1.md#item-2-read-only-enforcement-depends-on-the-engine)). The server also runs each named query in a transaction and always rolls it back. No test shows that the rollback undoes `TRUNCATE` or `DROP TABLE`, so it does not count as a guard. The M5 integration test records whether it does.

The MySQL and MariaDB guard takes this form for two reasons:

- A read-only transaction alone does not stop DDL. A DDL statement such as `TRUNCATE TABLE` or `DROP TABLE` commits the open transaction and then runs ([Statements That Cause an Implicit Commit](https://dev.mysql.com/doc/refman/8.0/en/implicit-commit.html)). Inside `START TRANSACTION READ ONLY`, `TRUNCATE TABLE` emptied the table. `DROP TABLE` dropped it. The session's read-only access mode refuses DDL on every table. It also refuses data changes to a table that is not temporary ([Transaction Access Mode](https://dev.mysql.com/doc/refman/8.0/en/set-transaction.html#set-transaction-access-mode)).
- A setting made once per connection does not hold. A named query can run `SET SESSION TRANSACTION READ WRITE`. Under a once-per-connection setting, the next named query on that pooled connection then dropped a table. On MariaDB, a named query can also run `START TRANSACTION READ WRITE`. A session setting does not change a transaction that is already open ([Transaction Characteristic Scope](https://dev.mysql.com/doc/refman/8.0/en/set-transaction.html#set-transaction-scope)). The next named query then wrote inside that transaction. A later named query committed the write. Setting the access mode before each query stops the first case. The `ROLLBACK` after each query stops the second. MySQL 8.0 refused to prepare `START TRANSACTION`, with error 1295.

On MariaDB, two forms of named query get past that guard. Each prepares as one statement:

- A query that starts with `SET STATEMENT tx_read_only=0 FOR`. MariaDB runs the statement after `FOR` with the variable changed for that statement only. Its list of variables that cannot be set this way does not include `tx_read_only` ([SET STATEMENT](https://mariadb.com/docs/server/reference/sql-statements/administrative-sql-statements/set-commands/set-statement)). Sent as one prepared statement under the guard, it ran `INSERT`, `TRUNCATE TABLE`, and `DROP TABLE`. MySQL 8.0 refused to prepare it, with error 1064.
- A compound statement, such as `BEGIN NOT ATOMIC SET SESSION TRANSACTION READ WRITE; TRUNCATE TABLE orders; END`. A compound statement can hold several statements ([BEGIN END](https://mariadb.com/docs/server/reference/sql-statements/programmatic-compound-statements/begin-end)). A statement inside it can set the session back to read-write. A later statement inside it then writes. Sent as one prepared statement under the guard, this form ran `INSERT`, `TRUNCATE TABLE`, and `DROP TABLE`. A compound statement that held only `TRUNCATE TABLE` failed with error 1792. An account with only `SELECT` got error 1142 on the `TRUNCATE` form. MySQL 8.0 refused to prepare each form, with error 1064.

The `SELECT` check stops both forms on MySQL and MariaDB. On those two engines, the server checks the text of each named query. A named query passes the check only when both of these hold:

- The text holds no executable comment. Neither `/*!` nor `/*M!` appears anywhere in it.
- Its first word is `SELECT` or `WITH`, in any letter case. Only whitespace, ordinary comments, and one `(` may come before it. The ordinary comments are `/* ... */`, `#` up to the next line feed, and `--` followed by whitespace up to the next line feed. For the check, only a line feed ends a `#` or `--` comment. A carriage return does not.

Any other text fails the check, including text that the check cannot read, such as a `/*` with no `*/`. The failure names the reason. The add-on host applies the check to each MySQL and MariaDB `sql_text` value when an admin saves an add-on's settings, next to its check for one statement and declared parameters ([SQL connections](add-ons.md#sql-connections)). If a value fails, the host does not save the settings and shows the admin the reason. The server never sends a query that fails the check to the database. If saved settings hold one, the lookup treats it as a lookup error. It moves to the next resolver, and the reason appears in the trace. The check does not change the engine guard. The server still runs `SET SESSION TRANSACTION READ ONLY` before each named query and `ROLLBACK` after it.

The check is an allowlist. It names the text that passes, not the text that fails, for three reasons:

- MariaDB runs several kinds of block outside a stored program. Its page on them names `BEGIN`, `IF`, `CASE`, `LOOP`, `WHILE`, and `REPEAT` as the statements that may start one ([Using Compound Statements Outside of Stored Programs](https://mariadb.com/docs/server/reference/sql-statements/programmatic-compound-statements/using-compound-statements-outside-of-stored-programs)). The page leaves out `FOR`. In the [triage on #118](https://github.com/Tsukidy/deployarr/issues/118#issuecomment-6855355335), `IF`, `CASE`, `WHILE`, `REPEAT`, and `FOR` blocks that set the session back to read-write each emptied the table under the guard. A list of refused words would miss forms like the `FOR` block.
- A comment can come before the first word, and an executable comment can hide or change it. MariaDB runs the code inside `/*!...*/` and `/*M!...*/`, unless the version number in the comment rules it out ([Comment Syntax](https://mariadb.com/docs/server/reference/sql-statements/comment-syntax)). A check that skips executable comments as comments reads `/*!BEGIN NOT ATOMIC SET SESSION TRANSACTION READ WRITE; TRUNCATE TABLE orders; */ SELECT 1; END` as a `SELECT`, and that query emptied the table. A check that reads them as code reads `/*M!999999 SELECT 1 FROM orders */ BEGIN NOT ATOMIC ...` as a `SELECT`. MariaDB 10.11.14 skipped that comment, which names a later version, and the block emptied the table. So the check refuses every executable comment. This also rules out nested comments, which the Comment Syntax page says are possible in some situations. MySQL and MariaDB nest a comment only inside an executable comment. So in text that passes the check, an ordinary comment ends at its first `*/` (the `MY_LEX_LONG_COMMENT` case in `sql/sql_lex.cc` of [MariaDB 10.11.14](https://github.com/MariaDB/server/blob/mariadb-10.11.14/sql/sql_lex.cc#L2364-L2492) and [MySQL 8.0.46](https://github.com/mysql/mysql-server/blob/mysql-8.0.46/sql/sql_lex.cc#L1865-L1966)).
- MySQL and MariaDB do not end a `#` or `--` comment at a carriage return. A check that ends one there reads a `SELECT` that the server treats as part of the comment. On MariaDB, `#x`, a carriage return, `SELECT 1 FROM orders`, a line feed, and then the compound statement example above emptied the table. The same text with `-- x` in place of `#x` did too. On MySQL, `#x`, a carriage return, `SELECT 1 FROM orders`, a line feed, and `TRUNCATE TABLE orders` prepared as a `TRUNCATE`, and the guard refused it with error 1792.

Text that passes the check can still try to write, so the engine guard and the account rules stay. On MySQL, `WITH c AS (SELECT 1) DELETE FROM orders` and the same with `UPDATE` pass the check, and the guard refused both with error 1792. MariaDB 10.11.14 refused to prepare the `DELETE` form, with error 1064. On both engines, a `SELECT` of a stored function that writes failed under the guard with error 1792. `SELECT ... INTO OUTFILE` also passes the check. The rule that the account holds no `FILE` privilege covers it.

The engine guards do not stop these:

- A query that writes a file or runs a program on the database server. On MySQL and MariaDB, `SELECT ... INTO OUTFILE` wrote a file under every guard tested. On PostgreSQL, `COPY ... TO` a file and `COPY ... TO PROGRAM` both ran inside `BEGIN READ ONLY`. PostgreSQL's read-only mode "does not prevent all writes to disk" ([SET TRANSACTION](https://www.postgresql.org/docs/16/sql-set-transaction.html)).
- On MySQL and MariaDB, a call to a stored procedure that sets the session back to read-write and then writes. A procedure that runs `SET SESSION TRANSACTION READ WRITE` and then `TRUNCATE TABLE` emptied the table under every guard tested. An account with only `SELECT` and `EXECUTE` emptied it the same way, through a procedure that runs with its definer's rights. On PostgreSQL, the same kind of procedure failed inside `BEGIN READ ONLY`. On MySQL and MariaDB, the `SELECT` check refuses `CALL`, so a named query cannot call such a procedure. On MariaDB 10.11.14, a `SELECT` of a stored function that calls such a procedure failed with error 1792 under the guard.

The read-only account that the setup guide requires must also meet these rules:

- On MySQL and MariaDB, it holds neither the `FILE` privilege ([FILE](https://dev.mysql.com/doc/refman/8.0/en/privileges-provided.html#priv_file)) nor `EXECUTE` on a stored procedure that writes.
- On PostgreSQL, it is not a superuser, and it is not a member of `pg_write_server_files` or `pg_execute_server_program` ([Predefined Roles](https://www.postgresql.org/docs/16/predefined-roles.html)).

## Wipe safety

A zero-touch server can erase any PC that network-boots by mistake. deployarr erases a disk only after one of these:

- a positive identity match, from a pre-staged record or from an add-on resolver such as an order row lookup
- a technician's typed answer to an add-on resolver's prompt, such as an order number
- a technician picking a task sequence

`WipeAuthority` in `deployarr-core` holds one of four authorities. Each variant holds a type with private fields, so only the variant's constructor can build one.

- `PreStagedMatch` holds the PC's usable identity facts of the kind that a pre-staged record matched on. `WipeAuthority::from_pre_staged_match` takes the `UsableIdentity` that the server matched the record against and the `IdentityKind` that the record matched on. It returns an error when the identity holds no fact of that kind. It never takes the gathered facts. `UsableIdentity` holds no placeholder, so a placeholder never gives authority.
- `IdentityMatch` holds an add-on identity resolver and the facts of the matched kind that the server sent to it. `WipeAuthority::from_addon_match` builds it.
- `TechnicianEntry` holds an add-on resolver and the ID of the prompt that the technician answered. It does not hold the answer. `WipeAuthority::from_addon_match` builds it.
- `ManualPick` holds the ID of the task sequence that a technician picked from the manual list. `WipeAuthority::from_manual_pick` takes the task sequences that the server offered on the list and the one that the technician picked. It returns an error for a pick that the server did not offer, so a pick from an empty list is always an error.

An add-on resolver returns a match and never wipe authority. `deployarr-core` builds the authority from the fact or the answer that the server sent. See [Add-on resolvers and wipe authority](add-ons.md#add-on-resolvers-and-wipe-authority).

An unknown PC stops at an add-on's prompt, the manual list, or the no-match screen, whichever the chain reaches first, and does not touch its disk.

After a deployment succeeds, the server stops offering PXE boot to that PC's MAC address and SMBIOS UUID (DHCP option 97), until an admin re-arms it. This stops a PC that boots from the network first from reinstalling in a loop. A match on either key marks the PC as finished. For a request without option 97, the server checks the MAC address in `chaddr` alone, which every request carries. Option 61 (client identifier) is not a key. The iPXE ROM fills it with the same MAC address. OVMF sends none ([#56](https://github.com/Tsukidy/deployarr/issues/56)).

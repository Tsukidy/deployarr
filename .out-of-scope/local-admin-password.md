# Local admin password

deployarr sets no password for the local admin account that it creates on a `ReadyToUse` PC.

## Why this is out of scope

The owner decided that deployarr does not set local account passwords. "They will either be blank for the user to change later or set via the oobe" ([Owner input on #1389](https://github.com/Tsukidy/deployarr/issues/1389#issuecomment-8225828799)). In `ReadyToUse`, the account has a blank password. In `CustomerOobe`, the customer makes the account in OOBE (see [End state](../docs/architecture/end-state.md#end-state)).

With no password, the server has none to store, send, or show. The owner says "There is nothing to leak" (same owner input). This covers one password that every PC shares and a random password for each PC.

## Prior requests

- #1246: "Server: make a random local admin password for each deployment"

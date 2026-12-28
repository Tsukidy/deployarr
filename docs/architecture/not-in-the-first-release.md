# Not in the first release

These are planned for later and kept out of the first release on purpose:

- BitLocker protectors that need a PIN or a startup key (see [Enable BitLocker](bitlocker.md#enable-bitlocker))
- user state migration, the refresh scenario, and in-place upgrades
- image capture
- servicing of WinPE bases with DISM on a Windows server (see [Boot image](boot-image.md#boot-image))
- offline update and language packages
- local Group Policy packs, which an add-on step kind may provide (see [Extension points](add-ons.md#extension-points))
- an auto-logon session for installers that fail as LocalSystem (see [Handoff from WinPE to the new OS](agent.md#handoff-from-winpe-to-the-new-os))
- iPXE and wimboot over HTTP for BIOS or Secure Boot off (see [Risks to settle with a prototype first](pxe.md#risks-to-settle-with-a-prototype-first))
- multicast
- PXE across routed subnets through a DHCP relay
- IPv6 PXE
- ARM64
- Linux deployment
- vendor driver catalogs, which arrive as an add-on with API level 2 (see [Extension points](add-ons.md#extension-points))
- a PowerShell module with MDT's `TSEnv:` and `TSEnvList:` drives, for porting MDT scripts
- a desktop program for the server

The [Roadmap](../roadmap.md) lists them.

MDT's standard client task sequence, `Templates/Client.xml`, holds steps for the refresh scenario, image capture, offline packages, and Group Policy packs. A refresh starts in the old Windows, where `LiteTouch.wsf` sets `DeploymentType` to `REFRESH` by default, and the sequence's Refresh only groups run (`scripts/LiteTouch.wsf:380-389`, `Templates/Client.xml:77-94, 98-114, 257-268`). The Imaging group runs `sysprep /generalize` and captures the Windows drive to a WIM file with DISM, or every fixed drive when `BackupDrive` is `ALL` (`Templates/Client.xml:431-499`, `scripts/LTISysprep.wsf:257`, `scripts/ZTIBackup.wsf:108-185, 406-444`). The Apply Patches steps add update and language packages to the answer file for an offline install (`Templates/Client.xml:282-287, 333-338`, `scripts/ZTIPatches.wsf:16-21, 177-193`). The Apply Local GPO Package step copies a Group Policy pack from the deployment share and runs its script (`Templates/Client.xml:421-430`, `scripts/ZTIApplyGPOPack.wsf:128-146`). The owner accepted triage's recommendation on [#181](https://github.com/Tsukidy/deployarr/issues/181#issuecomment-6961360165) to keep these four out of the first release, and to merge the refresh scenario into the entry for user state migration and in-place upgrades. The MDT paths are relative to `Source/MDT.8456` in the [MDT 8456 sources](../research/mdt-8456.md#sources).

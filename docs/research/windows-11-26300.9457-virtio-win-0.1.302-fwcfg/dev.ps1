# dev.ps1, the #807 device record on the tools CD D807TOOLS. rec.cmd runs it.
# Prints every device whose instance ID starts ACPI\QEMU0002\, its driver
# properties, the FwCfg service, the signature of its image, and the fwcfg
# and qemufwcfg packages in the driver store. It changes nothing.
$ErrorActionPreference = 'Continue'
"time (UTC) " + (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')

$devs = @(Get-PnpDevice | Where-Object { $_.InstanceId -like 'ACPI\QEMU0002\*' })
"devices: $($devs.Count)"
$keys = @(
    'DEVPKEY_Device_ProblemCode', 'DEVPKEY_Device_ProblemStatus',
    'DEVPKEY_Device_DevNodeStatus', 'DEVPKEY_Device_DriverInfPath',
    'DEVPKEY_Device_DriverInfSection', 'DEVPKEY_Device_MatchingDeviceId',
    'DEVPKEY_Device_DriverVersion', 'DEVPKEY_Device_DriverDate',
    'DEVPKEY_Device_DriverProvider', 'DEVPKEY_Device_DriverDesc',
    'DEVPKEY_Device_DriverRank', 'DEVPKEY_Device_Service',
    'DEVPKEY_Device_HardwareIds', 'DEVPKEY_Device_CompatibleIds'
)
foreach ($d in $devs) {
    $d | Format-List Status, Present, Class, FriendlyName, InstanceId, Problem, ConfigManagerErrorCode, Service | Out-String -Width 200
    Get-PnpDeviceProperty -InstanceId $d.InstanceId -KeyName $keys | Format-Table -AutoSize KeyName, Type, Data | Out-String -Width 200
}

"FwCfg service"
$drv = Get-CimInstance Win32_SystemDriver -Filter "Name='FwCfg'"
if ($drv) {
    $drv | Format-List Name, State, Status, StartMode, PathName, ExitCode | Out-String -Width 200
    $p = $drv.PathName
    if ($p.StartsWith('\SystemRoot\')) { $p = $env:SystemRoot + $p.Substring(11) }
    elseif ($p.StartsWith('\??\')) { $p = $p.Substring(4) }
    elseif ($p.StartsWith('System32\')) { $p = Join-Path $env:SystemRoot $p }
    "image $p"
    Get-AuthenticodeSignature -FilePath $p | Format-List Status, StatusMessage, Path, @{ n = 'Signer'; e = { $_.SignerCertificate.Subject } } | Out-String -Width 200
} else {
    "no service FwCfg"
}

"Driver store packages with the original name fwcfg.inf or qemufwcfg.inf"
Get-WindowsDriver -Online | Where-Object { $_.OriginalFileName -match '\\(qemu)?fwcfg\.inf$' } | Format-List Driver, OriginalFileName, ClassName, ProviderName, Date, Version, BootCritical | Out-String -Width 200
"time (UTC) " + (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')

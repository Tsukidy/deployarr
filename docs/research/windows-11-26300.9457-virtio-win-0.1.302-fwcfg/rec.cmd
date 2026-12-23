@echo off
setlocal EnableExtensions
rem rec.cmd, the #807 record script on the tools CD D807TOOLS.
rem Run it in an elevated Command Prompt. It types no secret.
rem   rec.cmd <stage>             records the device state into C:\d807\<stage>\
rem   rec.cmd <stage> <package>   records into C:\d807\<stage>\pre\, runs
rem                               pnputil /add-driver <virtio-win CD>:\<package>\w11\amd64\*.inf /install
rem                               into C:\d807\<stage>\10-install.txt, waits 30 s,
rem                               and records into C:\d807\<stage>\post\
rem   rec.cmd collect             turns BitLocker off on the transfer disk
rem                               D807XFER, waits until it is fully decrypted,
rem                               and copies C:\d807 to it
rem <package> is fwcfg or qemufwcfg.
set "STAGE=%~1"
set "PKG=%~2"
set "ME=%~d0"
set "DEV=ACPI\QEMU0002\3&11583659&0"
if "%STAGE%"=="" goto usage
set "VIO="
for %%d in (D E F G H I J K L) do if exist %%d:\fwcfg\w11\amd64\fwcfg.inf set "VIO=%%d:"
set "XF="
for %%d in (D E F G H I J K L) do (vol %%d: 2>nul | find "D807XFER" >nul && set "XF=%%d:")
echo tools CD %ME%, virtio-win CD %VIO%, transfer disk %XF%
if /i "%STAGE%"=="collect" goto collect
if "%PKG%"=="" goto stageok
if /i "%PKG%"=="fwcfg" goto stageok
if /i "%PKG%"=="qemufwcfg" goto stageok
goto usage
:stageok
set "OUT=C:\d807\%STAGE%"
if exist "%OUT%" (
    echo %OUT% exists. Pick a new stage name.
    exit /b 1
)
mkdir "%OUT%"
if "%PKG%"=="" goto plain
if "%VIO%"=="" (
    echo No virtio-win CD found.
    exit /b 1
)
call :records "%OUT%\pre"
set "INF=%VIO%\%PKG%\w11\amd64\*.inf"
(
    echo time %DATE% %TIME%
    echo command pnputil /add-driver %INF% /install
) > "%OUT%\10-install.txt"
pnputil /add-driver %INF% /install >> "%OUT%\10-install.txt" 2>&1
set "RC=%ERRORLEVEL%"
>> "%OUT%\10-install.txt" echo PNPUTIL_EXIT=%RC%
>> "%OUT%\10-install.txt" echo time %DATE% %TIME%
type "%OUT%\10-install.txt"
echo Waiting 30 seconds.
ping -n 31 127.0.0.1 > nul
call :records "%OUT%\post"
copy /y C:\Windows\INF\setupapi.dev.log "%OUT%\setupapi.dev.log" > nul
set "OUT=%OUT%\post"
goto summary

:plain
call :records "%OUT%"
goto summary

:summary
echo.
echo ==== %OUT%\02-problem.txt
type "%OUT%\02-problem.txt"
echo ==== %OUT%\01-secureboot.txt
type "%OUT%\01-secureboot.txt"
echo ==== rec.cmd %STAGE% %PKG% done
exit /b 0

:records
set "D=%~1"
mkdir "%D%" 2>nul
(
    echo time %DATE% %TIME%
    ver
    whoami
    hostname
    tzutil /g
    echo.
    echo tools CD %ME%, virtio-win CD %VIO%, transfer disk %XF%
) > "%D%\00-env.txt" 2>&1
(
    powershell -NoProfile -Command Confirm-SecureBootUEFI
    reg query HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State /v UEFISecureBootEnabled
) > "%D%\01-secureboot.txt" 2>&1
pnputil /enum-devices /problem > "%D%\02-problem.txt" 2>&1
pnputil /enum-devices /instanceid "%DEV%" /deviceids /drivers > "%D%\03-device.txt" 2>&1
powershell -NoProfile -ExecutionPolicy Bypass -File "%ME%\d807\dev.ps1" > "%D%\04-device-ps.txt" 2>&1
pnputil /enum-drivers > "%D%\05-drivers.txt" 2>&1
(
    sc query FwCfg
    sc qc FwCfg
) > "%D%\06-service.txt" 2>&1
wevtutil qe Microsoft-Windows-CodeIntegrity/Operational /c:40 /rd:true /f:text > "%D%\07-ci.txt" 2>&1
> "%D%\08-time.txt" echo time %DATE% %TIME%
exit /b 0

:collect
if "%XF%"=="" (
    echo No transfer disk D807XFER found.
    exit /b 1
)
set "LOG=C:\d807\collect.txt"
>> "%LOG%" echo time %DATE% %TIME%
manage-bde -status %XF% >> "%LOG%" 2>&1
manage-bde -off %XF% >> "%LOG%" 2>&1
set /a N=0
:wait
manage-bde -status %XF% | find "Fully Decrypted" > nul && goto decrypted
set /a N+=1
if %N% GEQ 120 goto notdecrypted
ping -n 6 127.0.0.1 > nul
goto wait
:notdecrypted
echo The transfer disk is not fully decrypted after 10 minutes.
>> "%LOG%" echo not fully decrypted after 10 minutes
goto copy
:decrypted
>> "%LOG%" echo fully decrypted after %N% checks
:copy
manage-bde -status %XF% >> "%LOG%" 2>&1
>> "%LOG%" echo time %DATE% %TIME%
xcopy C:\d807 %XF%\d807\ /s /e /i /y
dir /s %XF%\
type "%LOG%"
echo ==== rec.cmd collect done
exit /b 0

:usage
echo Usage: rec.cmd ^<stage^> [fwcfg^|qemufwcfg]   or   rec.cmd collect
exit /b 2

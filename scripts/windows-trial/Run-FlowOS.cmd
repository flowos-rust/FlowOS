@echo off
setlocal EnableExtensions DisableDelayedExpansion
cd /d "%~dp0"
if not exist "flow-os.img" goto missingImage
set "QEMU="
for /f "delims=" %%Q in ('where qemu-system-x86_64.exe 2^>nul') do if not defined QEMU set "QEMU=%%Q"
if not defined QEMU if exist "%ProgramFiles%\qemu\qemu-system-x86_64.exe" set "QEMU=%ProgramFiles%\qemu\qemu-system-x86_64.exe"
if not defined QEMU if exist "%ProgramFiles(x86)%\qemu\qemu-system-x86_64.exe" set "QEMU=%ProgramFiles(x86)%\qemu\qemu-system-x86_64.exe"
if not defined QEMU if exist "%LOCALAPPDATA%\Programs\qemu\qemu-system-x86_64.exe" set "QEMU=%LOCALAPPDATA%\Programs\qemu\qemu-system-x86_64.exe"
if not defined QEMU goto missingQemu
for %%Q in ("%QEMU%") do set "QROOT=%%~dpQ"
set "CODE="
set "VARTEMPLATE="
for %%D in ("%QROOT%share" "%QROOT%share\qemu") do (
  if not defined CODE if exist "%%~D\edk2-x86_64-code.fd" if exist "%%~D\edk2-i386-vars.fd" (
    set "CODE=%%~D\edk2-x86_64-code.fd"
    set "VARTEMPLATE=%%~D\edk2-i386-vars.fd"
  )
  if not defined CODE if exist "%%~D\OVMF_CODE_4M.fd" if exist "%%~D\OVMF_VARS_4M.fd" (
    set "CODE=%%~D\OVMF_CODE_4M.fd"
    set "VARTEMPLATE=%%~D\OVMF_VARS_4M.fd"
  )
)
if not defined CODE goto missingFirmware
set "VARS=%~dp0OVMF_VARS-test.fd"
if not exist "%VARS%" copy /b "%VARTEMPLATE%" "%VARS%" >nul
if not exist "%VARS%" goto failedCopy
echo Starting an isolated snapshot of Flow OS with 512 MB RAM.
echo Changes within this test session are not saved to flow-os.img.
"%QEMU%" -machine q35 -m 512 -snapshot -drive "if=pflash,format=raw,readonly=on,file=%CODE%" -drive "if=pflash,format=raw,file=%VARS%" -netdev user,id=flownet,restrict=on -device e1000,netdev=flownet,mac=52:54:00:12:34:56,romfile= -device qemu-xhci,id=xhci -device usb-kbd,bus=xhci.0 -device usb-mouse,bus=xhci.0 -serial "file:%~dp0flow-os-serial.log" -vga none -device virtio-gpu-pci,id=gpu0 -device ahci,id=flowahci -drive "if=none,format=raw,file=%~dp0flow-os.img,id=flowdisk" -device ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1 -audiodev none,id=audio0 -device ich9-intel-hda,id=hda -device hda-output,audiodev=audio0
if errorlevel 1 (
  echo QEMU returned an error; check flow-os-serial.log.
  pause
)
exit /b
:missingImage
echo flow-os.img is missing. Extract the complete ZIP.
pause
exit /b 1
:missingQemu
echo QEMU not found. Install QEMU from its official Windows distribution.
pause
exit /b 1
:missingFirmware
echo Matching QEMU UEFI firmware pair not found.
pause
exit /b 1
:failedCopy
echo Unable to prepare firmware variables.
pause
exit /b 1

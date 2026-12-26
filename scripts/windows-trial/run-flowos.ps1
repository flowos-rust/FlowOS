$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Image = Join-Path $Here 'flow-os.img'

if (-not (Test-Path -LiteralPath $Image)) {
    Write-Host 'flow-os.img is missing. Extract the whole ZIP first.' -ForegroundColor Red
    Read-Host 'Press Enter to close'
    exit 1
}

$Candidates = @()
$FromPath = Get-Command 'qemu-system-x86_64.exe' -ErrorAction SilentlyContinue
if ($FromPath) { $Candidates += $FromPath.Source }
$Candidates += @(
    (Join-Path $env:ProgramFiles 'qemu\qemu-system-x86_64.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'qemu\qemu-system-x86_64.exe'),
    (Join-Path $env:LOCALAPPDATA 'Programs\qemu\qemu-system-x86_64.exe')
)
$Qemu = $Candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

if (-not $Qemu) {
    Write-Host 'QEMU was not found.' -ForegroundColor Yellow
    Write-Host 'Install it from PowerShell with:'
    Write-Host 'winget install --id SoftwareFreedomConservancy.QEMU -e' -ForegroundColor Cyan
    Read-Host 'Press Enter to close'
    exit 1
}

$QemuDir = Split-Path -Parent $Qemu
$FirmwareDirs = @(
    (Join-Path $QemuDir 'share'),
    (Join-Path $QemuDir 'share\qemu')
)
$Code = $null
$VarsTemplate = $null
foreach ($Dir in $FirmwareDirs) {
    $PossibleCode = Join-Path $Dir 'edk2-x86_64-code.fd'
    $PossibleVars = Join-Path $Dir 'edk2-i386-vars.fd'
    if (-not $Code -and (Test-Path -LiteralPath $PossibleCode)) { $Code = $PossibleCode }
    if (-not $VarsTemplate -and (Test-Path -LiteralPath $PossibleVars)) { $VarsTemplate = $PossibleVars }
}

if (-not $Code -or -not $VarsTemplate) {
    Write-Host 'QEMU UEFI firmware was not found beside QEMU.' -ForegroundColor Red
    Write-Host "Looked in: $($FirmwareDirs -join ', ')"
    Read-Host 'Press Enter to close'
    exit 1
}

$Vars = Join-Path $Here 'OVMF_VARS.fd'
if (-not (Test-Path -LiteralPath $Vars)) {
    Copy-Item -LiteralPath $VarsTemplate -Destination $Vars
}

$Serial = Join-Path $Here 'flow-os-serial.log'
$Args = @(
    '-machine', 'q35',
    '-m', '512',
    '-drive', "if=pflash,format=raw,readonly=on,file=$Code",
    '-drive', "if=pflash,format=raw,file=$Vars",
    '-netdev', 'user,id=flownet',
    '-device', 'e1000,netdev=flownet,mac=52:54:00:12:34:56',
    '-device', 'qemu-xhci,id=xhci',
    '-device', 'usb-kbd,bus=xhci.0',
    '-device', 'usb-mouse,bus=xhci.0',
    '-serial', "file:$Serial",
    '-vga', 'none',
    '-device', 'virtio-gpu-pci,id=gpu0',
    '-device', 'ich9-intel-hda,id=hda',
    '-device', 'hda-output',
    '-device', 'ahci,id=flowahci',
    '-drive', "if=none,format=raw,file=$Image,id=flowdisk",
    '-device', 'ide-hd,drive=flowdisk,bus=flowahci.0,bootindex=1'
)

Write-Host 'Starting Flow OS in QEMU...' -ForegroundColor Green
& $Qemu @Args
if ($LASTEXITCODE -ne 0) {
    Write-Host "QEMU exited with code $LASTEXITCODE." -ForegroundColor Red
    Read-Host 'Press Enter to close'
}

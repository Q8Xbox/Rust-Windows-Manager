# Run `rwm verify` on Windows 10 in a throwaway Hyper-V virtual machine and bring back the report.
#
#   (elevated PowerShell)
#   powershell -ExecutionPolicy Bypass -File tools\vm\win10.ps1 -Iso <Windows 10 ISO> [-Edition "Windows 10 Pro"]
#       [-Exe target\release\rwm.exe] [-VmRoot D:\VMs\rwm-win10] [-TimeoutMin 60] [-Network] [-UpdateTest] [-Keep]
#
# No installer screens: Windows is applied from the ISO straight onto a new virtual disk, with an
# answer file that skips the welcome screens, creates a local test account with a random password
# (used once, for the automatic sign-in, and never shown), and signs in to it once. At that first
# sign-in the test runs as that user, on a real desktop (unlike the Sandbox, where it runs as SYSTEM),
# elevated without a prompt; then the machine shuts down. The report is read from its disk, and the
# machine and its disk are deleted unless -Keep is given.
#
# Needs an elevated PowerShell (Hyper-V, and mounting the virtual disk). It changes nothing on this
# computer except creating, and then removing, the VM under -VmRoot. The VM window is never opened.
# -Network connects it to Hyper-V's "Default Switch" (NAT), so the DNS and connection checks have an
# adapter; without it the machine has no network at all.
param(
    [Parameter(Mandatory)][string]$Iso,
    [string]$Edition = "Windows 10 Pro",
    [string]$Exe = "target\release\rwm.exe",
    [string]$VmRoot = "D:\VMs\rwm-win10",
    [int]$TimeoutMin = 60,
    [switch]$Network,
    [switch]$UpdateTest,
    [switch]$Keep
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$exePath = (Resolve-Path (Join-Path $root $Exe)).Path
$isoPath = (Resolve-Path $Iso).Path
$out = Join-Path $root "target\win10\out"
$name = "rwm-win10-test"
$vhd = Join-Path $VmRoot "$name.vhdx"

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "run this from an elevated PowerShell (Hyper-V and mounting the virtual disk need it)"
}

# A volume's letter on a disk, assigning one when it has none.
function Get-Letter($disk, $type) {
    $p = Get-Partition -DiskNumber $disk.Number | Where-Object { $_.Type -eq $type } | Select-Object -First 1
    if (-not $p) { throw "no $type partition on disk $($disk.Number)" }
    if (-not $p.DriveLetter -or $p.DriveLetter -eq [char]0) {
        $p | Add-PartitionAccessPath -AssignDriveLetter
        $p = Get-Partition -DiskNumber $disk.Number -PartitionNumber $p.PartitionNumber
    }
    "$($p.DriveLetter):"
}

function Remove-TestVm {
    if (Get-VM -Name $name -ErrorAction SilentlyContinue) {
        Stop-VM -Name $name -TurnOff -Force -ErrorAction SilentlyContinue
        Remove-VM -Name $name -Force
    }
    if (Test-Path $vhd) {
        Dismount-VHD -Path $vhd -ErrorAction SilentlyContinue
        Remove-Item -Force $vhd
    }
    if (Test-Path $VmRoot) { Remove-Item -Recurse -Force $VmRoot -ErrorAction SilentlyContinue }
}

# ------------------------------------------------------------------ a fresh machine
Remove-TestVm
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out, $VmRoot | Out-Null

$iso = Mount-DiskImage -ImagePath $isoPath -PassThru
try {
    $src = "$(($iso | Get-Volume).DriveLetter):\sources"
    $wim = @("$src\install.wim", "$src\install.esd") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $wim) { throw "no install.wim or install.esd in $Iso" }
    $image = Get-WindowsImage -ImagePath $wim | Where-Object { $_.ImageName -eq $Edition }
    if (-not $image) {
        $names = (Get-WindowsImage -ImagePath $wim | ForEach-Object ImageName) -join ", "
        throw "no '$Edition' in this ISO; it has: $names"
    }
    $info = Get-WindowsImage -ImagePath $wim -Index $image.ImageIndex
    if ($info.Version -notlike "10.0.1*" -or [int]$info.Build -ge 22000) { throw "this ISO is not Windows 10 (build $($info.Build))" }
    $lang = @($info.Languages)[0]
    Write-Host "$($info.ImageName) $($info.Version), $lang"

    # GPT disk: EFI system, MSR, Windows
    New-VHD -Path $vhd -SizeBytes 64GB -Dynamic | Out-Null
    $disk = Mount-VHD -Path $vhd -Passthru | Get-Disk
    Initialize-Disk -Number $disk.Number -PartitionStyle GPT
    $efi = New-Partition -DiskNumber $disk.Number -Size 260MB -AssignDriveLetter
    Format-Volume -Partition $efi -FileSystem FAT32 -NewFileSystemLabel System -Confirm:$false | Out-Null
    $efi | Set-Partition -GptType "{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}"
    New-Partition -DiskNumber $disk.Number -Size 16MB -GptType "{e3c9e316-0b5c-4db8-817d-f92df00215ae}" | Out-Null
    $win = New-Partition -DiskNumber $disk.Number -UseMaximumSize -AssignDriveLetter
    Format-Volume -Partition $win -FileSystem NTFS -NewFileSystemLabel Windows -Confirm:$false | Out-Null
    $w = Get-Letter $disk "Basic"
    $s = Get-Letter $disk "System"

    Write-Host "applying Windows to the virtual disk (several minutes)..."
    dism.exe /Apply-Image /ImageFile:$wim /Index:$($image.ImageIndex) /ApplyDir:$w\ /Quiet
    if ($LASTEXITCODE -ne 0) { throw "DISM could not apply the image ($LASTEXITCODE)" }
    bcdboot.exe "$w\Windows" /s $s /f UEFI | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "bcdboot failed ($LASTEXITCODE)" }
} finally {
    Dismount-DiskImage -ImagePath $isoPath | Out-Null
}

try {
    # ------------------------------------------------------------------ inside the machine
    # Administrators elevate without a prompt in this test machine only, so the helper starts
    # silently. User Account Control stays on: the app still runs unelevated first.
    reg.exe load HKLM\RWMTEST "$w\Windows\System32\config\SOFTWARE" | Out-Null
    try {
        $policies = "HKLM\RWMTEST\Microsoft\Windows\CurrentVersion\Policies\System"
        reg.exe add $policies /v ConsentPromptBehaviorAdmin /t REG_DWORD /d 0 /f | Out-Null
        reg.exe add $policies /v PromptOnSecureDesktop /t REG_DWORD /d 0 /f | Out-Null
    } finally {
        [gc]::Collect()
        reg.exe unload HKLM\RWMTEST | Out-Null
    }

    $rwm = Join-Path $w "rwm"
    New-Item -ItemType Directory -Force $rwm | Out-Null
    Copy-Item $exePath (Join-Path $rwm "rwm.exe")
    if ($UpdateTest) {
        . (Join-Path $root "tools\release\test-release.ps1")
        New-TestRelease -ExePath $exePath -Dir (Join-Path $rwm "update-test")
    }
    # First sign-in: run the test elevated, then shut down. The marker keeps it from running twice.
    @"
@echo off
if exist C:\rwm\out\started.txt exit /b 0
mkdir C:\rwm\out
echo %USERNAME% > C:\rwm\out\started.txt
rem wait for the desktop (File Explorer) for up to ten minutes, then let it settle
for /l %%i in (1,1,120) do (
  tasklist /fi "imagename eq explorer.exe" | find /i "explorer.exe" > nul && goto shell
  timeout /t 5 /nobreak > nul
)
:shell
timeout /t 30 /nobreak > nul
powershell.exe -NoProfile -Command "Start-Process -Verb RunAs -Wait cmd.exe -ArgumentList '/c C:\rwm\test.cmd'"
shutdown.exe /s /t 10 /f
"@ | Set-Content -Encoding ascii (Join-Path $rwm "run.cmd")
    @"
@echo off
whoami /groups | findstr "S-1-16-12288 S-1-16-16384" > nul && (echo elevated) > C:\rwm\out\integrity.txt || (echo not-elevated) > C:\rwm\out\integrity.txt
copy /y C:\rwm\rwm.exe C:\Windows\Temp\rwm.exe > nul
C:\Windows\Temp\rwm.exe verify --allow-real-machine --report C:\rwm\out\report.json > C:\rwm\out\log.txt 2>&1
set RC=%ERRORLEVEL%
findstr /i /c:", Error" C:\Windows\Logs\DISM\dism.log > C:\rwm\out\dism-errors.txt 2>&1
echo %RC% > C:\rwm\out\exit.txt
"@ | Set-Content -Encoding ascii (Join-Path $rwm "test.cmd")

    # Answer file: no welcome screens, one local administrator, one automatic sign-in.
    $user = "rwmtest"
    $bytes = New-Object byte[] 18
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $password = [Convert]::ToBase64String($bytes) -replace '[+/=]', 'x'
    $arch = 'processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State"'
    $unattend = @"
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend">
  <settings pass="specialize">
    <component name="Microsoft-Windows-Shell-Setup" $arch>
      <ComputerName>RWM-WIN10</ComputerName>
    </component>
  </settings>
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" $arch>
      <InputLocale>0409:00000409</InputLocale>
      <SystemLocale>$lang</SystemLocale>
      <UILanguage>$lang</UILanguage>
      <UserLocale>$lang</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" $arch>
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideLocalAccountScreen>true</HideLocalAccountScreen>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <NetworkLocation>Work</NetworkLocation>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Name>$user</Name>
            <Group>Administrators</Group>
            <Password><Value>$password</Value><PlainText>true</PlainText></Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
      <AutoLogon>
        <Enabled>true</Enabled>
        <LogonCount>1</LogonCount>
        <Username>$user</Username>
        <Password><Value>$password</Value><PlainText>true</PlainText></Password>
      </AutoLogon>
      <FirstLogonCommands>
        <SynchronousCommand wcm:action="add">
          <Order>1</Order>
          <!-- started apart, so the sign-in (and the desktop) does not wait for the test -->
          <CommandLine>cmd.exe /c start "" cmd.exe /c C:\rwm\run.cmd</CommandLine>
          <RequiresUserInput>false</RequiresUserInput>
        </SynchronousCommand>
      </FirstLogonCommands>
    </component>
  </settings>
</unattend>
"@
    $panther = Join-Path $w "Windows\Panther"
    New-Item -ItemType Directory -Force $panther | Out-Null
    [IO.File]::WriteAllText((Join-Path $panther "unattend.xml"), $unattend, (New-Object Text.UTF8Encoding $false))
    Remove-Variable password, unattend
} finally {
    Dismount-VHD -Path $vhd
}

# ------------------------------------------------------------------ run it
$vm = New-VM -Name $name -Generation 2 -MemoryStartupBytes 4GB -VHDPath $vhd -Path $VmRoot
Set-VM -VM $vm -ProcessorCount 2 -StaticMemory -CheckpointType Disabled -AutomaticStartAction Nothing -AutomaticStopAction TurnOff
Set-VMFirmware -VM $vm -EnableSecureBoot On -SecureBootTemplate MicrosoftWindows
if ($Network) {
    Connect-VMNetworkAdapter -VMName $name -SwitchName "Default Switch"
} else {
    Get-VMNetworkAdapter -VMName $name | Remove-VMNetworkAdapter
}

$deadline = (Get-Date).AddMinutes($TimeoutMin)
$finished = $false
try {
    Write-Host "starting $name (no window; setup, first sign-in and the test take 15-40 minutes)..."
    Start-VM -VM $vm
    while ((Get-VM -Name $name).State -ne "Off") {
        if ((Get-Date) -gt $deadline) { throw "timed out after $TimeoutMin minutes" }
        Start-Sleep -Seconds 15
    }
    $finished = $true
} finally {
    if (-not $finished) { Stop-VM -Name $name -TurnOff -Force -ErrorAction SilentlyContinue }
    # bring back whatever the test wrote, even after a timeout
    $disk = Mount-VHD -Path $vhd -Passthru | Get-Disk
    try {
        $w = Get-Letter $disk "Basic"
        if (Test-Path "$w\rwm\out") { Copy-Item "$w\rwm\out\*" $out -Recurse -Force }
        Copy-Item "$w\Windows\Panther\setupact.log" (Join-Path $out "setupact.log") -ErrorAction SilentlyContinue
    } finally {
        Dismount-VHD -Path $vhd
    }
    if ($Keep) { Write-Host "kept: $name ($vhd)" } else { Remove-TestVm }
}

$exitFile = Join-Path $out "exit.txt"
if (-not (Test-Path $exitFile)) { throw "the test did not finish; see $out" }
Write-Host ("run as: " + (Get-Content (Join-Path $out "started.txt") -Raw).Trim() + ", " + (Get-Content (Join-Path $out "integrity.txt") -Raw).Trim())
Get-Content (Join-Path $out "log.txt")
$code = [int](Get-Content $exitFile -Raw).Trim()
Write-Host "verify exit code: $code"
Write-Host "report: $(Join-Path $out 'report.json')"
exit $code

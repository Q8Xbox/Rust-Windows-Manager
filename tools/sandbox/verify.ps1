# Run `rwm verify` inside a fresh Windows Sandbox and bring back the report.
#
#   powershell -ExecutionPolicy Bypass -File tools\sandbox\verify.ps1 [-Exe target\release\rwm.exe] [-TimeoutSec 900] [-Network]
#
# The sandbox starts headless (no window), without networking, clipboard or GPU.
# -Network gives it its virtual network adapter, so the DNS check has an adapter to change
# (inside the sandbox only); without it that check is skipped.
# The program is mapped read-only; only target\sandbox\out is writable from inside.
# Nothing on this computer's registry is touched: every change happens in the disposable sandbox.
param(
    [string]$Exe = "target\release\rwm.exe",
    [int]$TimeoutSec = 900,
    [switch]$Network,
    # Also test self-update through the helper, with a release signed here for this run only.
    [switch]$UpdateTest
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$exePath = (Resolve-Path (Join-Path $root $Exe)).Path
$work = Join-Path $root "target\sandbox"
$in = Join-Path $work "in"
$out = Join-Path $work "out"

# A sandbox that is still closing keeps the folders open for a few seconds.
for ($i = 0; (Test-Path $work) -and $i -lt 20; $i++) {
    try { Remove-Item -Recurse -Force $work -ErrorAction Stop } catch { Start-Sleep -Seconds 3 }
}
if (Test-Path $work) { throw "cannot clear $work (is a sandbox still running?)" }
New-Item -ItemType Directory -Force $in, $out | Out-Null
Copy-Item $exePath (Join-Path $in "rwm.exe")

if ($UpdateTest) {
    # A test release one patch above the build: the same exe with a marker appended, and a
    # manifest signed with the release key (Cert:\CurrentUser\My). Deleted when the run ends.
    $thumb = "E64D1D20C655252CBA74D990147095567E42EB4F"
    $cert = Get-Item "Cert:\CurrentUser\My\$thumb"
    $v = & $exePath version | ForEach-Object { if ($_ -match '(\d+)\.(\d+)\.(\d+)$') { "$($Matches[1]).$($Matches[2]).$([int]$Matches[3] + 1)" } }
    if (-not $v) { throw "cannot read the build's version" }
    $rel = Join-Path $in "update-test"
    New-Item -ItemType Directory -Force $rel | Out-Null
    $name = "rwm-$v.exe"
    $bytes = [IO.File]::ReadAllBytes($exePath) + [Text.Encoding]::ASCII.GetBytes("RWM-UPDATE-TEST")
    [IO.File]::WriteAllBytes((Join-Path $rel $name), $bytes)
    $sha = (Get-FileHash -Algorithm SHA256 (Join-Path $rel $name)).Hash.ToLower()
    $manifest = [ordered]@{ format = 1; version = $v; date = (Get-Date).ToString("yyyy-MM-dd"); notes = @("TEST RELEASE: never publish"); file = [ordered]@{ name = $name; size = $bytes.Length; sha256 = $sha } }
    $json = (New-Object Text.UTF8Encoding $false).GetBytes(($manifest | ConvertTo-Json -Depth 4) + "`n")
    [IO.File]::WriteAllBytes((Join-Path $rel "latest.json"), $json)
    $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
    $sig = $rsa.SignData($json, [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    [IO.File]::WriteAllText((Join-Path $rel "latest.json.sig"), [Convert]::ToBase64String($sig), [Text.Encoding]::ASCII)
    Write-Host "test release $v prepared"
}

# Runs inside the sandbox. The marker file keeps it from running twice.
@"
@echo off
if exist C:\out\started.txt exit /b 0
echo %USERNAME% > C:\out\started.txt
whoami /groups | findstr "S-1-16-12288 S-1-16-16384" > nul && (echo elevated) > C:\out\integrity.txt || (echo not-elevated) > C:\out\integrity.txt
rem The sandbox image ships with Smart App Control on and has no network for reputation
rem lookups, so it blocks any new unsigned build. Turn it off inside this throwaway sandbox only.
reg add HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy /v VerifiedAndReputablePolicyState /t REG_DWORD /d 0 /f > nul
CiTool.exe --refresh --json > C:\out\citool.txt 2>&1
copy /y C:\rwm\rwm.exe C:\Windows\Temp\rwm.exe > nul
C:\Windows\Temp\rwm.exe verify --report C:\out\report.json > C:\out\log.txt 2>&1
set RC=%ERRORLEVEL%
findstr /i /c:", Error" C:\Windows\Logs\DISM\dism.log > C:\out\dism-errors.txt 2>&1
echo %RC% > C:\out\exit.txt
wevtutil qe Microsoft-Windows-CodeIntegrity/Operational /c:6 /rd:true /f:text > C:\out\codeintegrity.txt 2>&1
"@ | Set-Content -Encoding ascii (Join-Path $in "run.cmd")

$networking = if ($Network) { "Default" } else { "Disable" }
$config = @"
<Configuration>
  <VGpu>Disable</VGpu>
  <Networking>$networking</Networking>
  <AudioInput>Disable</AudioInput>
  <VideoInput>Disable</VideoInput>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <PrinterRedirection>Disable</PrinterRedirection>
  <MappedFolders>
    <MappedFolder><HostFolder>$in</HostFolder><SandboxFolder>C:\rwm</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$out</HostFolder><SandboxFolder>C:\out</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
</Configuration>
"@

Write-Host "starting Windows Sandbox (headless)..."
$started = wsb start --config $config --raw | Out-String
$id = ($started | ConvertFrom-Json).Id
if (-not $id) { throw "could not start Windows Sandbox: $started" }
Write-Host "sandbox $id"

$exitFile = Join-Path $out "exit.txt"
$deadline = (Get-Date).AddSeconds($TimeoutSec)
try {
    # A headless sandbox has no logged-on user, so the test runs as SYSTEM.
    # Retry until the sandbox is ready to accept commands.
    while (-not (Test-Path (Join-Path $out "started.txt"))) {
        if ((Get-Date) -gt $deadline) { throw "the sandbox never accepted the test command" }
        try { $null = wsb exec --id $id -c "cmd.exe /c C:\rwm\run.cmd" -r System 2>&1 } catch { }
        if (-not (Test-Path (Join-Path $out "started.txt"))) { Start-Sleep -Seconds 5 }
    }
    while (-not (Test-Path $exitFile)) {
        if ((Get-Date) -gt $deadline) { throw "timed out after $TimeoutSec s" }
        Start-Sleep -Seconds 3
    }
} finally {
    Write-Host "stopping sandbox $id"
    wsb stop --id $id 2>&1 | Out-Null
    $rel = Join-Path $in "update-test"
    if (Test-Path $rel) { Remove-Item -Recurse -Force $rel -ErrorAction SilentlyContinue }
}

Write-Host ("run as: " + (Get-Content (Join-Path $out "started.txt") -Raw).Trim() + ", " + (Get-Content (Join-Path $out "integrity.txt") -Raw).Trim())
Get-Content (Join-Path $out "log.txt")
$code = [int](Get-Content $exitFile -Raw).Trim()
Write-Host "verify exit code: $code"
Write-Host "report: $(Join-Path $out 'report.json')"
exit $code

# Shared by the test runners (tools\sandbox\verify.ps1, tools\vm\win10.ps1): a test release one
# patch above a build, for `rwm verify`'s update check. The same exe with a marker appended, and a
# manifest signed with the release key (Cert:\CurrentUser\My). Never publish it: its notes say so,
# and the runners delete it when they finish.
#
#   . (Join-Path $PSScriptRoot "..\release\test-release.ps1")
#   New-TestRelease -ExePath <rwm.exe> -Dir <folder to create>

function New-TestRelease {
    param(
        [Parameter(Mandatory)][string]$ExePath,
        [Parameter(Mandatory)][string]$Dir
    )
    $thumb = "E64D1D20C655252CBA74D990147095567E42EB4F"
    $cert = Get-Item "Cert:\CurrentUser\My\$thumb"
    $v = & $ExePath version | ForEach-Object { if ($_ -match '(\d+)\.(\d+)\.(\d+)$') { "$($Matches[1]).$($Matches[2]).$([int]$Matches[3] + 1)" } }
    if (-not $v) { throw "cannot read the build's version" }
    New-Item -ItemType Directory -Force $Dir | Out-Null
    $name = "rwm-$v.exe"
    $bytes = [IO.File]::ReadAllBytes($ExePath) + [Text.Encoding]::ASCII.GetBytes("RWM-UPDATE-TEST")
    [IO.File]::WriteAllBytes((Join-Path $Dir $name), $bytes)
    $sha = (Get-FileHash -Algorithm SHA256 (Join-Path $Dir $name)).Hash.ToLower()
    $manifest = [ordered]@{ format = 1; version = $v; date = (Get-Date).ToString("yyyy-MM-dd"); notes = @("TEST RELEASE: never publish"); file = [ordered]@{ name = $name; size = $bytes.Length; sha256 = $sha } }
    $json = (New-Object Text.UTF8Encoding $false).GetBytes(($manifest | ConvertTo-Json -Depth 4) + "`n")
    [IO.File]::WriteAllBytes((Join-Path $Dir "latest.json"), $json)
    $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
    $sig = $rsa.SignData($json, [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
    [IO.File]::WriteAllText((Join-Path $Dir "latest.json.sig"), [Convert]::ToBase64String($sig), [Text.Encoding]::ASCII)
    Write-Host "test release $v prepared"
}

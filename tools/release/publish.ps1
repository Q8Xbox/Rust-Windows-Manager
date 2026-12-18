# Builds, signs and checks a release of Rust Windows Manager, ready for https://apps.fsworx.com/rwm/
#
#   powershell -ExecutionPolicy Bypass -File tools\release\publish.ps1
#   powershell -ExecutionPolicy Bypass -File tools\release\publish.ps1 -Upload -Server <user@host> -Key <ssh key file> -RemoteDir <folder served as /rwm/>
#
# Output in target\publish\<version>\: rwm-<version>.exe (Authenticode-signed and timestamped),
# latest.json (version, date, notes, file size and SHA-256) and latest.json.sig (RSA SHA-256 over the
# exact bytes of latest.json, base64). Both signatures use the program's code-signing certificate,
# whose key stays non-exportable in Cert:\CurrentUser\My; the app pins its public half
# (crates\rwm-app\assets\rwm-codesign.cer) and refuses any release that does not verify.
# Release notes: one line per note in tools\release\notes.txt (Arabic) and, optionally,
# tools\release\notes-en.txt (English, shown by the English interface; older copies ignore it).
#
# -Upload copies the three files to the update server over SSH (ssh -i <key>), into a staging
# folder first, then moves the exe and finally the manifest and its signature into place.
# Server, key and folder are given on the command line (or RWM_DEPLOY_SERVER / RWM_DEPLOY_KEY):
# they are not kept in the repository. It changes a production server: run it deliberately.
param(
    [switch]$Upload,
    [string]$RemoteDir = "",
    [string]$Server = $env:RWM_DEPLOY_SERVER,
    [string]$Key = $env:RWM_DEPLOY_KEY
)
$ErrorActionPreference = "Stop"
$Thumb = "E64D1D20C655252CBA74D990147095567E42EB4F"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Set-Location $root

# The pinned certificate in the app must be this one.
$pinned = New-Object Security.Cryptography.X509Certificates.X509Certificate2 (Join-Path $root "crates\rwm-app\assets\rwm-codesign.cer")
if ($pinned.Thumbprint -ne $Thumb) { throw "crates\rwm-app\assets\rwm-codesign.cer is not the signing certificate" }
$cert = Get-Item "Cert:\CurrentUser\My\$Thumb" -ErrorAction SilentlyContinue
if (-not $cert -or -not $cert.HasPrivateKey) { throw "the signing certificate is not in Cert:\CurrentUser\My (import the backup .pfx of the release certificate first)" }

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
Write-Host "Rust Windows Manager $version"

# Panic messages name the source file they come from. Name dependency sources by their
# registry ("crates.io\...") rather than by the folders of the PC that built the release.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$remap = @(Get-ChildItem -Directory (Join-Path $cargoHome "registry\src") -ErrorAction SilentlyContinue |
    ForEach-Object { "'--remap-path-prefix=$($_.FullName)=crates.io'" }) -join ","
# these flags join the ones in .cargo\config.toml
cargo build --release -p rwm-app --config "target.x86_64-pc-windows-msvc.rustflags=[$remap]"
if ($LASTEXITCODE -ne 0) { throw "build failed" }

$out = Join-Path $root "target\publish\$version"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$name = "rwm-$version.exe"
$exe = Join-Path $out $name
Copy-Item target\release\rwm.exe $exe

# Authenticode signature with a timestamp, so it stays valid after the certificate expires.
$kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
$signtool = Get-ChildItem $kits -Filter signtool.exe -Recurse | Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName | Select-Object -Last 1
if (-not $signtool) { throw "signtool.exe not found (install the Windows SDK)" }
& $signtool.FullName sign /sha1 $Thumb /s My /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /d "Rust Windows Manager" $exe
if ($LASTEXITCODE -ne 0) { throw "signing failed" }
$sig = Get-AuthenticodeSignature -LiteralPath $exe
# A self-signed certificate is not trusted by Windows, so the status is UnknownError, not Valid.
if ($sig.SignerCertificate.Thumbprint -ne $Thumb -or $sig.Status -notin @("Valid", "UnknownError") -or -not $sig.TimeStamperCertificate) {
    throw "the exe is not signed and timestamped with the release certificate ($($sig.Status))"
}

function Read-Notes([string]$file) {
    if (-not (Test-Path $file)) { return @() }
    return @(Get-Content -Encoding UTF8 $file | ForEach-Object { ($_ -replace '^[-*•]\s*', '').Trim() } | Where-Object { $_ })
}
$notes = Read-Notes (Join-Path $PSScriptRoot "notes.txt")
$notesEn = Read-Notes (Join-Path $PSScriptRoot "notes-en.txt")
$manifest = [ordered]@{
    format  = 1
    version = $version
    date    = (Get-Date).ToString("yyyy-MM-dd")
    notes   = $notes
}
if ($notesEn.Count -gt 0) { $manifest.notes_en = $notesEn }
$manifest.file = [ordered]@{
    name   = $name
    size   = (Get-Item $exe).Length
    sha256 = (Get-FileHash -Algorithm SHA256 $exe).Hash.ToLower()
}
$json = ($manifest | ConvertTo-Json -Depth 4) + "`n"
$bytes = (New-Object Text.UTF8Encoding $false).GetBytes($json)
[IO.File]::WriteAllBytes((Join-Path $out "latest.json"), $bytes)

$rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($cert)
$signature = $rsa.SignData($bytes, [Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)
[IO.File]::WriteAllText((Join-Path $out "latest.json.sig"), [Convert]::ToBase64String($signature) + "`n", [Text.Encoding]::ASCII)

# The release must pass the same checks the program makes before it installs one.
& $exe update verify $out
if ($LASTEXITCODE -ne 0) { throw "the program refused its own release" }
Write-Host "ready: $out"

if (-not $Upload) { return }
if (-not $Server -or -not $Key) { throw "-Upload needs -Server <user@host> and -Key <ssh key file>" }
if (-not $RemoteDir) { throw "-Upload needs -RemoteDir (the server folder served as https://apps.fsworx.com/rwm/)" }
# Git Bash rewrites "/home/..." into "C:/Program Files/Git/home/..." when it starts PowerShell:
# run this from PowerShell or cmd, and refuse anything that is not a plain server path.
if ($RemoteDir -notmatch '^/[A-Za-z0-9._/-]+$') { throw "-RemoteDir must be an absolute server path (got '$RemoteDir'); run from PowerShell, not Git Bash" }
$stage = "$RemoteDir/.incoming-$version"
& ssh -i $Key -o BatchMode=yes $Server "mkdir -p '$stage'"
if ($LASTEXITCODE -ne 0) { throw "cannot reach the server" }
& scp -i $Key -o BatchMode=yes $exe (Join-Path $out "latest.json") (Join-Path $out "latest.json.sig") "${Server}:$stage/"
if ($LASTEXITCODE -ne 0) { throw "upload failed" }
# Files take the owner of the site folder; the exe goes live first, the manifest and its signature last.
$move = "cd '$RemoteDir' && o=`$(stat -c %U:%G .) && chown `$o .incoming-$version/* && chmod 644 .incoming-$version/* && mv -f .incoming-$version/$name . && mv -f .incoming-$version/latest.json.sig .incoming-$version/latest.json . && rmdir .incoming-$version"
& ssh -i $Key -o BatchMode=yes $Server $move
if ($LASTEXITCODE -ne 0) { throw "could not move the release into place" }
Write-Host "published: https://apps.fsworx.com/rwm/latest.json"

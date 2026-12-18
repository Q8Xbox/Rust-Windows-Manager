# Render the screenshots in Arabic and English and compare them with the last accepted set,
# to catch a layout that moved, a text that overflows or a control that disappeared.
#
#   powershell -ExecutionPolicy Bypass -File tools\shots\compare.ps1           compare
#   powershell -ExecutionPolicy Bypass -File tools\shots\compare.ps1 -Accept   make the new set the base
#
# Rendering happens off-screen: no window opens and nothing is applied. The pictures show this
# PC's own data (programs, computer name), so they stay in target\shots and are never committed.
# Exit code: 0 nothing changed, 1 something changed (see target\shots\report\report.html).
param(
    [switch]$Accept,
    # e.g. 1280x672 with -Scale 1.5 for a 1080p screen at 150%
    [string]$Size = "",
    [double]$Scale = 0
)
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Set-Location $root
$work = Join-Path $root "target\shots"
$base = Join-Path $work "base"
$new = Join-Path $work "new"
$report = Join-Path $work "report"
$exe = Join-Path $root "target\debug\rwm.exe"

cargo build -p rwm-app --features shots
if ($LASTEXITCODE -ne 0) { throw "build failed" }

if (Test-Path $new) { Remove-Item -Recurse -Force $new }
if ($Size) { $env:RWM_SHOTS_SIZE = $Size }
if ($Scale -gt 0) { $env:RWM_SHOTS_SCALE = "$Scale" }
try {
    Write-Host "rendering Arabic and English..."
    $jobs = @(
        Start-Process -FilePath $exe -ArgumentList "--shots", "`"$new\ar`"" -NoNewWindow -PassThru
        Start-Process -FilePath $exe -ArgumentList "--shots", "`"$new\en`"", "en" -NoNewWindow -PassThru
    )
    $jobs | Wait-Process
} finally {
    Remove-Item Env:RWM_SHOTS_SIZE, Env:RWM_SHOTS_SCALE -ErrorAction SilentlyContinue
}
$count = @(Get-ChildItem -Recurse -Filter *.png $new).Count
if ($count -eq 0) { throw "no screenshots were rendered" }

if ($Accept -or -not (Test-Path $base)) {
    if (Test-Path $base) { Remove-Item -Recurse -Force $base }
    Move-Item $new $base
    Copy-Item (Join-Path $PSScriptRoot "live.txt") $base
    Write-Host "$count screenshots saved as the base in $base"
    exit 0
}
Copy-Item (Join-Path $PSScriptRoot "live.txt") $base -Force
& $exe --shots-diff $base $new $report
exit $LASTEXITCODE

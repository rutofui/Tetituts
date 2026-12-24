$ErrorActionPreference = 'Stop'
function Test-Publisher([string]$Path) {
    $sig = Get-AuthenticodeSignature -LiteralPath $Path
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $env:PUBLISHER_THUMBPRINT -or !$sig.TimeStamperCertificate) {
        throw "Missing valid timestamped signature from the expected publisher on $Path"
    }
}
function Invoke-Checked([string]$Path, [string]$Arguments, [int]$ExpectedExit) {
    $process = Start-Process -FilePath $Path -ArgumentList $Arguments -PassThru
    if (!$process.WaitForExit(120000)) { throw "Two-minute timeout running $Path" }
    if ($process.ExitCode -ne $ExpectedExit) { throw "$Path exited with $($process.ExitCode)" }
}
$setup = @(Get-Item release/*-setup.exe)
if ($setup.Count -ne 1) { throw 'Expected one NSIS installer' }
Test-Publisher $setup[0].FullName
Invoke-Checked $setup[0].FullName '/S' 0
$appDir = Join-Path $env:LOCALAPPDATA 'Tetituts'
$app = Join-Path $appDir 'tetituts-desktop.exe'
Test-Publisher $app
python -B (Join-Path $PSScriptRoot 'verify_ui_assets.py') $app
if ($LASTEXITCODE -ne 0) { throw 'Installed executable failed the UI asset check' }
$info = (Get-Item -LiteralPath $app).VersionInfo
if ("$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart)" -ne $env:VERSION) {
    throw 'Installed executable product version mismatch'
}
"VERIFIED_EXE_SHA256=$((Get-FileHash -Algorithm SHA256 $app).Hash.ToLowerInvariant())" >> $env:GITHUB_ENV
$binary = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($app))
# NSIS receives this production switch. It is unrelated to the development environment variables.
$markers = $binary.Replace('/TETITUTS_RECEIPT=', '')
foreach ($pattern in Get-Content -LiteralPath (Join-Path $PSScriptRoot 'hook-markers.txt')) {
    if ($pattern -and !$pattern.StartsWith('#') -and $markers -cmatch $pattern) {
        throw "Development marker in production executable ($pattern)"
    }
}
$endpoint = "https://github.com/$env:GH_REPO/releases/latest/download/latest.json"
if ($env:WINDOWS_DELIVERY -eq 'manual' -and $binary.Contains($endpoint)) {
    throw 'Manual package unexpectedly has an updater endpoint'
}
if ($env:WINDOWS_DELIVERY -eq 'updater') {
    if (!$env:PUBLIC_KEY -or !$binary.Contains($env:PUBLIC_KEY.Trim()) -or !$binary.Contains($endpoint)) {
        throw 'Missing production updater configuration'
    }
}
Invoke-Checked $app '--self-test ui' 2
$uninstaller = Join-Path $appDir 'uninstall.exe'
Test-Publisher $uninstaller
Invoke-Checked $uninstaller '/S' 0
if (Test-Path $app) { throw 'Application still present after uninstall' }
"VERIFIED_PUBLISHER=$($env:PUBLISHER_THUMBPRINT)" >> $env:GITHUB_ENV

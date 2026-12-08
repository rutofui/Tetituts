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
$info = (Get-Item -LiteralPath $app).VersionInfo
if ("$($info.ProductMajorPart).$($info.ProductMinorPart).$($info.ProductBuildPart)" -ne $env:VERSION) {
    throw 'Installed executable product version mismatch'
}
"VERIFIED_EXE_SHA256=$((Get-FileHash -Algorithm SHA256 $app).Hash.ToLowerInvariant())" >> $env:GITHUB_ENV
Invoke-Checked $app '--self-test ui' 2
$uninstaller = Join-Path $appDir 'uninstall.exe'
if ((Get-AuthenticodeSignature $uninstaller).Status -ne 'NotSigned') { Test-Publisher $uninstaller }
Invoke-Checked $uninstaller '/S' 0
if (Test-Path $app) { throw 'Application still present after uninstall' }
"VERIFIED_PUBLISHER=$($env:PUBLISHER_THUMBPRINT)" >> $env:GITHUB_ENV

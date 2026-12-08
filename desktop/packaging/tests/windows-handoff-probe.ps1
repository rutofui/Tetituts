# Native Windows probe. The optional real NSIS case is for a disposable hosted runner.
[CmdletBinding()]
param(
    [ValidateSet('probe', 'profile', 'owner', 'keeper', 'installer')]
    [string]$Role = 'probe',
    [ValidateSet('first', 'second', 'refusal', 'success', 'cancel', 'crash', 'nsis')]
    [string]$Scenario = 'success',
    [string]$CasePath,
    [string]$InstallerPath,
    [string]$VerifiedInstallerSha,
    [string]$ExpectedAppSha,
    [string]$OwnerPath
)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The handoff probe requires PowerShell on Windows.' }
$self = [Diagnostics.Process]::GetCurrentProcess()
$hostImage = $self.MainModule.FileName
if ($InstallerPath -or $Scenario -eq 'nsis') {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
        throw 'The real NSIS case requires a disposable GitHub-hosted Windows runner.'
    }
}
if ($InstallerPath) {
    if ($Role -ne 'probe' -or $VerifiedInstallerSha -notmatch '^[0-9a-f]{64}$' -or
        $ExpectedAppSha -notmatch '^[0-9a-f]{64}$' -or -not $OwnerPath) {
        throw 'The NSIS probe requires both verified hashes and the QA owner test binary.'
    }
    $env:TETITUTS_NSIS_PROBE_PATH = (Get-Item -LiteralPath $InstallerPath).FullName
    $OwnerPath = (Get-Item -LiteralPath $OwnerPath).FullName
    $env:TETITUTS_NSIS_PROBE_SHA = $VerifiedInstallerSha
    $env:TETITUTS_NSIS_PROBE_APP_SHA = $ExpectedAppSha
    $defaultApp = Join-Path $env:LOCALAPPDATA 'Tetituts/tetituts-desktop.exe'
    if (Test-Path -LiteralPath $defaultApp) { throw "Reference NSIS installation was not removed: $defaultApp" }
}

function Path-For([string]$Name) { Join-Path $CasePath $Name }
function Mark([string]$Name) { [IO.File]::WriteAllText((Path-For $Name), '') }
function Await-Mark([string]$Name) {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Test-Path -LiteralPath (Path-For $Name))) {
        if ($deadline.Elapsed.TotalSeconds -ge 12) {
            Report-KeeperFailure
            throw "Missing checkpoint: $Name"
        }
        Start-Sleep -Milliseconds 25
    }
}
function Report-KeeperFailure {
    $path = Path-For 'keeper-failure.txt'
    if (Test-Path -LiteralPath $path) {
        Write-Warning (Get-Content -Raw -LiteralPath $path)
    }
}
function Open-PackageFile([string]$Name, [IO.FileShare]$Share = [IO.FileShare]::None) {
    [IO.File]::Open((Path-For $Name), 'OpenOrCreate', 'ReadWrite', $Share)
}
function Start-Role([string]$NextRole, [string]$Mode = $Scenario) {
    $start = [Diagnostics.ProcessStartInfo]::new($hostImage)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($arg in @('-NoProfile', '-NonInteractive', '-File', $PSCommandPath,
            '-Role', $NextRole, '-Scenario', $Mode, '-CasePath', $CasePath)) {
        $start.ArgumentList.Add($arg)
    }
    [Diagnostics.Process]::Start($start)
}
function Wait-Child($Child, [int]$TimeoutMs = 12000) {
    if (-not $Child.WaitForExit($TimeoutMs)) { throw "Child timed out: $($Child.Id)" }
    $Child.ExitCode
}
function Write-State([string]$Name, [hashtable]$State) {
    $path = Path-For $Name
    $data = [Text.Encoding]::UTF8.GetBytes(($State | ConvertTo-Json -Compress))
    $file = [IO.File]::Open("$path.tmp", 'CreateNew', 'Write', 'None')
    try {
        $file.Write($data, 0, $data.Length)
        $file.Flush($true)
    } finally { $file.Dispose() }
    [IO.File]::Move("$path.tmp", $path, $true)
}
function Process-Identity($Child, [string]$Image) {
    @{ process_id = $Child.Id; started = "$($Child.StartTime.ToFileTimeUtc())"; image = $Image }
}
function Resolve-Identity([string]$Name) {
    $identity = Get-Content -LiteralPath (Path-For $Name) -Raw | ConvertFrom-Json
    $child = [Diagnostics.Process]::GetProcessById($identity.process_id)
    # Pin the process object before it exits. A later PID lookup cannot recover its exit code.
    [void]$child.SafeHandle
    $actual = Process-Identity $child $child.MainModule.FileName
    if ($actual.started -ne $identity.started -or $actual.image -ne $identity.image) {
        throw "Process identity changed: $Name (start $($identity.started) vs $($actual.started); image $($identity.image) vs $($actual.image))"
    }
    $child
}
function Can-StartProfile {
    $gate = $handoff = $null
    try {
        $gate = Open-PackageFile 'gate'
        $handoff = Open-PackageFile 'handoff'
        -not (Test-Path -LiteralPath (Path-For 'reservation.json'))
    } catch [IO.IOException] { $false }
    finally {
        if ($handoff) { $handoff.Dispose() }
        if ($gate) { $gate.Dispose() }
    }
}
function Assert-Equal($Expected, $Actual, [string]$Message) {
    if ($Expected -ne $Actual) { throw "$Message. Expected '$Expected', received '$Actual'." }
}

if ($Role -ne 'probe' -and (-not $CasePath -or
        -not (Test-Path -LiteralPath (Path-For '.synthetic-fixture')))) {
    throw 'Child roles require an isolated fixture directory.'
}

switch ($Role) {
    'profile' {
        $usage = Open-PackageFile 'usage' 'ReadWrite'
        try { Mark "$Scenario.ready"; Await-Mark "$Scenario.quit" }
        finally { $usage.Dispose() }
        exit 0
    }
    'owner' {
        $profile = Open-PackageFile 'profile-a'
        $gate = Open-PackageFile 'gate'
        try {
            $usage = Open-PackageFile 'usage'
            try {
                $keeper = Start-Role 'keeper'
                if ($Scenario -eq 'refusal') {
                    Assert-Equal 0 (Wait-Child $keeper) 'Failed launch was not reported'
                    $usage.Dispose()
                    $usage = Open-PackageFile 'usage' 'ReadWrite'
                    $gate.Dispose()
                    Mark 'owner-still-running'
                    Await-Mark 'owner-quit'
                } else { Await-Mark 'keeper-ready' }
            } finally { $usage.Dispose() }
        } finally { $gate.Dispose(); $profile.Dispose() }
        exit 0
    }
    'keeper' {
        $handoff = Open-PackageFile 'handoff'
        try {
            Write-State 'keeper.json' (Process-Identity $self $hostImage)
            Write-State 'reservation.json' @{ phase = 'preparing' }
            if ($Scenario -eq 'refusal') {
                try {
                    [void][Diagnostics.Process]::Start((Path-For 'missing-installer.exe'))
                    throw 'Unexpectedly launched the missing installer.'
                } catch [ComponentModel.Win32Exception] {
                    Remove-Item -LiteralPath (Path-For 'reservation.json')
                    exit 0
                }
            }
            Mark 'keeper-ready'
            Await-Mark 'launch-installer'
            if ($Scenario -eq 'nsis') {
                $path = $env:TETITUTS_NSIS_PROBE_PATH
                $pin = [IO.File]::Open($path, 'Open', 'Read', 'Read')
                try {
                    $actual = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
                    Assert-Equal $env:TETITUTS_NSIS_PROBE_SHA $actual 'NSIS bytes changed after Tauri verification'
                    $start = [Diagnostics.ProcessStartInfo]::new($path)
                    $start.UseShellExecute = $false
                    $start.CreateNoWindow = $true
                    # NSIS treats the last argument as the raw destination, including any spaces.
                    $start.Arguments = "/S /NS /UPDATE /D=$(Path-For 'installed')"
                    $installer = [Diagnostics.Process]::Start($start)
                    try {
                        [void]$installer.SafeHandle
                        # The pinned launch path remains known even if NSIS exits immediately.
                        $identity = Process-Identity $installer $path
                        $identity.phase = 'installing'
                        Write-State 'reservation.json' $identity
                        Mark 'installer-observed'
                        Await-Mark 'installer-admission-checked'
                        Assert-Equal 0 (Wait-Child $installer 120000) 'NSIS failed'
                    } finally {
                        if (-not $installer.HasExited) {
                            $installer.Kill($true)
                            [void]$installer.WaitForExit(3000)
                        }
                        $installer.Dispose()
                    }
                    $appPath = Path-For 'installed/tetituts-desktop.exe'
                    if (-not (Test-Path -LiteralPath $appPath)) {
                        $defaultApp = Join-Path $env:LOCALAPPDATA 'Tetituts/tetituts-desktop.exe'
                        throw "Missing installed executable at $appPath (default path exists: $(Test-Path -LiteralPath $defaultApp))"
                    }
                    Assert-Equal $env:TETITUTS_NSIS_PROBE_APP_SHA (Get-FileHash -LiteralPath $appPath).Hash "Installed executable mismatch at $appPath"
                    Remove-Item -LiteralPath (Path-For 'reservation.json')
                } finally { $pin.Dispose() }
                exit 0
            }
            $installer = Start-Role 'installer'
            $identity = Process-Identity $installer $hostImage
            $identity.phase = 'installing'
            Write-State 'reservation.json' $identity
            Mark 'installer-observed'
            $code = Wait-Child $installer
            if ($code -eq 0 -and (Get-Content -Raw -LiteralPath (Path-For 'package.txt')) -eq 'updated') {
                Remove-Item -LiteralPath (Path-For 'reservation.json')
            } elseif ($code -eq 42 -and (Get-Content -Raw -LiteralPath (Path-For 'package.txt')) -eq 'original') {
                Remove-Item -LiteralPath (Path-For 'reservation.json')
            } else { throw "Installer exit $code left an unverified package." }
        } catch {
            $details = "$($_.Exception.GetType().FullName): $($_.Exception.Message)`n$($_.ScriptStackTrace)"
            [IO.File]::WriteAllText((Path-For 'keeper-failure.txt'), $details)
            throw
        } finally { $handoff.Dispose() }
        exit 0
    }
    'installer' {
        Mark 'installer-started'
        Await-Mark 'finish-installer'
        if ($Scenario -eq 'cancel') { exit 42 }
        [IO.File]::WriteAllText((Path-For 'package.txt'), 'updated')
        exit 0
    }
}

$root = Join-Path ([IO.Path]::GetTempPath()) ("tetituts-handoff-probe-" + [guid]::NewGuid())
[void][IO.Directory]::CreateDirectory($root)
$children = [Collections.Generic.List[Diagnostics.Process]]::new()
function New-Case([string]$Name) {
    $script:CasePath = Join-Path $root $Name
    [void][IO.Directory]::CreateDirectory($CasePath)
    Mark '.synthetic-fixture'
    [IO.File]::WriteAllText((Path-For 'package.txt'), 'original')
}
function Own-Child($Child) { $children.Add($Child); $Child }
function Invoke-QAOwner([switch]$AbortAfterReady) {
    [void][IO.Directory]::CreateDirectory((Path-For 'installed'))
    $start = [Diagnostics.ProcessStartInfo]::new($OwnerPath)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($arg in @('--exact', 'cmd_update::tests::qa_handoff_verifies_signed_installer_bytes',
            '--ignored', '--test-threads=1')) { $start.ArgumentList.Add($arg) }
    $start.Environment['TETITUTS_QA_OWNER_CASE'] = $CasePath
    $start.Environment['TETITUTS_QA_PROBE_SCRIPT'] = $PSCommandPath
    $start.Environment['TETITUTS_QA_PWSH'] = $hostImage
    if ($AbortAfterReady) { $start.Environment['TETITUTS_QA_ABORT_OWNER'] = '1' }
    $owner = Own-Child ([Diagnostics.Process]::Start($start))
    $ownerExit = Wait-Child $owner 45000
    if ($ownerExit -ne 0) {
        Write-Warning ($owner.StandardOutput.ReadToEnd() + $owner.StandardError.ReadToEnd())
        Report-KeeperFailure
    }
    Assert-Equal 0 $ownerExit 'QA owner did not complete its handoff scenario'
}
try {
    New-Case 'two-profiles'
    $a = Own-Child (Start-Role 'profile' 'first')
    $b = Own-Child (Start-Role 'profile' 'second')
    Await-Mark 'first.ready'
    Await-Mark 'second.ready'
    Mark 'first.quit'
    Assert-Equal 0 (Wait-Child $a) 'First profile did not exit'
    $refused = $false
    try { (Open-PackageFile 'usage').Dispose() }
    catch [IO.IOException] { $refused = $true }
    Assert-Equal $true $refused 'The remaining profile did not block package installation'
    Mark 'second.quit'
    Assert-Equal 0 (Wait-Child $b) 'Second profile did not exit'
    (Open-PackageFile 'usage').Dispose()
    Write-Output 'PASS two profiles block installation until both release package usage'

    New-Case 'refusal'
    $a = Own-Child (Start-Role 'owner' 'refusal')
    Await-Mark 'owner-still-running'
    Assert-Equal $true (Can-StartProfile) 'Failed launch leaked the package reservation'
    Assert-Equal $false $a.HasExited 'Failed launch stopped the old process'
    $profileStillLocked = $false
    try { (Open-PackageFile 'profile-a').Dispose() }
    catch [IO.IOException] { $profileStillLocked = $true }
    Assert-Equal $true $profileStillLocked 'Failed launch released the original profile lock'
    Mark 'owner-quit'
    Assert-Equal 0 (Wait-Child $a) 'Old process could not exit normally after refusal'
    Write-Output 'PASS failed launch leaves original process running and releases reservation'

    foreach ($mode in @('success', 'cancel', 'crash')) {
        New-Case $mode
        $a = Own-Child (Start-Role 'owner' $mode)
        Assert-Equal 0 (Wait-Child $a) 'Owner did not hand off and exit'
        $keeper = Own-Child (Resolve-Identity 'keeper.json')
        Assert-Equal $false (Can-StartProfile) 'Launch admitted before installer creation'
        Mark 'launch-installer'
        Await-Mark 'installer-observed'
        Await-Mark 'installer-started'
        $installer = Own-Child (Resolve-Identity 'reservation.json')
        Assert-Equal $false (Can-StartProfile) 'Launch admitted during active installation'
        if ($mode -eq 'crash') {
            $keeper.Kill()
            [void](Wait-Child $keeper)
            Assert-Equal $false (Can-StartProfile) 'Keeper crash opened admission for live installer'
            $installer.Kill()
            [void](Wait-Child $installer)
            Assert-Equal $false (Can-StartProfile) 'A dead installer PID cleared an unverified reservation'
        } else {
            Mark 'finish-installer'
            $keeperExit = Wait-Child $keeper
            if ($keeperExit -ne 0) { Report-KeeperFailure }
            Assert-Equal 0 $keeperExit 'Keeper failed to validate installer result'
            Assert-Equal $true (Can-StartProfile) 'Completed installation kept admission closed'
            $content = if ($mode -eq 'success') { 'updated' } else { 'original' }
            Assert-Equal $content (Get-Content -Raw -LiteralPath (Path-For 'package.txt')) 'Package contents do not match installer outcome'
        }
        Write-Output "PASS $mode with parent exit before installer start"
    }

    if ($InstallerPath) {
        New-Case 'refused-keeper-handoff'
        Invoke-QAOwner -AbortAfterReady
        Assert-Equal $false (Test-Path -LiteralPath (Path-For 'installer-observed')) 'Aborted owner started the installer'
        Write-Output 'PASS owner abort after keeper readiness restored actor admission and package use'

        New-Case 'real-nsis'
        Invoke-QAOwner
        Write-Output 'PASS QA owner verified the signed installer, used Tetituts actor and locks, and exited before NSIS'
        $keeper = Own-Child (Resolve-Identity 'keeper.json')
        Assert-Equal $false (Can-StartProfile) 'Launch admitted before real NSIS was started'
        Mark 'launch-installer'
        Await-Mark 'installer-observed'
        Assert-Equal $false (Can-StartProfile) 'Launch admitted before real NSIS was reconciled'
        Mark 'installer-admission-checked'
        $keeperExit = Wait-Child $keeper 135000
        if ($keeperExit -ne 0) { Report-KeeperFailure }
        Assert-Equal 0 $keeperExit 'Keeper failed to validate real NSIS result'
        Assert-Equal $true (Can-StartProfile) 'Verified NSIS completion kept admission closed'
        $appPath = Path-For 'installed/tetituts-desktop.exe'
        Write-Output "Handoff NSIS installed executable SHA-256 $((Get-FileHash -LiteralPath $appPath -Algorithm SHA256).Hash) ($appPath)"
        $uninstaller = Start-Process -FilePath (Path-For 'installed/uninstall.exe') -ArgumentList '/S' -Wait -PassThru
        Assert-Equal 0 $uninstaller.ExitCode 'Fixture uninstaller failed'
        Assert-Equal $false (Test-Path -LiteralPath $appPath) 'Fixture uninstall left an executable'
        Write-Output 'PASS real NSIS supervised after owner exit and installed executable SHA-256 verified'
    }
} finally {
    foreach ($child in $children) {
        try {
            if (-not $child.HasExited) { $child.Kill($true); [void]$child.WaitForExit(3000) }
        } catch [InvalidOperationException] { }
        finally { $child.Dispose() }
    }
    Remove-Item -LiteralPath $root -Recurse -Force
}

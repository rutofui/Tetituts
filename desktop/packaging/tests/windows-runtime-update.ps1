[CmdletBinding()]
param([Parameter(Mandatory)][ValidateSet('success', 'interrupted', 'manual')][string]$Scenario)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a fresh GitHub-hosted Windows runner.'
}
Set-Location (Join-Path $PSScriptRoot '../..')
$root = Join-Path $env:RUNNER_TEMP ("tetituts-runtime-" + [guid]::NewGuid())
$feed = Join-Path $root 'feed'
$appDir = Join-Path $env:LOCALAPPDATA 'Tetituts'
$app = Join-Path $appDir 'tetituts-desktop.exe'
$uninstall = Join-Path $appDir 'uninstall.exe'
$registry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Tetituts'
$locks = Join-Path $env:APPDATA 'local.tetituts.desktop/package-locks'
if ((Test-Path $appDir) -or (Test-Path $locks) -or (Test-Path $registry)) { throw 'Expected a clean user profile.' }
$origin = 'http://127.0.0.1:43871'
$new = '0.1.4'
$old = '0.1.3'
$result = Join-Path $root 'owner.log'
$server = $null
$installer = $null

function Invoke-Tauri {
    node $tauri @args | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Tauri command failed ($($args[0]))" }
}
function Build-Package($Version, $Destination) {
    $override = @{
        version = $Version
        plugins = @{ updater = @{
            pubkey = (Get-Content -LiteralPath "$key.pub" -Raw).Trim()
            endpoints = @("$origin/latest.json")
            dangerousInsecureTransportProtocol = $true
            requireSignedVersion = $true
        }}
        bundle = @{ windows = @{ nsis = @{ installerHooks = 'packaging/tests/windows-update-qa.nsh' } } }
    }
    $config = Join-Path $root "tauri-$Version.json"
    $override | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $config -Encoding utf8NoBOM
    Invoke-Tauri build --features windows-update-qa --config $config --bundles nsis '--' '--locked' '-j1'
    $built = @(Get-ChildItem "target/release/bundle/nsis/*_${Version}_*-setup.exe")
    if ($built.Count -ne 1) { throw "Expected one packaged installer for version $Version" }
    Copy-Item -LiteralPath $built[0].FullName -Destination $Destination
}
function Install-Silent($Path, [string[]]$Options = @('/S')) {
    $run = Start-Process -FilePath $Path -ArgumentList $Options -Wait -PassThru
    if ($run.ExitCode -ne 0) { throw "NSIS exited with $($run.ExitCode): $Path" }
}
function Read-Registration {
    $entry = Get-ItemProperty -LiteralPath $registry
    [ordered]@{
        DisplayVersion = $entry.DisplayVersion
        MainBinaryName = $entry.MainBinaryName
        InstallLocation = $entry.InstallLocation
        UninstallString = $entry.UninstallString
    }
}
function Assert-Registration($ExpectedEntry) {
    $actual = Read-Registration
    foreach ($name in $ExpectedEntry.Keys) {
        $comparison = if ($name -in 'InstallLocation', 'UninstallString') { 'OrdinalIgnoreCase' } else { 'Ordinal' }
        if (-not [string]::Equals($actual[$name], $ExpectedEntry[$name], $comparison)) {
            throw "Unexpected uninstall registry value for $name."
        }
    }
}
function Assert-StandaloneFiles {
    $files = @(Get-ChildItem -LiteralPath $appDir -File -Recurse -Force |
        ForEach-Object { [IO.Path]::GetRelativePath($appDir, $_.FullName) } | Sort-Object)
    if (($files -join '|') -cne 'tetituts-desktop.exe|uninstall.exe') {
        throw "Unexpected installed files: $($files -join ', ')"
    }
}
function Wait-For($Description, [scriptblock]$Test, $Seconds = 90) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
        $value = & $Test
        if ($value) { return $value }
        if ((Test-Path $result) -and (Select-String -LiteralPath $result -Pattern '^error:' -Quiet)) {
            throw (Get-Content -LiteralPath $result -Raw)
        }
        Start-Sleep -Milliseconds 150
    }
    throw "Timed out waiting for $Description."
}
function Start-App($ProfileName, $Log, [switch]$Update, [ValidateSet('refuse', 'installing', 'precopy')][string]$Fault) {
    $start = [Diagnostics.ProcessStartInfo]::new($app)
    $start.UseShellExecute = $false
    $port = if ($ProfileName -eq 'other') { '43873' } else { '43872' }
    foreach ($arg in @('--profile', $ProfileName, '--port', $port)) { $start.ArgumentList.Add($arg) }
    if ($Update) { $start.ArgumentList.Add("--qa-update-version=$new") }
    $start.Environment['TETITUTS_QA_UPDATE_RESULT'] = $Log
    if ($Fault) { $start.Environment['TETITUTS_QA_UPDATE_FAULT'] = $Fault }
    else { [void]$start.Environment.Remove('TETITUTS_QA_UPDATE_FAULT') }
    [Diagnostics.Process]::Start($start)
}
function Read-Identity($Record) {
    $identity = Get-Content -LiteralPath $Record -Raw | ConvertFrom-Json
    $process = Get-Process -Id $identity.pid
    [void]$process.SafeHandle
    if ($process.StartTime.ToFileTimeUtc() -ne [long]$identity.created) { throw "Process identity changed: $Record" }
    $process
}
try {
    New-Item -ItemType Directory -Path $feed -Force | Out-Null
    npm.cmd ci --prefix packaging/cli --ignore-scripts --no-audit
    if ($LASTEXITCODE -ne 0) { throw 'Could not install pinned Tauri CLI.' }
    $tauri = (Resolve-Path 'packaging/cli/node_modules/@tauri-apps/cli/tauri.js').Path
    $key = Join-Path $root 'test.key'
    $password = [guid]::NewGuid().ToString('N')
    Invoke-Tauri signer generate --ci --password $password --write-keys $key
    $previous = Join-Path $root 'old.exe'
    $candidate = Join-Path $feed 'update.exe'
    Build-Package $old $previous
    Build-Package $new $candidate
    Invoke-Tauri signer sign --private-key-path $key --password $password --app-version $new $candidate
    Remove-Item -LiteralPath $key
    @{
        version = $new
        url = "$origin/update.exe"
        signature = (Get-Content -LiteralPath "$candidate.sig" -Raw).Trim()
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $feed 'latest.json') -Encoding utf8NoBOM

    # An opt-in receipt must never redirect a write outside the transaction.
    $sentinel = Join-Path $root 'nsis-receipt'
    [IO.File]::WriteAllText($sentinel, 'untouched')
    $rejected = Start-Process $candidate -ArgumentList "/S /TETITUTS_RECEIPT=`"$sentinel`"" -Wait -PassThru
    if ($rejected.ExitCode -eq 0 -or [IO.File]::ReadAllText($sentinel) -ne 'untouched') {
        throw 'NSIS accepted a receipt outside the package-lock directory.'
    }
    Install-Silent $uninstall
    Install-Silent $candidate
    Assert-StandaloneFiles
    # Tauri 2.13 stores both absolute paths as quoted registry strings.
    Assert-Registration @{
        DisplayVersion = $new
        MainBinaryName = 'tetituts-desktop.exe'
        InstallLocation = ('"{0}"' -f [IO.Path]::GetFullPath($appDir))
        UninstallString = ('"{0}"' -f [IO.Path]::GetFullPath($uninstall))
    }
    $referenceRegistration = Read-Registration
    $expected = (Get-FileHash -LiteralPath $app).Hash
    $expectedUninstall = (Get-FileHash -LiteralPath $uninstall).Hash
    Install-Silent $uninstall
    if (Test-Path $app) { throw 'Reference installation still exists.' }
    Install-Silent $previous
    $original = (Get-FileHash -LiteralPath $app).Hash
    if ($original -eq $expected) { throw 'Old and candidate installed executables are identical.' }
    Write-Output "Installed SHA256 old=$original candidate=$expected installer=$((Get-FileHash $candidate).Hash)"

    $server = Start-Process python -ArgumentList @('-m', 'http.server', '43871', '--bind', '127.0.0.1') -WorkingDirectory $feed -PassThru
    Wait-For 'local feed' { try { (Invoke-RestMethod "$origin/latest.json" -TimeoutSec 1).version -eq $new } catch { $false } } 15
    if ($Scenario -eq 'success') {
        $refusalLog = Join-Path $root 'refusal.log'
        $refused = Start-App 'update' $refusalLog -Update -Fault refuse
        Wait-For 'CreateProcess refusal after signed verification' {
            (Test-Path $refusalLog) -and (Select-String -LiteralPath $refusalLog -Pattern '^error:.*refused-installer' -Quiet)
        }
        if ($refused.HasExited -or (Get-FileHash $app).Hash -ne $original -or
            (Get-ChildItem -LiteralPath $locks -Recurse -Filter 'intent.json')) {
            throw 'Launch refusal stopped the old process, changed its executable or left a pending transaction.'
        }
        $profileLock = Join-Path $env:APPDATA 'local.tetituts.desktop/profiles/update/profile.lock'
        $file = [IO.File]::Open($profileLock, 'Open', 'ReadWrite', 'ReadWrite')
        try {
            try { $file.Lock(0, 1); throw 'Old process released the original profile lock.' }
            catch [IO.IOException] { if (($_.Exception.GetBaseException().HResult -band 0xffff) -ne 33) { throw } }
        } finally { $file.Dispose() }
        $otherLog = Join-Path $root 'admitted.log'
        $other = Start-App 'other' $otherLog
        Wait-For 'package admission after refusal' { (Test-Path $otherLog) -and (Get-Content $otherLog) -contains "ready:$old" } 15
        if ($other.HasExited -or $refused.HasExited) { throw 'Both old-version profiles must remain available.' }
        foreach ($process in @($other, $refused)) { $process.Kill(); $process.WaitForExit() }
        Write-Output 'PASS refused installer kept the original profile locked and reopened package admission.'
        $owner = Start-App 'update' $result -Update -Fault precopy
    } else {
        $owner = Start-App 'update' $result -Update -Fault installing
    }
    $marker = Wait-For 'NSIS checkpoint' {
        Get-ChildItem -LiteralPath $locks -Recurse -Filter 'nsis-paused' -File -ErrorAction SilentlyContinue
    }
    $transaction = $marker.Directory.FullName
    $checkpointHash = if ($Scenario -eq 'success') { $original } else { $expected }
    $checkpointVersion = if ($Scenario -eq 'success') { $old } else { $new }
    if ((Test-Path (Join-Path $transaction 'nsis-receipt')) -or -not $owner.HasExited -or
        (Get-FileHash $app).Hash -ne $checkpointHash) { throw 'Unexpected package at NSIS checkpoint.' }
    $keeper = Read-Identity (Join-Path $transaction 'keeper-identity.json')
    $installer = Read-Identity (Join-Path $transaction 'installer-identity.json')
    $otherLog = Join-Path $root 'other.log'
    $other = Start-App 'other' $otherLog
    if (-not $other.WaitForExit(15000) -or $other.ExitCode -eq 0 -or
        (Get-Content $otherLog) -notcontains "busy:$checkpointVersion") { throw 'Another profile was admitted during installation.' }

    if ($Scenario -eq 'success') {
        [IO.File]::WriteAllText((Join-Path $transaction 'nsis-resume'), '')
    } else {
        $server.Kill()
        $server.WaitForExit()
        $keeper.Kill()
        $keeper.WaitForExit()
        if (-not $installer.WaitForExit(3000)) { throw 'NSIS survived keeper termination for three seconds.' }
        Assert-Registration $referenceRegistration
        Set-ItemProperty -LiteralPath $registry -Name DisplayVersion -Value $old
        Remove-Item -LiteralPath $uninstall
        if ($Scenario -eq 'manual') {
            Remove-Item -LiteralPath $app
            if ((Test-Path $app) -or (Test-Path $uninstall)) { throw 'Expected both installed executables to be missing.' }
            $intentFile = Join-Path $transaction 'intent.json'
            $intentHash = (Get-FileHash -LiteralPath $intentFile).Hash
            $intent = Get-Content -LiteralPath $intentFile -Raw | ConvertFrom-Json
            if ($intent.version -ne $new -or $intent.installer_sha -ne (Get-FileHash $candidate).Hash) {
                throw 'Manual installer differs from the package previously verified by the updater.'
            }
            Install-Silent $candidate @('/S', '/NS')
            $wrong = Start-Process $app -ArgumentList "--reconcile-windows-manual-install=$old" -Wait -PassThru
            if ($wrong.ExitCode -ne 2 -or (Get-FileHash -LiteralPath $intentFile).Hash -ne $intentHash) {
                throw 'Reconciliation accepted the wrong version or changed its pending intent.'
            }
            $repaired = Start-Process $app -ArgumentList "--reconcile-windows-manual-install=$new" -Wait -PassThru
            $archives = @(Get-ChildItem -LiteralPath (Split-Path -Parent $transaction) -Directory -Filter 'manual-repair-*')
            if ($repaired.ExitCode -ne 0 -or (Test-Path $transaction) -or $archives.Count -ne 1) {
                throw 'Manual reconciliation did not archive the pending transaction.'
            }
            $archivedIntent = Join-Path $archives[0].FullName 'windows-update/intent.json'
            if ((Get-FileHash -LiteralPath $archivedIntent).Hash -ne $intentHash) {
                throw 'The archived intent differs from the original transaction.'
            }
        }
        [void](Start-App 'update' $result)
    }

    Wait-For 'candidate profile admission' { (Test-Path $result) -and (Get-Content $result) -contains "ready:$new" }
    if (-not $owner.HasExited -or (Get-Content $result) -notcontains "started:$new") { throw 'Old process did not hand off.' }
    if ((Get-FileHash $app).Hash -ne $expected -or (Get-FileHash $uninstall).Hash -ne $expectedUninstall) {
        throw 'Installed files differ from the clean candidate reference.'
    }
    Assert-StandaloneFiles
    Assert-Registration $referenceRegistration
    $successors = @(Get-CimInstance Win32_Process -Filter "Name='tetituts-desktop.exe'" |
        Where-Object { $_.ExecutablePath -eq $app -and $_.CommandLine -match '--profile[= ]+"?update"?(?: |$)' -and
            $_.CommandLine -match '--port[= ]+"?43872"?(?: |$)' -and $_.CommandLine -notmatch '--qa-update-version' })
    if ($successors.Count -ne 1) { throw 'Expected one successor retaining the original profile and port.' }
    Write-Output "PASS packaged NSIS $old -> $new ($Scenario), candidate SHA256 $expected, installed files and uninstall registry verified."
} catch {
    if ($result -and (Test-Path -LiteralPath $result)) {
        Write-Warning (Get-Content -LiteralPath $result -Raw)
    }
    if ($transaction) {
        $failure = Join-Path $transaction 'failure.txt'
        if (Test-Path -LiteralPath $failure) { Write-Warning (Get-Content -LiteralPath $failure -Raw) }
    }
    throw
} finally {
    if ($installer -and -not $installer.HasExited) { $installer.Kill(); $installer.WaitForExit() }
    if ($server -and -not $server.HasExited) { $server.Kill(); $server.WaitForExit() }
    if (Test-Path $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}

# Publish pre-staged program bytes exclusively in a nonce-marked temporary fixture.
param(
    [Parameter(Mandatory)][string]$Fixture,
    [Parameter(Mandatory)][string]$Nonce,
    [Parameter(Mandatory)][ValidateSet('current','previous')][string]$Bundle,
    [switch]$LockSecond,
    [ValidateSet('none','checksum','disk_full','disk_replace','install_lease','service_lease','recover',
        'recover_locked','crash_staging','crash_backup','crash_omni','crash_restore','crash_committed')]
    [string]$Fault='none'
)
$ErrorActionPreference = 'Stop'
# The installer initializes the correct edition's built-in modules. Resolve it
# with the runtime itself so this first statement also works with a foreign PATH.
. ([IO.Path]::Combine([IO.Directory]::GetParent($PSScriptRoot).FullName, 'install-rust.ps1')) -FunctionsOnly
$testDir = [IO.Path]::GetFullPath($Fixture)
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd([IO.Path]::DirectorySeparatorChar)
if ([IO.Path]::GetDirectoryName($testDir) -ne $temp -or
    -not [IO.Path]::GetFileName($testDir).StartsWith('ai-tutor-release-install-') -or
    $Nonce -cnotmatch '^[0-9a-f]{32}$' -or
    ((Get-Item -LiteralPath $testDir).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    [IO.File]::ReadAllText((Get-ProjectPath $testDir 'owner.txt')) -cne $Nonce) {
    throw 'Refusing to operate outside the owned temporary fixture.'
}
$installRoot = Get-ProjectPath $testDir ('project with spaces ' + [char]0x5b66 + [char]0x4e60)
$profilePath = Get-ProjectPath $testDir 'synthetic local profile'
if (-not $env:LOCALAPPDATA -or [IO.Path]::GetFullPath($env:LOCALAPPDATA) -ne $profilePath -or
    ((Get-Item -LiteralPath $profilePath).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'A synthetic local profile is required.'
}
$prefix = 'inputs/' + $Bundle + '/'
$plan = Get-Content -LiteralPath (Get-ProjectPath $testDir ($prefix+'program.json')) -Raw -Encoding UTF8 | ConvertFrom-Json
$programs = [string[]]@($plan.program_files)
if ($Bundle -eq 'current') {
    $assets = @(Get-ManagedProgramFiles)
    $currentNames = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($asset in $assets) { [void]$currentNames.Add($asset.Relative.Replace('\','/')) }
    if (-not $currentNames.SetEquals($programs)) { throw 'The frozen bundle differs from the production program inventory.' }
}
$files = @()
foreach ($name in @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe')) {
    $pin = $plan.native_sha256.PSObject.Properties[$name].Value
    if ($pin -cnotmatch '^[0-9a-f]{64}$') { throw 'Missing staged native program digest.' }
    $source = $prefix+'bin/'+$name
    if ($Fault -eq 'checksum' -and $name -eq 'tutorctl.exe') {
        $source = 'corrupted-native-copy'
        $altered = Get-ProjectPath $testDir $source
        [IO.File]::Copy((Get-ProjectPath $testDir ($prefix+'bin/'+$name)), $altered)
        $stream = [IO.File]::Open($altered, [IO.FileMode]::Append)
        try { $stream.WriteByte(1) } finally { $stream.Dispose() }
    }
    $files += [PSCustomObject]@{Source=$source;Relative=('bin/'+$name);Hash=$pin}
}
foreach ($relative in $programs) {
    if (-not (Test-ManagedProgramDestination $relative)) {
        throw 'Unexpected managed program path.'
    }
    $pin = $plan.sha256.PSObject.Properties[$relative].Value
    if ($pin -cnotmatch '^[0-9a-f]{64}$') { throw 'Missing staged program digest.' }
    $files += [PSCustomObject]@{Source=($prefix+'program-files/'+$relative);Relative=$relative;Hash=$pin}
}
if ($plan.ui_manifest_sha256 -cnotmatch '^[0-9a-f]{64}$') { throw 'Missing staged UI manifest digest.' }
$files += [PSCustomObject]@{Source=($prefix+'ui');Relative='frontend/dist';UiTree=$true;Hash=$plan.ui_manifest_sha256}
# No program needs to run in these new isolated roots. Keep any accidental
# activation observable without allowing a model, browser or device to start.
$activity = [PSCustomObject]@{ attempts=0 }
function Start-Process {
    $activity.attempts++
    throw 'Unexpected process activation during the isolated installation.'
}
# Only this nonce-owned validation subprocess can pause or inject faults.
# Production contains no environment switch or synthetic failure path.
function Wait-DriverInterruption([string]$Point) {
    $marker = Get-ProjectPath $testDir ('paused-'+$Fault+'.json')
    $sig = @{ schema_version=1; nonce=$Nonce; pid=$PID; point=$Point; process_start_attempts=$activity.attempts }
    [IO.File]::WriteAllText($marker+'.tmp', ($sig | ConvertTo-Json -Compress))
    [IO.File]::Move($marker+'.tmp', $marker)
    [Threading.Thread]::Sleep(150000)
    throw 'Interruption controller did not terminate its paused child.'
}
if ($Fault -in @('crash_staging','disk_full')) {
    $copy = (Get-Item Function:\Copy-InstallFile).ScriptBlock
    function Copy-InstallFile([string]$Source,[string]$Destination,[string]$Hash) {
        if ($Fault -eq 'disk_full' -and [IO.Path]::GetFileName($Destination) -eq 'tutorctl.exe') {
            throw [IO.IOException]::new('Injected disk full during staged write.', -2147024784)
        }
        & $copy $Source $Destination $Hash
        if ($Fault -eq 'crash_staging') { Wait-DriverInterruption 'copied_first_payload' }
    }
}
if ($Fault -in @('crash_backup','crash_omni','crash_restore','disk_replace')) {
    $move = (Get-Item Function:\Move-InstallPath).ScriptBlock
    function Move-InstallPath([string]$Source,[string]$Destination,[bool]$UiTree) {
        $from = $Source.Replace('\','/')
        $to = $Destination.Replace('\','/')
        if ($Fault -eq 'disk_replace' -and $from -like '*/program-updates/*/bin/ptz-read-probe.exe') {
            throw [IO.IOException]::new('Injected disk full during target rename.', -2147024784)
        }
        & $move $Source $Destination $UiTree
        if ($Fault -eq 'crash_backup' -and $to -like '*/program-backups/*/bin/ptz-read-probe.exe') {
            Wait-DriverInterruption 'old_second_executable_moved_to_backup'
        }
        if ($Fault -eq 'crash_omni' -and $from -like '*/program-updates/*/bin/omni-service/engine.py') {
            Wait-DriverInterruption 'new_omni_engine_installed'
        }
        if ($Fault -eq 'crash_restore' -and $from -like '*/program-backups/*/bin/ptz-read-probe.exe') {
            Wait-DriverInterruption 'old_second_executable_restored'
        }
    }
}
if ($Fault -eq 'crash_committed') {
    $clear = (Get-Item Function:\Clear-InstallTransaction).ScriptBlock
    function Clear-InstallTransaction($Transaction) {
        if ($Transaction.Phase -eq 'committed') { Wait-DriverInterruption 'committed_before_cleanup' }
        & $clear $Transaction
    }
}
$held = $null
try {
    if ($LockSecond) {
        if ([IO.Path]::DirectorySeparatorChar -ne '\') { throw 'The locked-target exercise requires Windows file sharing.' }
        $held = [IO.File]::Open((Get-ProjectPath $installRoot 'bin/ptz-read-probe.exe'),
            [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    }
    if ($Fault -in @('install_lease','service_lease','recover_locked')) {
        $name = if ($Fault -eq 'install_lease') { 'runtime/program-install.lock' } else { 'runtime/server.lock' }
        $held = [IO.File]::Open((Get-ProjectPath $installRoot $name), [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    }
    if ($Fault -in @('recover','recover_locked','crash_restore')) {
        $result = Invoke-ProjectInstall -Root $installRoot -RecoverOnly
    } else {
        $result = Invoke-ProjectInstall -Root $installRoot -SourceRoot $testDir -Files $files -OmniBundleVersion $plan.omni_bundle_version
    }
} finally {
    if ($held) { $held.Dispose() }
}
if ($result.installation.backup) {
    $result.installation.backup = $result.installation.backup.Substring($installRoot.Length+1).Replace('\','/')
}
if ($result.installation.detail) { $result.installation.detail = $result.installation.detail.Replace($testDir,'<fixture>') }
$receipt = [PSCustomObject]@{ schema_version=1; install=$result; process_start_attempts=$activity.attempts; fault_injected=([bool]$LockSecond -or $Fault -notin @('none','recover')) }
ConvertTo-InstallReceiptJson $receipt -Depth 7

# Publish pre-staged program bytes exclusively in a nonce-marked temporary fixture.
param(
    [Parameter(Mandatory)][string]$Fixture,
    [Parameter(Mandatory)][string]$Nonce,
    [Parameter(Mandatory)][ValidateSet('current','previous')][string]$Bundle,
    [switch]$LockSecond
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
$installRoot = Get-ProjectPath $testDir 'project with spaces'
$profilePath = Get-ProjectPath $testDir 'synthetic local profile'
if (-not $env:LOCALAPPDATA -or [IO.Path]::GetFullPath($env:LOCALAPPDATA) -ne $profilePath -or
    ((Get-Item -LiteralPath $profilePath).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'A synthetic local profile is required.'
}
$prefix = 'inputs/' + $Bundle + '/'
$plan = Get-Content -LiteralPath (Get-ProjectPath $installRoot ($prefix+'program.json')) -Raw -Encoding UTF8 | ConvertFrom-Json
$programs = [string[]]@($plan.program_files)
if ($Bundle -eq 'current') {
    $assets = @(Get-LocalSpeechProgramFiles) + @(Get-LocalAsrProgramFiles) + @(Get-FinalAsrProgramFiles) + @(Get-LocalMemoryProgramFiles)
    $currentNames = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($asset in $assets) { [void]$currentNames.Add($asset.Relative.Replace('\','/')) }
    if (-not $currentNames.SetEquals($programs)) { throw 'The frozen bundle differs from the production program inventory.' }
}
$files = @()
foreach ($name in @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe')) {
    $files += [PSCustomObject]@{Source=($prefix+'bin/'+$name);Relative=('bin/'+$name)}
}
foreach ($relative in $programs) {
    if ($relative -cnotmatch '^bin/(local-speech|local-asr|final-asr|local-memory)/[A-Za-z0-9][A-Za-z0-9_.-]*$' -or $relative.Contains('..')) {
        throw 'Unexpected managed program path.'
    }
    $files += [PSCustomObject]@{Source=($prefix+'program-files/'+$relative);Relative=$relative}
}
$files += [PSCustomObject]@{Source=($prefix+'ui');Relative='frontend/dist';UiTree=$true}
# No program needs to run in these new isolated roots. Keep any accidental
# activation observable without allowing a model, browser or device to start.
$activity = [PSCustomObject]@{ attempts=0 }
function Start-Process {
    $activity.attempts++
    throw 'Unexpected process activation during the isolated installation.'
}
$held = $null
try {
    if ($LockSecond) {
        if ([IO.Path]::DirectorySeparatorChar -ne '\') { throw 'The locked-target exercise requires Windows file sharing.' }
        $held = [IO.File]::Open((Get-ProjectPath $installRoot 'bin/ptz-read-probe.exe'),
            [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    }
    $result = Invoke-ProjectInstall -Root $installRoot -Files $files
} finally {
    if ($held) { $held.Dispose() }
}
if ($result.installation.backup) {
    $result.installation.backup = $result.installation.backup.Substring($installRoot.Length+1).Replace('\','/')
}
if ($result.installation.detail) { $result.installation.detail = $result.installation.detail.Replace($testDir,'<fixture>') }
[PSCustomObject]@{ schema_version=1; install=$result; process_start_attempts=$activity.attempts; fault_injected=[bool]$LockSecond } |
    ConvertTo-Json -Depth 7 -Compress

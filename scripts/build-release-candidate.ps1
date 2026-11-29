param(
    [string]$OutputDirectory,
    [string]$PythonExecutable = 'python',
    [switch]$NoHttpSmoke
)
$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'This candidate build requires a Windows x64 host. Offline fixture checks have separate entry points.'
}
$taskRoot = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$taskPreviousLocation = Get-Location
$taskRunId = [Guid]::NewGuid().ToString('N')
$taskReport = [ordered]@{
    schema_version = 1
    run_id = $taskRunId
    status = 'preparing'
    production_data_used = $false
    devices_requested = $false
    browser_requested = $false
    commands = @()
}
function Invoke-CandidateCommand([string]$Program, [string[]]$Arguments) {
    $taskCommand = [ordered]@{
        program = $Program
        arguments = $Arguments
        started_at = [DateTime]::UtcNow.ToString('o')
        exit_code = $null
    }
    $taskReport.commands += $taskCommand
    & $Program @Arguments
    $taskCode = $LASTEXITCODE
    $taskCommand.exit_code = $taskCode
    $taskCommand.finished_at = [DateTime]::UtcNow.ToString('o')
    if ($taskCode -ne 0) { throw ('Candidate command failed: ' + $Program + ' (exit ' + $taskCode + ').') }
}
function Get-CandidateGitState {
    $taskSha = (& git -C $taskRoot rev-parse HEAD | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $taskSha -notmatch '^[0-9a-f]{40}$') { throw 'A Git checkout with a full commit SHA is required.' }
    $taskChanges = (& git -C $taskRoot status --porcelain --untracked-files=normal | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect candidate source status.' }
    return [PSCustomObject]@{ sha=$taskSha; dirty=([bool]$taskChanges) }
}
try {
    Set-Location -LiteralPath $taskRoot
    $taskBefore = Get-CandidateGitState
    if ($taskBefore.dirty) { throw 'Commit or isolate source edits before creating a release candidate.' }
    $taskOutput = if ($OutputDirectory) {
        [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory))
    } else { Join-Path $taskRoot ('target\rc-' + $taskRunId) }
    $taskRepoPrefix = $taskRoot.TrimEnd('\') + '\'
    $taskTargetPrefix = (Join-Path $taskRoot 'target').TrimEnd('\') + '\'
    if ($taskOutput.StartsWith($taskRepoPrefix, [StringComparison]::OrdinalIgnoreCase) -and
        -not $taskOutput.StartsWith($taskTargetPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Within the checkout, put candidate output below target so release evidence cannot dirty its own source.'
    }
    if (Test-Path -LiteralPath $taskOutput) { throw 'Candidate output must be a new directory; previous candidates are retained.' }
    $taskPython = Get-Command $PythonExecutable -CommandType Application -ErrorAction Stop
    $taskPowerShell = Join-Path $PSHOME 'powershell.exe'
    if (-not (Test-Path -LiteralPath $taskPowerShell)) {
        $taskPowerShell = (Get-Command powershell.exe -CommandType Application -ErrorAction Stop).Source
    }
    New-Item -ItemType Directory -Path $taskOutput | Out-Null
    $taskReport.git = $taskBefore
    $taskReport.started_at = [DateTime]::UtcNow.ToString('o')
    $taskReport.host = [ordered]@{ os=[Environment]::OSVersion.VersionString; powershell=$PSVersionTable.PSVersion.ToString() }
    $taskReport.build_script_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $PSCommandPath).Hash.ToLowerInvariant()
    $taskReport.status = 'building_native'
    # A private target directory and explicit target prevent environment overrides
    # or another build from causing this run to copy a pre-existing executable.
    $taskNativeBuild = Join-Path $taskOutput 'native-build'
    $taskNativeRelease = Join-Path $taskNativeBuild 'x86_64-pc-windows-msvc\release'
    Invoke-CandidateCommand $taskPowerShell @('-NoProfile','-ExecutionPolicy','Bypass','-File',
        (Join-Path $PSScriptRoot 'build-rust.ps1'),'build','--locked','--release','-p','ai-tutor',
        '--target-dir',$taskNativeBuild,'--target','x86_64-pc-windows-msvc',
        '--bin','ai-tutor','--bin','ptz-read-probe','--bin','tutorctl','--bin','ptz-calibrate-probe')
    $taskReport.status = 'building_ui'
    $taskUi = Join-Path $taskOutput 'ui'
    Invoke-CandidateCommand $taskPowerShell @('-NoProfile','-ExecutionPolicy','Bypass','-File',
        (Join-Path $taskRoot 'frontend\build.ps1'),'-OutputDirectory',$taskUi)
    $taskAfter = Get-CandidateGitState
    if ($taskAfter.sha -ne $taskBefore.sha -or $taskAfter.dirty) { throw 'Source changed during the candidate build; do not use this output as release evidence.' }
    $taskBin = Join-Path $taskOutput 'bin'
    New-Item -ItemType Directory -Path $taskBin | Out-Null
    $taskReport.native_files = [ordered]@{}
    foreach ($taskName in @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe')) {
        $taskTarget = Join-Path $taskBin $taskName
        Copy-Item -LiteralPath (Join-Path $taskNativeRelease $taskName) -Destination $taskTarget
        $taskReport.native_files[$taskName] = (Get-FileHash -Algorithm SHA256 -LiteralPath $taskTarget).Hash.ToLowerInvariant()
    }
    Remove-Item -LiteralPath $taskNativeBuild -Recurse -Force
    $taskExe = Join-Path $taskBin 'ai-tutor.exe'
    $taskManifest = Join-Path $taskOutput 'candidate-manifest.json'
    Invoke-CandidateCommand $taskPython.Source @((Join-Path $PSScriptRoot 'validation\release_artifacts.py'),
        'create','--root',$taskRoot,'--exe',$taskExe,'--ui',$taskUi,'--manifest',$taskManifest)
    $taskDigest = (Get-FileHash -Algorithm SHA256 -LiteralPath $taskManifest).Hash.ToLowerInvariant()
    $taskReport.candidate_manifest_sha256 = $taskDigest
    [IO.File]::WriteAllText((Join-Path $taskOutput 'candidate-manifest.sha256'), $taskDigest + '  candidate-manifest.json' + [Environment]::NewLine)
    $taskReport.status = 'built_http_not_run'
    if (-not $NoHttpSmoke) {
        $taskReport.status = 'running_http'
        Invoke-CandidateCommand $taskPython.Source @((Join-Path $PSScriptRoot 'validation\release_http_smoke.py'),
            '--root',$taskRoot,'--exe',$taskExe,'--ui',$taskUi,'--manifest',$taskManifest,
            '--manifest-sha256',$taskDigest,'--output',(Join-Path $taskOutput 'http'),'--no-browser')
        $taskReport.status = 'verified_http'
    }
    Write-Host ('Candidate retained at: ' + $taskOutput)
} catch {
    $taskReport.failed_phase = $taskReport.status
    $taskReport.status = 'failed'
    $taskReport.error = $_.Exception.Message
    throw
} finally {
    $taskReport.finished_at = [DateTime]::UtcNow.ToString('o')
    if ($taskOutput -and (Test-Path -LiteralPath $taskOutput -PathType Container) -and $taskReport.git) {
        [IO.File]::WriteAllText((Join-Path $taskOutput 'release-build.json'),
            ($taskReport | ConvertTo-Json -Depth 10), [Text.UTF8Encoding]::new($false))
    }
    Set-Location -LiteralPath $taskPreviousLocation
}

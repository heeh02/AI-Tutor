param(
    [string]$OutputDirectory,
    [string]$PythonExecutable = 'python',
    [switch]$NoHttpSmoke,
    [string]$NativeTempRoot
)
$ErrorActionPreference = 'Stop'
# A caller running PowerShell 7 can pass its module search path to Windows
# PowerShell. Import this engine's core modules explicitly before using them.
foreach ($taskModule in @('Microsoft.PowerShell.Management', 'Microsoft.PowerShell.Utility')) {
    $taskModulePath = [IO.Path]::Combine($PSHOME, 'Modules', $taskModule, ($taskModule + '.psd1'))
    Import-Module -Name $taskModulePath -Scope Local -ErrorAction Stop
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'This candidate build requires a Windows x64 host. Offline fixture checks have separate entry points.'
}
$taskRoot = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$taskPreviousLocation = Get-Location
$taskRunId = [Guid]::NewGuid().ToString('N')
$taskReport = [ordered]@{
    schema_version = 2
    run_id = $taskRunId
    status = 'preparing'
    production_data_used = $false
    devices_requested = $false
    browser_requested = $false
    commands = @()
}
$taskDestination = $null
$taskOutput = $null
$taskNativeBuild = $null
$taskEnvironment = @{}
$taskReady = $false
function Get-CandidateReportArgument([string]$Argument) {
    foreach ($entry in @(@($taskNativeBuild,'{native-target}'),@($taskOutput,'{candidate}'),@($taskRoot,'{root}'))) {
        $prefix = $entry[0]
        if (!$prefix) { continue }
        if ($Argument -eq $prefix) { return $entry[1] }
        if ($Argument.StartsWith($prefix + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
            return ($entry[1] + $Argument.Substring($prefix.Length).Replace('\','/'))
        }
    }
    if ($taskPython -and $Argument -eq $taskPython.Source) { return '{python}' }
    return $Argument
}
function Set-CandidateBuildVariable([string]$Name, [string]$Value) {
    if (!$taskEnvironment.ContainsKey($Name)) { $taskEnvironment[$Name] = [Environment]::GetEnvironmentVariable($Name) }
    [Environment]::SetEnvironmentVariable($Name, $Value)
}
function Invoke-CandidateCommand([string]$Program, [string[]]$Arguments) {
    $taskCommand = [ordered]@{
        program = [IO.Path]::GetFileName($Program)
        arguments = @($Arguments | ForEach-Object { Get-CandidateReportArgument $_ })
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
function Assert-CandidateDirectoryPath([string]$Path) {
    # Inspect every existing ancestor before creating a directory or compiling.
    # GetFullPath alone cannot detect a junction below an otherwise safe target.
    $taskInspect = [IO.Path]::GetFullPath($Path)
    while ($taskInspect) {
        try {
            $taskAttributes = [IO.File]::GetAttributes($taskInspect)
            if (($taskAttributes -band [IO.FileAttributes]::ReparsePoint) -or
                -not ($taskAttributes -band [IO.FileAttributes]::Directory)) {
                throw ('Candidate directories must not traverse a redirected or non-directory path: ' + $taskInspect)
            }
        } catch [IO.FileNotFoundException] {
            # A new leaf is allowed; its existing ancestors still need checking.
        } catch [IO.DirectoryNotFoundException] {}
        $taskInspect = [IO.Path]::GetDirectoryName($taskInspect)
    }
}
function Get-CandidateNativeDigest([string]$Path) {
    Assert-CandidateDirectoryPath ([IO.Path]::GetDirectoryName($Path))
    $file = [IO.FileInfo]::new($Path)
    if (!$file.Exists -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -le 0) {
        throw ('Expected an ordinary, non-empty native compiler output: ' + $file.Name)
    }
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}
function Get-CandidatePhysicalDirectory([string]$Directory) {
    # Installation and publication use the same existing-ancestor checks and
    # GetLongPathNameW expansion. Scope the dot-source to this function.
    . (Join-Path $PSScriptRoot 'install-rust.ps1') -FunctionsOnly
    Get-FrozenPhysicalPath $Directory 'target'
}
function Publish-CandidateDirectory([string]$Stage, [string]$Destination) {
    Assert-CandidateDirectoryPath $Stage
    Assert-CandidateDirectoryPath $Destination
    # Same volume, no overwrite even if a competing publisher won the race.
    [IO.Directory]::Move($Stage,$Destination)
}
function New-CandidateNativeTarget([string]$RequestedParent) {
    # MSBuild FileTracker can lose non-ASCII characters in its intermediate log paths.
    # Keep the CMake/Cargo tree short and independent of the final publication path.
    $parents = if ($RequestedParent) { @($RequestedParent) } else {
        @($env:RUNNER_TEMP, [IO.Path]::GetTempPath(), (Join-Path $taskRoot 'target'))
    }
    $separator = [IO.Path]::DirectorySeparatorChar
    $sourcePrefix = $taskRoot + $separator
    $targetPrefix = [IO.Path]::Combine($taskRoot, 'target') + $separator
    foreach ($parent in $parents) {
        if (!$parent -or ![IO.Path]::IsPathRooted($parent) -or ![IO.Directory]::Exists($parent)) { continue }
        try {
            $physicalParent = Get-CandidatePhysicalDirectory $parent
            $path = [IO.Path]::Combine($physicalParent, 'f1-' + [IO.Path]::GetRandomFileName())
            # MSBuild can expand DOS aliases. Apply the 80-character bound to
            # the physical path, with room for the observed 174-character suffix.
            if ($path.Length -gt 80 -or $path -cmatch '[^\x20-\x7E]') { continue }
            if ($path.StartsWith($sourcePrefix,[StringComparison]::OrdinalIgnoreCase) -and
                !$path.StartsWith($targetPrefix,[StringComparison]::OrdinalIgnoreCase)) { continue }
            Assert-CandidateDirectoryPath $path
            # mkdir is an exclusive filesystem operation. A competing creator
            # cannot turn an already-allocated path into this build's workspace.
            & $taskPython.Source -I -c 'import os, sys; os.mkdir(sys.argv[1], 0o700)' $path
            if ($LASTEXITCODE -ne 0) { throw 'Could not reserve the native compilation directory.' }
            return $path
        } catch {
            if ($RequestedParent) { throw }
        }
    }
    throw 'Specify -NativeTempRoot with a writable ASCII directory outside the checkout or under target. Its generated child path must fit in 80 characters.'
}
function Get-CandidateProgramAssets([string]$SourceRoot) {
    # Use the production installer's reviewed bundle list; never package weights,
    # local policies, reference recordings or credentials alongside program code.
    . (Join-Path $SourceRoot 'scripts\install-rust.ps1') -FunctionsOnly
    foreach ($asset in @(Get-ManagedProgramFiles)) {
        if (-not (Test-ManagedProgramDestination $asset.Relative.Replace('\','/'))) { throw 'Unexpected managed asset destination.' }
        $asset
    }
}
function Invoke-CandidateSourceCheck([string]$Operation, [switch]$CheckCompilerReceipts) {
    $environment = @{}
    Get-ChildItem Env: | ForEach-Object { $environment[$_.Name] = $_.Value }
    $native = Get-WindowsNativeBuildTools $environment
    [IO.File]::WriteAllText($taskToolInfo, ($native | ConvertTo-Json -Depth 4), [Text.UTF8Encoding]::new($false))
    $arguments = @((Join-Path $taskRoot 'scripts/validation/release_source.py'),$Operation,'--root',$taskRoot,
        '--record',$taskCapture,'--native-tools',$taskToolInfo)
    if ($Operation -eq 'capture') { $arguments += @('--tool-paths',$taskToolPaths) }
    if ($CheckCompilerReceipts) { $arguments += @('--compile-receipts',$taskCompilerReceipts,'--check-compile-arguments') }
    Invoke-CandidateCommand $taskPython.Source $arguments
}
try {
    Assert-CandidateDirectoryPath $taskRoot
    Set-Location -LiteralPath $taskRoot
    $taskBefore = Get-CandidateGitState
    if ($taskBefore.dirty) { throw 'Commit or isolate source edits before creating a release candidate.' }
    $taskDestination = if ($OutputDirectory) {
        [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory))
    } else { Join-Path $taskRoot ('target\rc-' + $taskRunId) }
    Assert-CandidateDirectoryPath $taskDestination
    $taskRoot = Get-CandidatePhysicalDirectory $taskRoot
    $taskDestination = Get-CandidatePhysicalDirectory $taskDestination
    $sep = [IO.Path]::DirectorySeparatorChar
    $taskRepoPrefix = $taskRoot.TrimEnd($sep) + $sep
    $taskTargetPrefix = (Join-Path $taskRoot 'target').TrimEnd($sep) + $sep
    if ($taskDestination.StartsWith($taskRepoPrefix, [StringComparison]::OrdinalIgnoreCase) -and
        -not $taskDestination.StartsWith($taskTargetPrefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Within the checkout, put candidate output below target so release evidence cannot dirty its own source.'
    }
    if (Test-Path -LiteralPath $taskDestination) { throw 'Candidate output must be a new directory; previous candidates are retained.' }
    $taskPython = Get-Command $PythonExecutable -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $taskPowerShell = Join-Path $PSHOME 'powershell.exe'
    if (-not (Test-Path -LiteralPath $taskPowerShell)) {
        $taskPowerShell = (Get-Command powershell.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    }
    $taskParent = [IO.Path]::GetDirectoryName($taskDestination)
    [void][IO.Directory]::CreateDirectory($taskParent)
    $taskOutput = Join-Path $taskParent ('.' + [IO.Path]::GetFileName($taskDestination) + '.build-' + $taskRunId)
    New-Item -ItemType Directory -Path $taskOutput -ErrorAction Stop | Out-Null
    . (Join-Path $PSScriptRoot 'windows-toolchain.ps1')
    $taskReport.git = $taskBefore
    $taskReport.started_at = [DateTime]::UtcNow.ToString('o')
    $taskReport.host = [ordered]@{ os=[Environment]::OSVersion.VersionString; powershell=$PSVersionTable.PSVersion.ToString() }
    $taskReport.build_script_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $PSCommandPath).Hash.ToLowerInvariant()
    $taskReport.status = 'capturing_build_inputs'
    $taskPrivate = Join-Path $taskOutput '.source-check'
    [void][IO.Directory]::CreateDirectory($taskPrivate)
    $taskCapture = Join-Path $taskPrivate 'source.json'
    $taskToolInfo = Join-Path $taskPrivate 'native-tools.json'
    $taskToolPaths = Join-Path $taskPrivate 'selected-tools.json'
    $taskCompilerReceipts = Join-Path $taskOutput 'compiler-receipts'
    [void][IO.Directory]::CreateDirectory($taskCompilerReceipts)
    Set-CandidateBuildVariable 'VSCMD_SKIP_SENDTELEMETRY' '1'
    Invoke-CandidateSourceCheck 'capture'
    $captured = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($taskCapture))
    $selected = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($taskToolPaths))
    if ($captured.source_inputs.git.dirty -or $captured.source_inputs.git.sha -cne $taskBefore.sha) { throw 'Candidate source Git changed before compilation.' }
    $taskReport.source_inputs = $captured.source_inputs
    $taskReport.tools = $captured.tools
    $taskSourceHashes = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($inputFile in $captured.source_inputs.files) { $taskSourceHashes.Add($inputFile.path,$inputFile.sha256) }
    Set-CandidateBuildVariable 'AI_TUTOR_BUILD_CARGO' $selected.cargo
    Set-CandidateBuildVariable 'RUSTC' $selected.rustc
    Set-CandidateBuildVariable 'AI_TUTOR_BUILD_NODE' $selected.node
    Set-CandidateBuildVariable 'AI_TUTOR_WASM_BINDGEN' $selected.wasm_bindgen
    Set-CandidateBuildVariable 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER' $selected.msvc_link
    Set-CandidateBuildVariable 'LIBCLANG_PATH' $selected.libclang
    Set-CandidateBuildVariable 'CMAKE_x86_64-pc-windows-msvc' $selected.cmake
    Set-CandidateBuildVariable 'CC_x86_64-pc-windows-msvc' $selected.msvc_cl
    Set-CandidateBuildVariable 'CXX_x86_64-pc-windows-msvc' $selected.msvc_cl
    $taskReport.status = 'building_native'
    # A private target directory and explicit target prevent environment overrides
    # or another build from causing this run to copy a pre-existing executable.
    $taskNativeBuild = New-CandidateNativeTarget $NativeTempRoot
    Set-CandidateBuildVariable 'AI_TUTOR_COMPILE_PYTHON' $taskPython.Source
    Set-CandidateBuildVariable 'AI_TUTOR_COMPILE_RECEIPT' (Join-Path $taskCompilerReceipts 'native.json')
    $taskNativeRelease = Join-Path $taskNativeBuild 'x86_64-pc-windows-msvc\release'
    $taskNativeArguments = @('build','--locked','--release','-p','ai-tutor',
        '--features','windows-diagnostics',
        '--target-dir',$taskNativeBuild,'--target','x86_64-pc-windows-msvc',
        '--bin','ai-tutor','--bin','ptz-read-probe','--bin','tutorctl','--bin','ptz-calibrate-probe')
    $taskNativeRequest = @{arguments=$taskNativeArguments} | ConvertTo-Json -Compress
    [IO.File]::WriteAllText((Join-Path $taskPrivate 'native-argv.json'),$taskNativeRequest,[Text.UTF8Encoding]::new($false))
    Invoke-CandidateCommand $taskPowerShell (@('-NoProfile','-ExecutionPolicy','Bypass','-File',
        (Join-Path $taskRoot 'scripts/build-rust.ps1')) + $taskNativeArguments)
    # Record the fresh native target while the successful compiler invocation
    # is still the last build step. The UI build can take several minutes.
    $taskReport.native_files = [ordered]@{}
    foreach ($taskName in @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe')) {
        $taskReport.native_files[$taskName] = Get-CandidateNativeDigest (Join-Path $taskNativeRelease $taskName)
    }
    $taskReport.status = 'building_ui'
    Set-CandidateBuildVariable 'AI_TUTOR_COMPILE_RECEIPT' (Join-Path $taskCompilerReceipts 'ui.json')
    Set-CandidateBuildVariable 'AI_TUTOR_UI_COMPILE_ARGUMENTS' (Join-Path $taskPrivate 'ui-argv.json')
    $taskUi = Join-Path $taskOutput 'ui'
    Invoke-CandidateCommand $taskPowerShell @('-NoProfile','-ExecutionPolicy','Bypass','-File',
        (Join-Path $taskRoot 'frontend\build.ps1'),'-OutputDirectory',$taskUi,'-Release','-PythonExecutable',$taskPython.Source)
    Set-CandidateBuildVariable 'AI_TUTOR_UI_COMPILE_ARGUMENTS' $null
    $taskUiManifest = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText((Join-Path $taskUi 'build-manifest.json')))
    if ($taskUiManifest.schema_version -ne 2 -or $taskUiManifest.build_mode -cne 'release' -or
        $taskUiManifest.source_inputs.sha256 -cne $captured.source_inputs.sha256) { throw 'Native and release UI build source inventories differ.' }
    foreach ($name in 'cargo','rustc','wasm_bindgen','node') {
        if ($captured.tools.$name.sha256 -cne $taskUiManifest.tools.$name.sha256 -or
            $captured.tools.$name.version -cne $taskUiManifest.tools.$name.version) { throw "Native and UI selected different tools: $name" }
    }
    Invoke-CandidateSourceCheck 'check'
    $taskBin = Join-Path $taskOutput 'bin'
    New-Item -ItemType Directory -Path $taskBin | Out-Null
    $taskReport.status = 'copying_native_outputs'
    foreach ($taskName in $taskReport.native_files.Keys) {
        $taskSourceBinary = Join-Path $taskNativeRelease $taskName
        if ((Get-CandidateNativeDigest $taskSourceBinary) -cne $taskReport.native_files[$taskName]) {
            throw ('Native compiler output changed before packaging: ' + $taskName)
        }
        $taskTarget = Join-Path $taskBin $taskName
        [IO.File]::Copy($taskSourceBinary, $taskTarget)
        if ((Get-CandidateNativeDigest $taskTarget) -cne $taskReport.native_files[$taskName]) {
            throw ('Packaged native file differs from the compiler output: ' + $taskName)
        }
    }
    $taskReport.program_files = [ordered]@{}
    foreach ($taskAsset in @(Get-CandidateProgramAssets $taskRoot)) {
        $taskRelative = $taskAsset.Relative.Replace('\','/')
        if ($taskReport.program_files.Contains($taskRelative)) {
            throw 'Invalid or duplicate program bundle destination.'
        }
        $taskSource = Join-Path $taskRoot $taskAsset.Source
        $taskProgramTarget = Join-Path (Join-Path $taskOutput 'program-files') $taskRelative
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($taskProgramTarget)) | Out-Null
        $taskSourceDigest = (Get-FileHash -Algorithm SHA256 -LiteralPath $taskSource).Hash.ToLowerInvariant()
        $taskSourceName = $taskAsset.Source.Replace('\','/')
        if (!$taskSourceHashes.ContainsKey($taskSourceName) -or $taskSourceDigest -cne $taskSourceHashes[$taskSourceName]) {
            throw ('Program bundle source differs from the pre-build inventory: ' + $taskRelative)
        }
        [IO.File]::Copy($taskSource, $taskProgramTarget)
        $taskDestinationDigest = (Get-FileHash -Algorithm SHA256 -LiteralPath $taskProgramTarget).Hash.ToLowerInvariant()
        if ($taskSourceDigest -cne $taskDestinationDigest) { throw ('Program bundle changed during copy: ' + $taskRelative) }
        $taskReport.program_files[$taskRelative] = $taskDestinationDigest
    }
    Assert-CandidateDirectoryPath $taskNativeBuild
    Remove-Item -LiteralPath $taskNativeBuild -Recurse -Force
    $taskNativeBuild = $null
    $taskExe = Join-Path $taskBin 'ai-tutor.exe'
    $taskManifest = Join-Path $taskOutput 'candidate-manifest.json'
    Invoke-CandidateCommand $taskPython.Source @((Join-Path $taskRoot 'scripts/validation/release_artifacts.py'),
        'create','--root',$taskRoot,'--exe',$taskExe,'--ui',$taskUi,'--manifest',$taskManifest)
    $taskDigest = (Get-FileHash -Algorithm SHA256 -LiteralPath $taskManifest).Hash.ToLowerInvariant()
    $taskReport.candidate_manifest_sha256 = $taskDigest
    [IO.File]::WriteAllText((Join-Path $taskOutput 'candidate-manifest.sha256'), $taskDigest + '  candidate-manifest.json' + [Environment]::NewLine)
    Write-Host ('Candidate manifest SHA-256: ' + $taskDigest)
    $taskReport.status = 'built_http_not_run'
    if (-not $NoHttpSmoke) {
        $taskReport.status = 'running_http'
        Invoke-CandidateCommand $taskPython.Source @((Join-Path $taskRoot 'scripts/validation/release_http_smoke.py'),
            '--root',$taskRoot,'--exe',$taskExe,'--ui',$taskUi,'--manifest',$taskManifest,
            '--manifest-sha256',$taskDigest,'--output',(Join-Path $taskOutput 'http'),'--no-browser')
        $taskReport.status = 'verified_http'
    }
    $taskCompletionStatus = $taskReport.status
    $taskReport.status = 'verifying_candidate_bytes'
    Invoke-CandidateCommand $taskPython.Source @((Join-Path $taskRoot 'scripts/validation/release_artifacts.py'),
        'verify','--root',$taskRoot,'--exe',$taskExe,'--ui',$taskUi,'--manifest',$taskManifest,'--manifest-sha256',$taskDigest)
    $taskReport.status = 'verifying_source_and_compiler_receipts'
    Invoke-CandidateSourceCheck 'check' -CheckCompilerReceipts
    $taskReport.compiler_receipts = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText((Join-Path $taskPrivate 'compiler-receipts.json')))
    $taskReport.status = 'verifying_native_outputs'
    foreach ($taskName in $taskReport.native_files.Keys) {
        if ((Get-CandidateNativeDigest (Join-Path $taskBin $taskName)) -cne $taskReport.native_files[$taskName]) {
            throw ('Native file changed before candidate publication: ' + $taskName)
        }
    }
    $taskReport.status = $taskCompletionStatus
    $taskReady = $true
} catch {
    $taskReport.failed_phase = $taskReport.status
    $taskReport.status = 'failed'
    $taskReport.error = $_.Exception.Message
    throw
} finally {
    foreach ($name in $taskEnvironment.Keys) { [Environment]::SetEnvironmentVariable($name,$taskEnvironment[$name]) }
    Set-Location -LiteralPath $taskPreviousLocation
    if ($taskNativeBuild -and [IO.Directory]::Exists($taskNativeBuild)) {
        try {
            Assert-CandidateDirectoryPath $taskNativeBuild
            Remove-Item -LiteralPath $taskNativeBuild -Recurse -Force -ErrorAction Stop
        } catch {
            Write-Warning ('Could not remove this run''s native compilation directory: ' + $taskNativeBuild)
        }
    }
    $taskReport.finished_at = [DateTime]::UtcNow.ToString('o')
    if ($taskOutput -and (Test-Path -LiteralPath $taskOutput -PathType Container) -and $taskReport.git) {
        if ($taskPrivate -and [IO.Directory]::Exists($taskPrivate)) { [IO.Directory]::Delete($taskPrivate,$true) }
        [IO.File]::WriteAllText((Join-Path $taskOutput 'release-build.json'),
            ($taskReport | ConvertTo-Json -Depth 10), [Text.UTF8Encoding]::new($false))
        $taskBuildDigest = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $taskOutput 'release-build.json')).Hash.ToLowerInvariant()
        [IO.File]::WriteAllText((Join-Path $taskOutput 'release-build.sha256'),
            $taskBuildDigest + '  release-build.json' + [Environment]::NewLine)
        if ($taskReady) {
            # Directory.Move is same-volume and never replaces an existing candidate,
            # including one published by another builder while we were compiling.
            Publish-CandidateDirectory $taskOutput $taskDestination
            Write-Host ('Release build report SHA-256: ' + $taskBuildDigest)
            Write-Host ('Candidate retained at: ' + $taskDestination)
        } else {
            Write-Warning ('Failed build diagnostics retained at: ' + $taskOutput)
        }
    }
}

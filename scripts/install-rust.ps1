# Normal installation only inspects local prerequisites. -VerifyKimi requests
# the existing remote no-tool canary when Kimi is the selected teaching provider.
[CmdletBinding(DefaultParameterSetName='Install')]
param(
    [Parameter(ParameterSetName='Functions')][switch]$FunctionsOnly,
    [Parameter(ParameterSetName='Install')][switch]$VerifyKimi,
    [Parameter(Mandatory,ParameterSetName='Recover')][switch]$RecoverOnly,
    [Parameter(Mandatory,ParameterSetName='Uninstall')][switch]$UninstallProgram,
    [Parameter(ParameterSetName='Recover')][Parameter(Mandatory,ParameterSetName='Bundle')][Parameter(Mandatory,ParameterSetName='Uninstall')][string]$ProjectRoot,
    [Parameter(Mandatory,ParameterSetName='Bundle')][Parameter(Mandatory,ParameterSetName='Uninstall')][string]$BundleDirectory,
    [Parameter(Mandatory,ParameterSetName='Bundle')][Parameter(Mandatory,ParameterSetName='Uninstall')][string]$SourceCheckout,
    [Parameter(Mandatory,ParameterSetName='Bundle')][Parameter(Mandatory,ParameterSetName='Uninstall')][ValidatePattern('^[a-f0-9]{64}$')][string]$CandidateManifestSha256,
    [Parameter(Mandatory,ParameterSetName='Bundle')][Parameter(Mandatory,ParameterSetName='Uninstall')][ValidatePattern('^[a-f0-9]{64}$')][string]$BuildReportSha256,
    [Parameter(ParameterSetName='Bundle')][Parameter(ParameterSetName='Uninstall')][string]$PythonExecutable
)
$ErrorActionPreference = 'Stop'
# The caller can pass another PowerShell edition's module search path. Source
# this engine's built-ins for hashes, JSON and file operations in local scope.
foreach ($taskModule in @('Microsoft.PowerShell.Management','Microsoft.PowerShell.Utility')) {
    $taskModulePath = [IO.Path]::Combine($PSHOME, 'Modules', $taskModule, ($taskModule + '.psd1'))
    Import-Module -Name $taskModulePath -Scope Local -ErrorAction Stop
}

function Invoke-ProjectNativeBuild([string]$NativeTarget) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build-rust.ps1 build --locked --target-dir target --target $NativeTarget -p ai-tutor --features windows-diagnostics --bin ai-tutor --bin ptz-read-probe --bin tutorctl --bin ptz-calibrate-probe --release | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Native Rust build failed.' }
}

function Get-InstallPathAttributes([string]$Path) {
    try { return [IO.File]::GetAttributes($Path) }
    catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return $null }
}

function Get-ProjectPath([string]$Root, [string]$Relative) {
    $taskSeparator = [IO.Path]::DirectorySeparatorChar
    $taskBase = [IO.Path]::GetFullPath($Root).TrimEnd($taskSeparator)
    $taskPath = [IO.Path]::GetFullPath((Join-Path $taskBase $Relative))
    if (-not $taskPath.StartsWith($taskBase + $taskSeparator, [StringComparison]::OrdinalIgnoreCase)) { throw 'Update path leaves the project folder.' }
    if ([IO.Path]::IsPathRooted($Relative) -or $Relative -match '(^|[\\/])\.\.?([\\/]|$)|[:\x00]') { throw 'Expected a project-relative path without traversal.' }
    $taskParent = $taskPath
    while ($taskParent -and $taskParent.Length -ge $taskBase.Length) {
        $attributes = Get-InstallPathAttributes $taskParent
        if ($attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Update paths must not redirect outside the project.' }
        $taskParent = [IO.Path]::GetDirectoryName($taskParent)
    }
    return $taskPath
}

function Get-ProjectInstances([string]$Root, [object[]]$Candidates) {
    $taskExpected = Get-ProjectPath $Root 'bin\ai-tutor.exe'
    if (-not $PSBoundParameters.ContainsKey('Candidates')) { $Candidates = @(Get-Process -Name 'ai-tutor' -ErrorAction SilentlyContinue) }
    $comparison = if ([IO.Path]::DirectorySeparatorChar -eq '\') { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
    foreach ($taskProcess in $Candidates) {
        try { $taskExecutable = $taskProcess.Path } catch { throw 'Cannot verify a running AI Tutor executable. Close this project with Stop AI Tutor.cmd before updating.' }
        if ([string]::IsNullOrWhiteSpace($taskExecutable)) { throw 'Cannot establish ownership of a running AI Tutor process. Close it normally before updating.' }
        if ([string]::Equals([IO.Path]::GetFullPath($taskExecutable), $taskExpected, $comparison)) { $taskProcess }
    }
}

function Get-LocalSpeechProgramFiles {
    # Program assets only. Model weights, environment pointers, policies,
    # reference audio and credentials remain explicit local dependencies.
    foreach ($taskName in @('managed_tts.py','tts_gpu_lease.sh','gpu_admission.py','cuda_link_env.sh','start_qwen_omni.sh','start_cosy_omni.sh','qwen3_tts_12gb.yaml','cosyvoice3_12gb_candidate.yaml')) {
        [PSCustomObject]@{Source=('scripts\speech-lab\'+$taskName);Relative=('bin\local-speech\'+$taskName)}
    }
}

function Get-LocalAsrProgramFiles {
    # The owned recognition service uses these sibling program files only.
    # Its interpreter, model, policy and credentials are not deployment assets.
    foreach ($taskName in @('managed_asr.py','asr_service.py','recognizer.py')) {
        [PSCustomObject]@{Source=('scripts\speech-service\'+$taskName);Relative=('bin\local-asr\'+$taskName)}
    }
}

function Get-FinalAsrProgramFiles {
    # Fixed model/SDK manifests travel with the service; environments, weights
    # and the opt-in policy remain local dependencies.
    foreach ($taskName in @('managed_final_asr.py','qwen_final_engine.py','qwen_final_service.py','qwen-model.json','qwen-sdk.json')) {
        [PSCustomObject]@{Source=('scripts\final-asr\'+$taskName);Relative=('bin\final-asr\'+$taskName)}
    }
    [PSCustomObject]@{Source='scripts\speech-lab\gpu_admission.py';Relative='bin\final-asr\gpu_admission.py'}
}

function Get-LocalMemoryProgramFiles {
    # The opt-in semantic retrieval owner needs both sibling files. Models,
    # environments and policies remain local dependencies, not update assets.
    foreach ($taskName in @('managed_embedding.py','embedding_worker.py')) {
        [PSCustomObject]@{Source=('scripts\local-memory\'+$taskName);Relative=('bin\local-memory\'+$taskName)}
    }
}

function Get-OmniProgramFiles([ValidateSet(0,1,2)][int]$Version=2) {
    if ($Version -eq 0) { return }
    foreach ($taskName in @('server.py','engine.py','contract.py','inference_lifecycle.py','managed_owner.py')) {
        [PSCustomObject]@{Source=('scripts\omni-service\'+$taskName);Relative=('bin\omni-service\'+$taskName)}
    }
    if ($Version -eq 2) {
        foreach ($taskName in @('__init__.py','modeling_qwen2_5_omni_low_VRAM_mode.py','source.json','QWEN_LICENSE')) {
            [PSCustomObject]@{Source=('scripts\omni-service\vendor\'+$taskName);Relative=('bin\omni-service\vendor\'+$taskName)}
        }
    }
}

function Get-TeachingRuntimeFiles {
    # Exact project-relative teaching prompts, reply schema and local operator tools.
    foreach ($relative in [IO.File]::ReadAllLines((Join-Path $PSScriptRoot 'teaching-runtime-files.txt'))) {
        [PSCustomObject]@{Source=$relative;Relative=$relative}
    }
}

function Test-ManagedProgramDestination([string]$Relative) {
    if ($Relative.Contains('..') -or $Relative.Contains(':') -or $Relative.Contains('\')) { return $false }
    if ($Relative -cmatch '^bin/(local-speech|local-asr|final-asr|local-memory|omni-service)/[A-Za-z0-9][A-Za-z0-9_.-]*$') { return $true }
    if ($Relative.StartsWith('bin/omni-service/vendor/', [StringComparison]::Ordinal)) {
        return (@(Get-OmniProgramFiles | ForEach-Object { $_.Relative.Replace('\','/') }) -ccontains $Relative)
    }
    return (@((Get-TeachingRuntimeFiles).Relative) -ccontains $Relative)
}

function Get-ManagedProgramFiles {
    Get-LocalSpeechProgramFiles
    Get-LocalAsrProgramFiles
    Get-FinalAsrProgramFiles
    Get-LocalMemoryProgramFiles
    Get-OmniProgramFiles
    Get-TeachingRuntimeFiles
}

function Assert-InstallListenerOwner($Descriptor, [int]$OwnerPid, [int]$ClientPort) {
    if (($Descriptor.port -isnot [int] -and $Descriptor.port -isnot [long]) -or $Descriptor.port -lt 1 -or $Descriptor.port -gt 65535 -or
        $Descriptor.token -isnot [string] -or $Descriptor.token -cnotmatch '\A[a-zA-Z0-9_-]{1,256}\z') { throw 'Invalid local shutdown endpoint.' }
    $query = @{LocalAddress='127.0.0.1'; LocalPort=$Descriptor.port; State='Listen'; ErrorAction='Stop'}
    if ($ClientPort) {
        $query.State = 'Established'
        $query.RemoteAddress = '127.0.0.1'
        $query.RemotePort = $ClientPort
    }
    $sockets = @(Get-NetTCPConnection @query)
    if ($sockets.Count -ne 1 -or $sockets[0].LocalAddress -ne '127.0.0.1' -or $sockets[0].OwningProcess -ne $OwnerPid) {
        throw 'The shutdown endpoint does not belong to the installed service. Update cancelled.'
    }
}

function Get-InstallStopBudget([DateTime]$Deadline) {
    $remaining = [int][Math]::Floor(($Deadline - [DateTime]::UtcNow).TotalMilliseconds)
    if ($remaining -le 0) { throw 'The installed service did not stop within its normal shutdown deadline.' }
    return $remaining
}

function Send-InstallShutdown($Descriptor, [int]$OwnerPid, [DateTime]$Deadline) {
    Assert-InstallListenerOwner $Descriptor $OwnerPid
    $client = [Net.Sockets.TcpClient]::new()
    try {
        $connected = $client.ConnectAsync([Net.IPAddress]::Loopback, [int]$Descriptor.port)
        if (-not $connected.Wait([Math]::Min(5000, (Get-InstallStopBudget $Deadline)))) { throw 'Local shutdown connection timed out.' }
        # The exact established server socket must still belong to this process.
        # A new listener reusing a port never receives a token or a shutdown.
        Assert-InstallListenerOwner $Descriptor $OwnerPid $client.Client.LocalEndPoint.Port
        $stream = $client.GetStream()
        $request = "POST /api/shutdown HTTP/1.1`r`nHost: 127.0.0.1:$($Descriptor.port)`r`nCookie: ai_tutor_local=$($Descriptor.token)`r`nContent-Type: application/json`r`nContent-Length: 2`r`nConnection: close`r`n`r`n{}"
        $bytes = [Text.Encoding]::ASCII.GetBytes($request)
        $stream.WriteTimeout = [Math]::Min(5000, (Get-InstallStopBudget $Deadline))
        $stream.Write($bytes, 0, $bytes.Length)
        $line = [Text.StringBuilder]::new()
        while ($line.Length -lt 256) {
            $stream.ReadTimeout = [Math]::Min(5000, (Get-InstallStopBudget $Deadline))
            $value = $stream.ReadByte()
            if ($value -eq 10) { break }
            if ($value -lt 0) { throw 'The installed service closed without a shutdown response.' }
            [void]$line.Append([char]$value)
        }
        if ($line.ToString() -cnotmatch '^HTTP/1[.][01] 2[0-9]{2}(?: |\r)') { throw 'The installed service rejected normal shutdown.' }
    } finally { $client.Dispose() }
}

function Stop-ProjectInstances([string]$Root) {
    $running = @(Get-ProjectInstances $Root)
    if (-not $running.Count) { return }
    try {
        $path = Get-ProjectPath $Root 'runtime/server.json'
        if (-not [IO.File]::Exists($path)) { throw 'This project is running without its local descriptor. Stop it normally before updating.' }
        try { $descriptor = [IO.File]::ReadAllText($path) | ConvertFrom-Json }
        catch { throw 'The local service descriptor is invalid. Stop this project normally before updating.' }
        if ($running.Count -ne 1 -or ($descriptor.pid -isnot [int] -and $descriptor.pid -isnot [long]) -or $running[0].Id -ne $descriptor.pid) {
            throw 'The local descriptor does not identify this project instance. Update cancelled.'
        }
        $owner = $running[0]
        if ($owner -is [Diagnostics.Process]) {
            # Holding an OS process handle also pins the Windows process object/ID.
            [void]$owner.Handle
            if ($owner.HasExited) { throw 'The observed owner exited. Retry the update.' }
        }
        Write-Host 'Build complete. Asking this project to stop normally before updating...'
        $deadline = [DateTime]::UtcNow.AddSeconds(50)
        Send-InstallShutdown $descriptor $owner.Id $deadline
        if (-not $owner.WaitForExit((Get-InstallStopBudget $deadline))) { throw 'The service is still releasing resources. Update cancelled.' }
        if (@(Get-ProjectInstances $Root).Count) { throw 'This project started again during the update. Close it normally and retry.' }
    } finally {
        foreach ($process in $running) { if ($process -is [Diagnostics.Process]) { $process.Dispose() } }
    }
}

function Get-PlainUiFiles([string]$Directory) {
    $folder = Get-Item -LiteralPath $Directory -Force
    if (-not $folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'UI directories must be ordinary project directories.' }
    foreach ($entry in $folder.EnumerateFileSystemInfos()) {
        if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'UI trees must not contain redirected files or directories.' }
        if ($entry.Attributes -band [IO.FileAttributes]::Directory) { Get-PlainUiFiles $entry.FullName } else { $entry }
    }
}

function Get-InstallUiInventory([string]$Directory, [string]$ExpectedHash) {
    $files = @(Get-PlainUiFiles $Directory)
    $manifestPath = Join-Path $Directory 'build-manifest.json'
    $stream = [IO.File]::OpenRead($manifestPath)
    try {
        $manifestHash = (Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash
        if ($ExpectedHash -and $manifestHash -ne $ExpectedHash) { throw 'The UI manifest checksum differs from the pinned candidate.' }
        $stream.Position = 0
        # Preserve duplicate keys (ConvertFrom-Json can collapse them in Windows PowerShell).
        Add-Type -AssemblyName System.Runtime.Serialization
        $reader = [Runtime.Serialization.Json.JsonReaderWriterFactory]::CreateJsonReader($stream, [Xml.XmlDictionaryReaderQuotas]::Max)
        try { $document = New-Object Xml.XmlDocument; $document.Load($reader) } finally { $reader.Close() }
    } finally { $stream.Dispose() }
    $version = $document.DocumentElement.SelectNodes('schema_version')
    $inventory = $document.DocumentElement.SelectNodes('files')
    if ($version.Count -ne 1 -or $version[0].GetAttribute('type') -cne 'number' -or $version[0].InnerText -cnotin @('1','2') -or
        $inventory.Count -ne 1 -or $inventory[0].GetAttribute('type') -cne 'object') { throw 'Expected a supported UI build manifest.' }
    if ($version[0].InnerText -ceq '2') {
        $mode = $document.DocumentElement.SelectNodes('build_mode')
        $git = $document.DocumentElement.SelectNodes('git')
        if ($mode.Count -ne 1 -or $mode[0].GetAttribute('type') -cne 'string' -or
            $mode[0].InnerText -cnotin @('release','development') -or $git.Count -ne 1) { throw 'Invalid version 2 UI build metadata.' }
        # A source distribution can produce a development build without a Git checkout.
        if ($git[0].GetAttribute('type') -cne 'object' -and
            ($mode[0].InnerText -cne 'development' -or $git[0].GetAttribute('type') -cne 'null')) { throw 'Invalid UI build Git recording.' }
        foreach ($name in @('source_inputs','tools')) {
            $field = $document.DocumentElement.SelectNodes($name)
            if ($field.Count -ne 1 -or $field[0].GetAttribute('type') -cne 'object') { throw 'Missing version 2 UI source or tool metadata.' }
        }
    }
    $expected = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    foreach ($node in $inventory[0].ChildNodes) {
        $name = if ($node.HasAttribute('item')) { $node.GetAttribute('item') } else { $node.LocalName }
        if ($node.GetAttribute('type') -cne 'string' -or $node.InnerText -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid UI asset digest.' }
        $expected.Add($name, $node.InnerText)
    }
    if (-not $expected.ContainsKey('index.html')) { throw 'UI manifest has no index.html.' }
    $expected.Add('build-manifest.json', $manifestHash)
    if ($files.Count -ne $expected.Count) { throw 'The UI file set differs from its build manifest.' }
    # Only names observed while walking plain files are used to construct paths.
    foreach ($file in $files) {
        $name = $file.FullName.Substring($Directory.Length + 1).Replace('\','/')
        if (-not $expected.ContainsKey($name)) { throw 'Unexpected file in the UI build directory.' }
        [PSCustomObject]@{ Source=$file.FullName; Relative=$name; Hash=$expected[$name] }
    }
}

function Copy-InstallFile([string]$Source, [string]$Destination, [string]$Hash) {
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Destination)) | Out-Null
    [IO.File]::Copy($Source, $Destination)
    if (-not $Hash) { $Hash = (Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash }
    if ((Get-FileHash -LiteralPath $Destination -Algorithm SHA256).Hash -ne $Hash) { throw 'Staged update checksum differs. The installed program was not changed.' }
}

function Move-InstallPath([string]$Source, [string]$Destination, [bool]$UiTree) {
    if ($UiTree) { [IO.Directory]::Move($Source, $Destination) } else { [IO.File]::Move($Source, $Destination) }
}

function Get-InstallDestination([string]$Relative, [bool]$UiTree) {
    $name = $Relative.Replace('\','/')
    # Existing plans can name individual generated UI files or one complete UI tree.
    if ($name -cnotmatch '^[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*$' -or
        $name -match '(^|/)\.{1,2}(/|$)|[.](?:/|$)|(^|/)(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:[./]|$)') {
        throw 'Invalid program destination.'
    }
    if ($UiTree) {
        if ($name -cne 'frontend/dist') { throw 'Directory replacement is restricted to frontend/dist.' }
    } elseif ($name -cnotin @('bin/ai-tutor.exe','bin/ptz-read-probe.exe','bin/tutorctl.exe','bin/ptz-calibrate-probe.exe') -and
              -not $name.StartsWith('frontend/dist/', [StringComparison]::Ordinal) -and
              -not (Test-ManagedProgramDestination $name)) {
        throw 'Destination is outside the managed program, generated UI and teaching runtime.'
    }
    return $name
}

function Get-InstallFingerprint([string]$Path, [bool]$UiTree) {
    $attributes = Get-InstallPathAttributes $Path
    if ($null -eq $attributes) { return $null }
    if ([bool]($attributes -band [IO.FileAttributes]::Directory) -ne $UiTree -or ($attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected installed file type.'
    }
    if (-not $UiTree) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }
    # Old releases may have no manifest and retired assets. Include directories,
    # empty files, exact ordinal names and contents without following links.
    $parts = [Collections.Generic.List[string]]::new()
    $pending = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    $pending.Push([IO.DirectoryInfo]::new($Path))
    while ($pending.Count) {
        foreach ($child in $pending.Pop().EnumerateFileSystemInfos()) {
            if ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'A program tree contains a redirected path.' }
            $name = $child.FullName.Substring($Path.Length + 1).Replace('\','/')
            if ($child.Attributes -band [IO.FileAttributes]::Directory) {
                $parts.Add('D' + $name)
                $pending.Push($child)
            } else {
                $parts.Add('F' + $name + [char]0 + (Get-FileHash -LiteralPath $child.FullName -Algorithm SHA256).Hash)
            }
        }
    }
    $parts.Sort([StringComparer]::Ordinal)
    $bytes = [Text.Encoding]::UTF8.GetBytes([string]::Join([char]0, $parts.ToArray()))
    $digest = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($digest.ComputeHash($bytes)).Replace('-','').ToLowerInvariant() }
    finally { $digest.Dispose() }
}

function Get-InstallTransaction([string]$Root) {
    $directory = Get-ProjectPath $Root 'runtime/program-install-journals'
    if (-not [IO.Directory]::Exists($directory)) { return }
    $entries = @((Get-Item -LiteralPath $directory -Force).EnumerateFileSystemInfos())
    if (-not $entries.Count) { return }
    if ($entries.Count -ne 1 -or $entries[0] -isnot [IO.DirectoryInfo] -or
        ($entries[0].Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $entries[0].Name -cnotmatch '^v1-([0-9]{8}-[0-9]{6}-[0-9a-f]{32})[.](staging|replacing|committed|rolled_back)$') {
        throw 'Unrecognized installation journal. Preserve the journal and backups before retrying.'
    }
    $id = $Matches[1]
    return [PSCustomObject]@{ Root=$Root; Id=$id; Phase=$Matches[2]; Journal=$entries[0].FullName;
        Stage=(Get-ProjectPath $Root ('runtime/program-updates/'+$id)); Backup=(Get-ProjectPath $Root ('runtime/program-backups/'+$id)) }
}

function Set-InstallPhase($Transaction, [string]$Phase) {
    # Same-volume directory rename is the single decision point. Cleanup cannot
    # erase the commit/rollback decision while any staged files are being removed.
    $next = [IO.Path]::ChangeExtension($Transaction.Journal, $Phase)
    [IO.Directory]::Move($Transaction.Journal, $next)
    $Transaction.Journal = $next
    $Transaction.Phase = $Phase
}

function Clear-InstallTransaction($Transaction) {
    if ([IO.Directory]::Exists($Transaction.Stage)) {
        Get-PlainUiFiles $Transaction.Stage | Out-Null
        [IO.Directory]::Delete($Transaction.Stage, $true)
    }
    Get-PlainUiFiles $Transaction.Journal | Out-Null
    [IO.Directory]::Delete($Transaction.Journal, $true)
}

function Open-InstallServiceLease([string]$Root) {
    # Rust opens this same permanent file with read/write access and File::try_lock.
    # A live owner or concurrent launcher must not overlap replace or recovery.
    $path = Get-ProjectPath $Root 'runtime/server.lock'
    return [IO.File]::Open($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
}

function Get-InstallParentNames([string]$Name) {
    while ($Name.Contains('/')) {
        $Name = $Name.Substring(0, $Name.LastIndexOf('/'))
        $Name
    }
}

function Write-InstallPlan($Transaction, [object[]]$Entries) {
    $items = foreach ($entry in $Entries) {
        $old = Get-InstallFingerprint $entry.Destination $entry.UiTree
        if ($entry.ExpectedOld -and $old -cne $entry.ExpectedOld) {
            $errorState = [IO.IOException]::new('Installed bytes changed before program removal.')
            $errorState.Data['install_phase'] = 'preflight'
            throw $errorState
        }
        [ordered]@{ relative=$entry.Relative; ui_tree=$entry.UiTree; remove=$entry.Remove;
            old=$old; new=(Get-InstallFingerprint $entry.Staged $entry.UiTree) }
    }
    $missing = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($entry in $Entries) {
        if ($entry.Remove) { continue }
        foreach ($parent in (Get-InstallParentNames $entry.Relative)) {
            if ($null -eq (Get-InstallPathAttributes (Get-ProjectPath $Transaction.Root $parent))) { [void]$missing.Add($parent) }
        }
    }
    $plan = [ordered]@{ schema_version=1; transaction_id=$Transaction.Id; entries=@($items); missing_parents=@($missing) }
    $bytes = [Text.Encoding]::UTF8.GetBytes(($plan | ConvertTo-Json -Compress -Depth 4))
    $file = [IO.File]::Open((Join-Path $Transaction.Journal 'plan.json'), [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $file.Write($bytes, 0, $bytes.Length); $file.Flush($true) }
    finally { $file.Dispose() }
}

function Restore-InstallTransaction([string]$Root, $Transaction) {
    $path = Get-ProjectPath $Transaction.Journal 'plan.json'
    $plan = [IO.File]::ReadAllText($path) | ConvertFrom-Json
    if ($plan.schema_version -is [string] -or $plan.schema_version -ne 1 -or $plan.transaction_id -cne $Transaction.Id -or
        $plan.entries -isnot [Array] -or -not $plan.entries.Count) { throw 'Invalid installation recovery plan.' }
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $restore = @()
    $parents = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    # Validate all names, original hashes and rename states before moving anything.
    foreach ($entry in $plan.entries) {
        if ($entry.remove -isnot [bool] -or $entry.ui_tree -isnot [bool] -or
            ($entry.remove -and ($entry.ui_tree -or $null -ne $entry.new)) -or
            (-not $entry.remove -and ($entry.new -isnot [string] -or $entry.new -cnotmatch '^[0-9a-f]{64}$')) -or
            -not $entry.PSObject.Properties['old'] -or ($null -ne $entry.old -and $entry.old -cnotmatch '^[0-9a-f]{64}$')) {
            throw 'Invalid installation recovery fingerprint.'
        }
        $name = Get-InstallDestination $entry.relative $entry.ui_tree
        if (-not $seen.Add($name)) { throw 'Duplicate recovery destination.' }
        foreach ($parent in (Get-InstallParentNames $name)) { [void]$parents.Add($parent) }
        $destination = Get-ProjectPath $Root $name
        $staged = Get-ProjectPath $Transaction.Stage $name
        $previous = Get-ProjectPath $Transaction.Backup $name
        $liveHash = Get-InstallFingerprint $destination $entry.ui_tree
        $stageHash = Get-InstallFingerprint $staged $entry.ui_tree
        $backupHash = Get-InstallFingerprint $previous $entry.ui_tree
        if (($stageHash -and $stageHash -cne $entry.new) -or ($backupHash -and $backupHash -cne $entry.old)) {
            throw 'A staged or backup file changed. Recovery evidence has been retained.'
        }
        # An existing original was moved to backup before the new file moved in.
        # Restoring uses the reverse two renames. An interrupt anywhere in either
        # direction is distinguishable even when old and new have the same hash.
        $moveNew = $false
        if ($entry.remove) {
            if ($stageHash -or ($backupHash -and $liveHash) -or (-not $backupHash -and $liveHash -cne $entry.old)) {
                throw 'A retired program no longer matches its recorded installed or backup state.'
            }
        } elseif ($entry.old -and -not $backupHash) {
            if ($liveHash -cne $entry.old -or -not $stageHash) { throw 'The original installed program cannot be identified.' }
        } elseif ($liveHash) {
            if ($stageHash -or $liveHash -cne $entry.new) { throw 'Installed program bytes have changed since the interruption.' }
            $moveNew = $true
        } elseif (-not $stageHash) {
            throw 'Both staged and installed copies are absent.'
        }
        $restore += [PSCustomObject]@{ Destination=$destination; Staged=$staged; Previous=$previous; UiTree=$entry.ui_tree;
            MoveNew=$moveNew; MoveOld=[bool]$backupHash }
    }
    if ($seen.Contains('frontend/dist') -and @($seen | Where-Object { $_.StartsWith('frontend/dist/') }).Count) { throw 'Overlapping recovery destinations.' }
    $missing = @($plan.missing_parents | Where-Object { $null -ne $_ })
    foreach ($parent in $missing) {
        if ($parent -isnot [string] -or -not $parents.Contains($parent)) { throw 'Unexpected parent directory in the recovery plan.' }
    }
    $changed = $false
    for ($i=$restore.Count-1; $i -ge 0; $i--) {
        $entry = $restore[$i]
        if ($entry.MoveNew) { Move-InstallPath $entry.Destination $entry.Staged $entry.UiTree; $changed=$true }
        if ($entry.MoveOld) { Move-InstallPath $entry.Previous $entry.Destination $entry.UiTree; $changed=$true }
    }
    # Directory existence changes how the product locates its Omni bundle.
    # Restore parents absent before this transaction, deepest first, only if empty.
    foreach ($parent in @($missing | Sort-Object { $_.Length } -Descending)) {
        $path = Get-ProjectPath $Root $parent
        if ([IO.Directory]::Exists($path)) {
            try { [IO.Directory]::Delete($path, $false) }
            catch [IO.IOException] {
                # An independent file can arrive after the installer created
                # this parent. Keep it in place; an empty, undeletable directory
                # still indicates a real cleanup failure.
                $path = Get-ProjectPath $Root $parent
                if ([IO.Directory]::Exists($path) -and [IO.Directory]::GetFileSystemEntries($path).Length -eq 0) { throw }
            }
        }
    }
    Set-InstallPhase $Transaction 'rolled_back'
    return $changed
}

function Repair-ProjectInstall([string]$Root, $Recovery) {
    $transaction = Get-InstallTransaction $Root
    if (-not $transaction) { return }
    $Recovery.transaction_id = $transaction.Id
    $Recovery.status = 'blocked'
    $serviceLease = $null
    try {
        if ($transaction.Phase -eq 'replacing') {
            if (@(Get-ProjectInstances $Root).Count) { throw 'Close the running project normally before recovering its program files.' }
            $serviceLease = Open-InstallServiceLease $Root
            Restore-InstallTransaction $Root $transaction | Out-Null
        }
        $outcome = if ($transaction.Phase -eq 'staging') { 'staging_discarded' } else { $transaction.Phase }
        Clear-InstallTransaction $transaction
        $Recovery.status = $outcome
    } catch { $_.Exception.Data['backup'] = $transaction.Backup; throw }
    finally { if ($serviceLease) { $serviceLease.Dispose() } }
}

function Publish-ProjectFiles([string]$Root, [object[]]$Files, [scriptblock]$BeforeReplace, [string]$SourceRoot=$Root, [ValidateSet(0,1,2)][int]$OmniBundleVersion=2, [switch]$Uninstall) {
    if (-not $Files -or $Files.Count -eq 0) { throw 'No update files were provided.' }
    if (Get-InstallTransaction $Root) { throw 'An unfinished install needs recovery before publishing another build.' }
    $id = [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N')
    $stage = Get-ProjectPath $Root ('runtime/program-updates/'+$id)
    $backup = Get-ProjectPath $Root ('runtime/program-backups/'+$id)
    $journal = Get-ProjectPath $Root ('runtime/program-install-journals/v1-'+$id+'.staging')
    $transaction = [PSCustomObject]@{Root=$Root; Id=$id; Phase='staging'; Journal=$journal; Stage=$stage; Backup=$backup}
    $taskEntries = @()
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($file in $Files) {
        $uiTree = $null -ne $file.PSObject.Properties['UiTree'] -and $file.UiTree -eq $true
        $name = Get-InstallDestination $file.Relative $uiTree
        if (-not $seen.Add($name)) { throw 'Duplicate update destination.' }
        $remove = $file.Remove -eq $true
        $source = $null
        $destination = Get-ProjectPath $Root $name
        $uiFiles = @()
        if ($Uninstall) {
            if (-not $remove -or $uiTree -or $file.Hash -cnotmatch '^[0-9a-f]{64}$') {
                throw 'Program removal requires an individual pinned file.'
            }
        } elseif ($remove) {
            if ($uiTree -or (@(Get-ManagedProgramFiles | ForEach-Object { $_.Relative.Replace('\','/') }) -cnotcontains $name)) {
                throw 'Only separately managed programs retired by a frozen bundle may be moved to backup.'
            }
        } else { $source = Get-ProjectPath $SourceRoot $file.Source }
        if ($uiTree) {
            $uiFiles = @(Get-InstallUiInventory $source $file.Hash)
            if (Test-Path -LiteralPath $destination) { Get-PlainUiFiles $destination | Out-Null }
        } elseif (-not $remove -and -not (Test-Path -LiteralPath $source -PathType Leaf)) { throw 'A built update file is missing.' }
        $taskEntries += [PSCustomObject]@{ Source=$source; Relative=$name; Destination=$destination; Staged=(Get-ProjectPath $stage $name);
            Previous=(Get-ProjectPath $backup $name); UiTree=$uiTree; UiFiles=$uiFiles; Hash=$file.Hash; Remove=$remove;
            ExpectedOld=$(if ($Uninstall) { $file.Hash }) }
    }
    if ($seen.Contains('frontend/dist') -and @($seen | Where-Object { $_.StartsWith('frontend/dist/') }).Count) { throw 'An individual file overlaps the UI directory replacement.' }
    $omni = @($taskEntries | Where-Object { -not $_.Remove -and $_.Relative.StartsWith('bin/omni-service/') } | ForEach-Object { $_.Relative })
    $expectedOmni = @(Get-OmniProgramFiles -Version $OmniBundleVersion)
    if ($omni.Count -and ($omni.Count -ne $expectedOmni.Count -or @($expectedOmni | Where-Object { $omni -cnotcontains $_.Relative.Replace('\','/') }).Count)) {
        throw 'The managed Omni service must be published as a complete bundle.'
    }

    [IO.Directory]::CreateDirectory($journal) | Out-Null
    $serviceLease = $null
    try {
        foreach ($entry in $taskEntries) {
            if ($entry.Remove) { continue }
            if ($entry.UiTree) {
                foreach ($asset in $entry.UiFiles) { Copy-InstallFile $asset.Source (Get-ProjectPath $entry.Staged $asset.Relative) $asset.Hash }
            } else { Copy-InstallFile $entry.Source $entry.Staged $entry.Hash }
        }
        try {
            if ($BeforeReplace) { & $BeforeReplace }
            $serviceLease = Open-InstallServiceLease $Root
        } catch { $_.Exception.Data['install_phase'] = 'normal_stop'; throw }
        Write-InstallPlan $transaction $taskEntries
        Set-InstallPhase $transaction 'replacing'
        foreach ($entry in $taskEntries) {
            if (-not $entry.Remove) { [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($entry.Destination)) | Out-Null }
            if (Test-Path -LiteralPath $entry.Destination) {
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($entry.Previous)) | Out-Null
                Move-InstallPath $entry.Destination $entry.Previous $entry.UiTree
            }
            if (-not $entry.Remove) { Move-InstallPath $entry.Staged $entry.Destination $entry.UiTree }
        }
        if ($Uninstall) {
            foreach ($entry in $taskEntries) {
                if ((Get-InstallFingerprint $entry.Previous $false) -cne $entry.ExpectedOld -or
                    $null -ne (Get-InstallPathAttributes $entry.Destination)) {
                    throw 'Removed program backup differs from the pinned candidate.'
                }
            }
        }
        Set-InstallPhase $transaction 'committed'
    } catch {
        if ($transaction.Phase -eq 'staging') {
            Clear-InstallTransaction $transaction
            throw
        }
        $failure = [IO.IOException]::new('Could not replace the program files.', $_.Exception)
        $failure.Data['install_phase'] = 'replace'
        try {
            $restored = Restore-InstallTransaction $Root $transaction
            if ($restored -or $Uninstall) { $failure.Data['install_status'] = 'rolled_back' }
            Clear-InstallTransaction $transaction
        } catch {
            $failure = [IO.IOException]::new(('Recovery required: ' + $_.Exception.Message), $failure)
            $failure.Data['install_status']='rollback_incomplete'; $failure.Data['install_phase']='replace'; $failure.Data['backup']=$backup
        }
        throw $failure
    } finally { if ($serviceLease) { $serviceLease.Dispose() } }
    # The committed decision is already durable. Cleanup may resume on the next invocation.
    try { Clear-InstallTransaction $transaction }
    catch { Write-Warning 'The update committed; remaining transaction files will be cleaned on the next installation or recovery.' }
    if ([IO.Directory]::Exists($backup)) { return $backup }
}

function Read-InstallProviderPolicy([string]$Root) {
    $selection = [PSCustomObject]@{ provider='invalid'; source='policy_file'; thinking=$null; error='foreground_policy_invalid' }
    $path = Join-Path $Root 'runtime\teaching-provider-policy.json'
    try {
        $share = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
        $file = [IO.File]::Open($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    } catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] {
        return [PSCustomObject]@{ provider='kimi'; source='default_missing'; thinking=$null; error=$null }
    } catch {
        $selection.error = 'foreground_policy_read_failed'
        return $selection
    }
    try {
        $reader = [IO.BinaryReader]::new($file)
        $bytes = $reader.ReadBytes(2049)
    } catch {
        $selection.error = 'foreground_policy_read_failed'
        return $selection
    } finally { $file.Dispose() }
    if ($bytes.Length -gt 2048) {
        $selection.error = 'foreground_policy_too_large'
        return $selection
    }
    try { $json = [Text.UTF8Encoding]::new($false, $true).GetString($bytes) } catch { return $selection }

    # Windows PowerShell 5.1's ConvertFrom-Json can collapse duplicate keys and
    # coerce types. Match the small set of tokens that can actually select a
    # Rust Policy, retaining key order, duplicates, JSON types and string case.
    # Valid identifiers may contain JSON Unicode escapes for their ASCII letters.
    $ws = '[ \t\r\n]*'
    $word = '"(?:[A-Za-z0-9_]|\\u[0-9a-fA-F]{4})*"'
    $value = "(?<value>$word|0|[1-9][0-9]*|null)"
    $pair = "(?<key>$word)$ws" + ':' + "$ws$value"
    $object = [regex]::Match($json, "\A$ws\{$ws$pair(?:$ws,$ws$pair){1,2}$ws\}$ws\z")
    $keys = @('protocol_version','provider','thinking')
    if ($object.Success) {
        $values = $object.Groups['value'].Captures
        $keys = foreach ($key in $object.Groups['key'].Captures) {
            [regex]::Unescape($key.Value.Substring(1, $key.Length - 2))
        }
    } else {
        # serde_json's derived struct visitor also accepts positional fields.
        $sequence = [regex]::Match($json, "\A$ws\[$ws$value(?:$ws,$ws$value){1,2}$ws\]$ws\z")
        if (-not $sequence.Success) { return $selection }
        $values = $sequence.Groups['value'].Captures
    }
    $fields = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    for ($index = 0; $index -lt $values.Count; $index++) {
        $key = $keys[$index]
        if (@('protocol_version','provider','thinking') -cnotcontains $key -or $fields.ContainsKey($key)) { return $selection }
        $fields.Add($key, [regex]::Unescape($values[$index].Value))
    }
    if (-not $fields.ContainsKey('protocol_version') -or -not $fields.ContainsKey('provider')) { return $selection }
    if ($fields['protocol_version'] -cne '1') { return $selection }
    $provider = $fields['provider']
    $thinking = if ($fields.ContainsKey('thinking')) { $fields['thinking'] } else { $null }
    if ($provider -ceq '"deepseek_flash"' -and @('"non_thinking"','"thinking_low"') -ccontains $thinking) {
        $selection.thinking = $thinking.Substring(1, $thinking.Length - 2)
    } elseif (@('"kimi"','"qwen_omni"') -cnotcontains $provider -or ($null -ne $thinking -and $thinking -cne 'null')) {
        return $selection
    }
    $selection.provider = $provider.Substring(1, $provider.Length - 2)
    $selection.error = $null
    return $selection
}

function Get-InstallFileMetadata([string]$Path) {
    try {
        if (([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::Directory) -ne 0) {
            return [PSCustomObject]@{ status='not_a_file'; length=$null }
        }
        return [PSCustomObject]@{ status='present'; length=([IO.FileInfo]::new($Path)).Length }
    } catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] {
        return [PSCustomObject]@{ status='missing'; length=$null }
    } catch {
        return [PSCustomObject]@{ status='unreadable'; length=$null }
    }
}

function Get-InstallProviderVerification($Selection, [string]$Root, [switch]$VerifyKimi, [ValidateSet(0,1,2)][int]$OmniBundleVersion=2) {
    # Installer receipt only. Keep local filesystem facts distinct from the
    # workstation's DPAPI preflight, model warmup and authenticated inference.
    $check = [PSCustomObject]@{ status='pending'; reason=$null; completed=@(); pending=@(); unavailable_files=@(); verifier_exit_code=$null }
    switch -CaseSensitive ($Selection.provider) {
        'kimi' {
            $check.pending = @('kimi_remote_no_tool_canary')
            $check.reason = 'explicit_kimi_verification_available'
            if ($VerifyKimi) {
                try {
                    $exe = Get-ProjectPath $Root 'bin\ai-tutor.exe'
                    $process = Start-Process -FilePath $exe -ArgumentList @('--verify-kimi','--root',('"' + $Root.TrimEnd('\') + '"')) -WindowStyle Hidden -Wait -PassThru
                    try { $check.verifier_exit_code = $process.ExitCode } finally { $process.Dispose() }
                    if ($check.verifier_exit_code -eq 0) {
                        $check.status = 'verified'
                        $check.reason = 'kimi_verifier_succeeded'
                        $check.completed = $check.pending
                        $check.pending = @()
                    } else {
                        $check.status = 'failed'
                        $check.reason = 'kimi_verifier_failed'
                    }
                } catch {
                    $check.status = 'failed'
                    $check.reason = 'kimi_verifier_process_error'
                }
            }
        }
        'deepseek_flash' {
            $check.pending = @('deepseek_dpapi_preflight','deepseek_remote_inference')
            if ([string]::IsNullOrEmpty($env:LOCALAPPDATA)) {
                $check.status = 'blocked'
                $check.reason = 'credential_directory_unavailable'
            } else {
                $credential = Get-InstallFileMetadata (Join-Path $env:LOCALAPPDATA 'AI Tutor\secrets\deepseek.dpapi')
                if ($credential.status -ne 'present') {
                    $check.status = 'blocked'
                    $check.reason = 'credential_' + $credential.status
                } elseif ($credential.length -eq 0 -or $credential.length -gt 16384) {
                    $check.status = 'blocked'
                    $check.reason = 'credential_file_size_invalid'
                } else {
                    $check.completed = @('credential_file_present')
                    $check.reason = 'credential_file_only'
                }
            }
        }
        'qwen_omni' {
            $check.pending = @('omni_model_health_and_warmup','omni_local_inference')
            $omniFiles = @('runtime/omni-runtime/Scripts/python.exe','models/qwen-omni/download-manifest.json')
            $version = if ($OmniBundleVersion -eq 1) { 1 } else { 2 }
            $omniFiles += @(Get-OmniProgramFiles -Version $version | ForEach-Object { $_.Relative.Replace('\','/') })
            foreach ($relative in $omniFiles) {
                if ((Get-InstallFileMetadata (Join-Path $Root $relative)).status -ne 'present') { $check.unavailable_files += $relative }
            }
            if ($check.unavailable_files.Count) {
                $check.status = 'blocked'
                $check.reason = 'omni_prerequisite_files_unavailable'
            } else {
                $check.completed = @('omni_prerequisite_files_present')
                $check.reason = 'omni_prerequisite_files_only'
            }
        }
        default {
            $check.status = 'blocked'
            $check.reason = $Selection.error
            $check.pending = @('valid_teaching_provider_policy')
        }
    }
    return $check
}

function New-InstallReceipt([bool]$VerifyKimi) {
    return [PSCustomObject]@{
        install_result_version = 1
        installation = [PSCustomObject]@{ status='not_published'; phase='lock'; backup=$null; detail=$null }
        recovery = [PSCustomObject]@{ schema_version=1; status='none'; transaction_id=$null }
        selected_provider = $null
        policy_source = $null
        thinking = $null
        verify_kimi_requested = [bool]$VerifyKimi
        verification = [PSCustomObject]@{ status='not_run'; reason='program_not_published'; completed=@(); pending=@(); unavailable_files=@(); verifier_exit_code=$null }
        exit_code = 1
    }
}

function ConvertTo-InstallReceiptJson($Receipt, [int]$Depth = 5) {
    # Windows PowerShell 5.1 does not support ConvertTo-Json -EscapeHandling.
    # Escape UTF-16 code units, including both halves of a supplementary
    # character, so the final line survives the caller's OEM or UTF-8 pipe.
    $json = ConvertTo-Json -InputObject $Receipt -Depth $Depth -Compress
    return [Regex]::Replace($json, '[^\x00-\x7f]', {
        param($unit)
        '\u{0:x4}' -f [int][char]$unit.Value
    })
}

function Invoke-ProjectInstall([string]$Root, [object[]]$Files, [switch]$VerifyKimi, [switch]$RecoverOnly, [string]$SourceRoot=$Root, [ValidateSet(0,1,2)][int]$OmniBundleVersion=2) {
    $result = New-InstallReceipt ([bool]$VerifyKimi)
    $lock = $null
    try {
        $Root = [IO.Path]::GetFullPath($Root)
        # Hold one lease across build, replacement and verification. Leaving the
        # empty lock file in place avoids an unlink/reacquire race between installs.
        $lockPath = Get-ProjectPath $Root 'runtime\program-install.lock'
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($lockPath)) | Out-Null
        $lock = [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        $result.installation.phase = 'recovery'
        try { Repair-ProjectInstall $Root $result.recovery }
        catch { $result.recovery.status = 'blocked'; throw }
        if ($RecoverOnly) {
            $result.installation.status = 'recovered'
            $result.installation.phase = 'complete'
            $result.verification.reason = 'recovery_only'
            $result.exit_code = 0
            return $result
        }
        if (-not $PSBoundParameters.ContainsKey('Files')) {
            $result.installation.phase = 'build'
            $Files = @(Get-BuiltProjectFiles $Root)
        }
        $result.installation.phase = 'staging'
        $result.installation.backup = Publish-ProjectFiles $Root $Files -SourceRoot $SourceRoot -OmniBundleVersion $OmniBundleVersion -BeforeReplace { Stop-ProjectInstances $Root }
        $result.installation.status = 'published'
        $result.installation.phase = 'complete'
        $selection = Read-InstallProviderPolicy $Root
        $result.selected_provider = $selection.provider
        $result.policy_source = $selection.source
        $result.thinking = $selection.thinking
        $result.verification = Get-InstallProviderVerification $selection $Root -VerifyKimi:$VerifyKimi -OmniBundleVersion $OmniBundleVersion
        $result.exit_code = if ($result.verification.status -in @('failed','blocked')) { 2 } else { 0 }
    } catch {
        if ($result.installation.status -eq 'published') {
            $result.verification.status = 'failed'
            $result.verification.reason = 'provider_check_failed'
            $result.exit_code = 2
        } else {
            $failure = $_.Exception
            $result.installation.detail = $failure.Message
            if ($failure.Data['install_status']) { $result.installation.status = $failure.Data['install_status'] }
            if ($failure.Data['install_phase']) { $result.installation.phase = $failure.Data['install_phase'] }
            if ($failure.Data['backup']) { $result.installation.backup = $failure.Data['backup'] }
        }
    } finally {
        if ($null -ne $lock) { $lock.Dispose() }
    }
    return $result
}

function Get-BuiltProjectFiles([string]$taskRoot) {
    Push-Location -LiteralPath $taskRoot
    try {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Please install official Rust and Windows C++ Build Tools first.' }
        # Read-only ownership check now; keep the running service available during compilation.
        $taskExisting = @(Get-ProjectInstances $taskRoot)
        if ($taskExisting.Count) { Write-Host 'This project is running. It will be stopped normally after the build succeeds.' }
        function Get-VerifiedFile([string]$Url,[string]$Path,[string]$Sha) {
            if ((Test-Path -LiteralPath $Path) -and (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLower() -eq $Sha) { return }
            $taskPartial = $Path + '.partial'
            & curl.exe --fail --location --connect-timeout 8 --max-time 180 --retry 1 --output $taskPartial $Url
            if ($LASTEXITCODE -ne 0) { throw 'Required file download failed.' }
            if ((Get-FileHash -Algorithm SHA256 -LiteralPath $taskPartial).Hash.ToLower() -ne $Sha) { throw 'Downloaded file failed pinned SHA256 verification.' }
            Move-Item -LiteralPath $taskPartial -Destination $Path -Force
        }
        New-Item -ItemType Directory -Force 'models\native','runtime-tools','runtime\tools\wasm-bindgen','bin' | Out-Null
        $taskFace=Get-Content 'models\manifest.json' -Raw -Encoding UTF8 | ConvertFrom-Json
        Get-VerifiedFile $taskFace.models[0].download_url $taskFace.models[0].file $taskFace.models[0].sha256
        $taskWhisper=Get-Content 'models\whisper-rust-manifest.json' -Raw -Encoding UTF8 | ConvertFrom-Json
        Get-VerifiedFile $taskWhisper.download_transport $taskWhisper.file $taskWhisper.sha256
        $taskCompanion=Get-Content 'models\companion\whale-child.json' -Raw -Encoding UTF8 | ConvertFrom-Json
        $taskCompanionValid=(Test-Path -LiteralPath $taskCompanion.file) -and (Get-FileHash -Algorithm SHA256 -LiteralPath $taskCompanion.file).Hash.ToLower() -eq $taskCompanion.file_sha256
        if(-not $taskCompanionValid){
            $taskCompanionArchive='runtime-tools\whale-child.zip'
            Get-VerifiedFile $taskCompanion.download_url $taskCompanionArchive $taskCompanion.archive_sha256
            Expand-Archive -LiteralPath $taskCompanionArchive -DestinationPath 'runtime-tools\whale-child' -Force
            Copy-Item -LiteralPath (Join-Path 'runtime-tools\whale-child' $taskCompanion.archive_member) -Destination $taskCompanion.file -Force
            if((Get-FileHash -Algorithm SHA256 -LiteralPath $taskCompanion.file).Hash.ToLower() -ne $taskCompanion.file_sha256){throw 'Companion GLB failed pinned SHA256 verification.'}
        }
        foreach($taskTexture in $taskCompanion.textures){
            $taskTextureValid=(Test-Path -LiteralPath $taskTexture.file) -and (Get-FileHash -Algorithm SHA256 -LiteralPath $taskTexture.file).Hash.ToLower() -eq $taskTexture.sha256
            if(-not $taskTextureValid){
                Get-VerifiedFile $taskCompanion.download_url 'runtime-tools\whale-child.zip' $taskCompanion.archive_sha256
                Expand-Archive -LiteralPath 'runtime-tools\whale-child.zip' -DestinationPath 'runtime-tools\whale-child' -Force
                Copy-Item -LiteralPath (Join-Path 'runtime-tools\whale-child' $taskTexture.archive_member) -Destination $taskTexture.file -Force
                if((Get-FileHash -Algorithm SHA256 -LiteralPath $taskTexture.file).Hash.ToLower() -ne $taskTexture.sha256){throw 'Companion texture failed pinned SHA256 verification.'}
            }
        }
        $taskDlls=@{ 'onnxruntime.dll'='2bc04b05efbff97049132939640963772cc16225ba1c7f1388993487c8775492'; 'onnxruntime_providers_shared.dll'='6adee08db23ba190fd1061ee99c32a5a802cac1e3576defaac820c157294c138' }
        $taskNeedDll=$false
        foreach($taskName in $taskDlls.Keys){$taskPath=Join-Path 'models\native' $taskName; if(-not(Test-Path -LiteralPath $taskPath) -or (Get-FileHash -Algorithm SHA256 -LiteralPath $taskPath).Hash.ToLower() -ne $taskDlls[$taskName]){$taskNeedDll=$true}}
        if($taskNeedDll){
            & curl.exe --fail --location --connect-timeout 8 --max-time 180 --output 'runtime-tools\onnxruntime.zip' 'https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/onnxruntime-win-x64-1.23.2.zip'
            if($LASTEXITCODE -ne 0){throw 'Official ONNX Runtime download failed.'}
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $taskZip=[IO.Compression.ZipFile]::OpenRead((Join-Path $taskRoot 'runtime-tools\onnxruntime.zip'))
            try { foreach($taskName in $taskDlls.Keys){$taskEntry=$taskZip.GetEntry('onnxruntime-win-x64-1.23.2/lib/'+$taskName);if(-not $taskEntry){throw 'Expected native DLL not found in official archive.'};$taskStream=$taskEntry.Open();$taskTarget=[IO.File]::Create((Join-Path $taskRoot ('models\native\'+$taskName)));try{$taskStream.CopyTo($taskTarget)}finally{$taskTarget.Dispose();$taskStream.Dispose()};if((Get-FileHash -Algorithm SHA256 -LiteralPath ('models\native\'+$taskName)).Hash.ToLower() -ne $taskDlls[$taskName]){throw 'Native DLL digest differs from reviewed runtime.'}} } finally {$taskZip.Dispose()}
        }
        $taskClang='runtime-tools\libclang\libclang-18.1.1.data\platlib\clang\native\libclang.dll'
        if(-not(Test-Path -LiteralPath $taskClang)){
            $taskMeta=Invoke-RestMethod 'https://pypi.org/pypi/libclang/18.1.1/json'
            $taskWheel=$taskMeta.urls | Where-Object {$_.filename -like '*win_amd64.whl'} | Select-Object -First 1
            Get-VerifiedFile $taskWheel.url 'runtime-tools\libclang.whl' $taskWheel.digests.sha256
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            [IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $taskRoot 'runtime-tools\libclang.whl'),(Join-Path $taskRoot 'runtime-tools\libclang'))
        }
        $taskBindgen='runtime\tools\wasm-bindgen\wasm-bindgen-0.2.100-x86_64-pc-windows-msvc\wasm-bindgen.exe'
        if(-not(Test-Path -LiteralPath $taskBindgen)){
            Get-VerifiedFile 'https://github.com/wasm-bindgen/wasm-bindgen/releases/download/0.2.100/wasm-bindgen-0.2.100-x86_64-pc-windows-msvc.tar.gz' 'runtime-tools\wasm-bindgen.tar.gz' '54a3fb947464388a468ade86d65ffa334d6d2c74b7982723b34ecf6ec8c213d8'
            & tar.exe -xzf 'runtime-tools\wasm-bindgen.tar.gz' -C 'runtime\tools\wasm-bindgen'
            if($LASTEXITCODE -ne 0){throw 'wasm-bindgen tool extraction failed.'}
        }
        & rustup target add wasm32-unknown-unknown | Out-Host
        if($LASTEXITCODE -ne 0){throw 'Rust WebAssembly target unavailable.'}
        $nativeTarget = 'x86_64-pc-windows-msvc'
        Invoke-ProjectNativeBuild $nativeTarget
        $taskUiStage = 'target\install-ui-' + [Guid]::NewGuid().ToString('N')
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File frontend\build.ps1 -OutputDirectory (Get-ProjectPath $taskRoot $taskUiStage) | Out-Host
        if($LASTEXITCODE -ne 0){throw 'Rust UI build failed.'}
        $taskFiles = @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe') | ForEach-Object { [PSCustomObject]@{ Source=('target\'+$nativeTarget+'\release\'+$_); Relative=('bin\'+$_) } }
        $taskFiles += @(Get-ManagedProgramFiles)
        $taskFiles += [PSCustomObject]@{ Source=$taskUiStage; Relative='frontend\dist'; UiTree=$true }
        return $taskFiles
    } finally { Pop-Location }
}

function Get-UninstallPresentCount([string]$Root, [object[]]$Files) {
    $present = 0
    foreach ($file in $Files) {
        $path = Get-ProjectPath $Root (Get-InstallDestination $file.Relative $false)
        $digest = Get-InstallFingerprint $path $false
        if ($null -eq $digest) { continue }
        if ($digest -cne $file.Hash) { throw 'Installed program bytes differ from the selected release.' }
        $present++
    }
    if ($present -and $present -ne $Files.Count) { throw 'The selected release is partially absent.' }
    return $present
}

function Remove-FrozenProgram([string]$Root, [object[]]$Files, $Receipt) {
    $action = $Receipt.uninstallation
    $lock = $null
    $serviceLease = $null
    try {
        $action.phase = 'lock'
        $action.reason = 'install_locked'
        $lockPath = Get-ProjectPath $Root 'runtime/program-install.lock'
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($lockPath)) | Out-Null
        $lock = [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        $action.phase = 'recovery'
        $action.reason = 'recovery_required'
        try { Repair-ProjectInstall $Root $Receipt.recovery }
        catch { $Receipt.recovery.status = 'blocked'; throw }
        $action.phase = 'preflight'
        $action.reason = 'inventory_mismatch'
        $present = Get-UninstallPresentCount $Root $Files
        if ($present) {
            # The publisher checks each old fingerprint again after normal
            # shutdown and the service lease, before the first backup rename.
            $action.backup = Publish-ProjectFiles $Root $Files -Uninstall -BeforeReplace { Stop-ProjectInstances $Root }
            $action.status = 'removed'
            $action.removed_files = $present
        } else {
            $action.phase = 'normal_stop'
            $action.reason = 'service_busy'
            $serviceLease = Open-InstallServiceLease $Root
            $action.phase = 'preflight'
            $action.reason = 'inventory_mismatch'
            if ((Get-UninstallPresentCount $Root $Files) -ne 0) { throw 'Program appeared during removal.' }
            $action.status = 'already_absent'
        }
        $action.phase = 'complete'
        $action.reason = $null
        $Receipt.exit_code = 0
    } catch {
        $failure = $_.Exception
        if ($failure.Data['install_phase']) { $action.phase = $failure.Data['install_phase'] }
        if ($failure.Data['install_status']) { $action.status = $failure.Data['install_status'] }
        if ($failure.Data['backup']) { $action.backup = $failure.Data['backup'] }
        if ($action.phase -eq 'normal_stop') { $action.reason = 'service_busy' }
        if ($action.phase -eq 'replace') {
            $action.reason = if ($action.status -eq 'rollback_incomplete') { 'recovery_required' } else { 'replace_failed' }
        }
        $action.detail = $failure.Message
    } finally {
        if ($serviceLease) { $serviceLease.Dispose() }
        if ($lock) { $lock.Dispose() }
    }
    return $Receipt
}

function Get-FrozenPhysicalPath([string]$Path, [ValidateSet('target','directory','python')][string]$Kind, [int]$Links=0) {
    $windows = [IO.Path]::DirectorySeparatorChar -eq '\'
    $full = [IO.Path]::GetFullPath($Path)
    if ($windows -and $full.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) { $full = '\\' + $full.Substring(8) }
    elseif ($windows -and $full -match '^\\\\\?\\[a-zA-Z]:\\') { $full = $full.Substring(4) }
    elseif ($windows -and ($full.StartsWith('\\?\') -or $full.StartsWith('\\.\'))) { throw 'Use a filesystem drive or UNC path.' }

    $attributes = Get-InstallPathAttributes $full
    if ($Kind -ne 'target' -and $null -eq $attributes) { throw 'A required release input does not exist.' }
    if ($null -ne $attributes -and [bool]($attributes -band [IO.FileAttributes]::Directory) -ne ($Kind -ne 'python')) {
        throw 'A release path has the wrong file type.'
    }
    $existing = $null
    $cursor = $full
    while ($cursor) {
        $item = Get-InstallPathAttributes $cursor
        if ($item -band [IO.FileAttributes]::ReparsePoint) {
            if ($windows -or $Kind -ne 'python' -or $Links -ge 32) { throw 'Release paths must not cross a reparse point.' }
            # Unix Python installations commonly expose the interpreter through
            # a symlink. Resolve it without running it, then check the real path.
            $real = (Get-Item -LiteralPath $cursor -Force).ResolveLinkTarget($true)
            if (-not $real) { throw 'The selected Python link has no target.' }
            $suffix = $full.Substring($cursor.Length).TrimStart([IO.Path]::DirectorySeparatorChar)
            return Get-FrozenPhysicalPath ([IO.Path]::Combine($real.FullName, $suffix)) $Kind ($Links + 1)
        }
        if ($item -band [IO.FileAttributes]::Device) { throw 'A release path refers to a device.' }
        if ($null -ne $item -and -not $existing) {
            $existing = $cursor
            if ($cursor -ne $full -and -not ($item -band [IO.FileAttributes]::Directory)) { throw 'Expected a directory for the new installation.' }
        }
        $cursor = [IO.Path]::GetDirectoryName($cursor)
    }
    if (-not $existing) { throw 'A release path has no existing filesystem ancestor.' }
    if (-not $windows) { return $full }
    if (-not ('AiTutorInstallerPath' -as [type])) {
        Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
using System.Text;
public static class AiTutorInstallerPath {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    public static extern uint GetLongPathNameW(string path, StringBuilder output, uint size);
}
'@
    }
    $buffer = [Text.StringBuilder]::new(32768)
    $length = [AiTutorInstallerPath]::GetLongPathNameW($existing, $buffer, [uint32]$buffer.Capacity)
    if ($length -eq 0 -or $length -ge $buffer.Capacity) { throw 'Cannot identify the existing Windows filesystem path.' }
    $suffix = $full.Substring($existing.Length).TrimStart([IO.Path]::DirectorySeparatorChar)
    return [IO.Path]::Combine($buffer.ToString(), $suffix)
}

function Install-FrozenBundle([string]$Root, [string]$Bundle, [string]$Checkout, [string]$ManifestPin, [string]$BuildPin, [string]$Python, [switch]$UninstallProgram) {
    if ($UninstallProgram) {
        $receipt = [PSCustomObject]@{
            uninstall_result_version=1; exit_code=1
            bundle=[PSCustomObject]@{candidate_manifest_sha256=$ManifestPin;build_report_sha256=$BuildPin}
            uninstallation=[PSCustomObject]@{status='not_removed';phase='candidate_validation';reason='invalid_bundle';removed_files=0;backup=$null;detail=$null}
            recovery=[PSCustomObject]@{schema_version=1;status='none';transaction_id=$null}
        }
    } else {
        $receipt = New-InstallReceipt $false
        $receipt.installation.phase = 'candidate_validation'
    }
    try {
        $Root = Get-FrozenPhysicalPath $Root 'target'
        $Bundle = Get-FrozenPhysicalPath $Bundle 'directory'
        $Checkout = Get-FrozenPhysicalPath $Checkout 'directory'
        if (-not $Python) {
            $command = Get-Command -Name python,python3 -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
            if (-not $command) { throw 'A trusted Python 3 interpreter is required to verify both frozen manifests.' }
            $Python = $command.Source
        }
        if (-not [IO.Path]::IsPathRooted($Python) -or -not [IO.File]::Exists($Python)) { throw 'Use an absolute path to the Python 3 interpreter.' }
        $requestedPython = [IO.Path]::GetFullPath($Python)
        $Python = Get-FrozenPhysicalPath $requestedPython 'python'
        foreach ($path in @($Root,$Bundle,$Checkout)) {
            $prefix = $path.TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
            if ($Python.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -or
                $requestedPython.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
                throw 'Use a trusted Python interpreter outside the install, checkout and bundle directories.'
            }
        }
        # Execute only this installer's validator. The bundle and archived
        # checkout are data. Independent pins are mandatory even for a rollback.
        $validator = Get-ProjectPath $PSScriptRoot 'validation/release_install_smoke.py'
        Push-Location -LiteralPath $PSScriptRoot
        try {
            $output = & $Python -E -s $validator plan --root $Checkout --bundle $Bundle --install-root $Root --manifest-sha256 $ManifestPin --build-report-sha256 $BuildPin
            if ($LASTEXITCODE -ne 0) { throw ('Frozen bundle verification failed: ' + ($output -join ' ')) }
        } finally { Pop-Location }
        $plan = ($output -join '') | ConvertFrom-Json
        if ($plan.schema_version -ne 1 -or $plan.manifest_sha256 -cne $ManifestPin -or $plan.build_sha256 -cne $BuildPin) {
            throw 'Verified install plan does not match the requested bundle pins.'
        }
        $known = @(Get-ManagedProgramFiles | ForEach-Object { $_.Relative.Replace('\','/') })
        $expected = if ($plan.omni_bundle_version -eq 1) { @($known | Where-Object { !$_.StartsWith('bin/omni-service/vendor/') }) } else { $known }
        if ($plan.programs -cnotcontains 'Parent-Tutor.cmd') {
            $expected = @($expected | Where-Object { $_ -cne 'Parent-Tutor.cmd' })
            $operator = @('scripts/senior-teacher-session.py', 'scripts/validation/c_teaching_permission.py')
            if (!@($operator | Where-Object { $plan.programs -ccontains $_ }).Count) {
                $expected = @($expected | Where-Object { $operator -cnotcontains $_ })
            }
        }
        if (-not $plan.historical_inventory -and ($expected.Count -ne $plan.programs.Count -or @($expected | Where-Object { $plan.programs -cnotcontains $_ }).Count)) {
            throw 'The frozen bundle differs from the supported managed program inventory.'
        }
        if ($UninstallProgram) {
            $removals = foreach ($item in $plan.files) {
                if ($item.UiTree) {
                    foreach ($asset in (Get-InstallUiInventory (Get-ProjectPath $Bundle $item.Source) $item.Hash)) {
                        [PSCustomObject]@{Relative=('frontend/dist/'+$asset.Relative);Hash=$asset.Hash.ToLowerInvariant();Remove=$true}
                    }
                } else {
                    [PSCustomObject]@{Relative=$item.Relative;Hash=$item.Hash;Remove=$true}
                }
            }
            return Remove-FrozenProgram $Root @($removals) $receipt
        }
        $files = @($plan.files)
        # An older bundle may predate a known program or the three teaching
        # resources. Keep its old set coherent and preserve superseded bytes in
        # this transaction's backup. Unknown local files have no removal entry.
        $retired = @($known | Where-Object { $plan.programs -cnotcontains $_ })
        foreach ($name in $retired) { $files += [PSCustomObject]@{Relative=$name;Remove=$true} }
        $receipt = Invoke-ProjectInstall -Root $Root -SourceRoot $Bundle -Files $files -OmniBundleVersion $plan.omni_bundle_version
        $receipt | Add-Member NoteProperty bundle ([PSCustomObject]@{candidate_manifest_sha256=$ManifestPin;build_report_sha256=$BuildPin;
            git=$plan.git;source_input_attestation=$plan.source_input_attestation;retired_managed_destinations=$retired})
    } catch {
        if ($UninstallProgram) { $receipt.uninstallation.detail = $_.Exception.Message }
        else { $receipt.installation.detail = $_.Exception.Message }
    }
    return $receipt
}

if ($FunctionsOnly) { return }
if (-not $ProjectRoot) { $ProjectRoot = Split-Path -Parent $PSScriptRoot }
$taskResult = if ($PSCmdlet.ParameterSetName -in @('Bundle','Uninstall')) {
    Install-FrozenBundle $ProjectRoot $BundleDirectory $SourceCheckout $CandidateManifestSha256 $BuildReportSha256 $PythonExecutable -UninstallProgram:$UninstallProgram
} else { Invoke-ProjectInstall $ProjectRoot -VerifyKimi:$VerifyKimi -RecoverOnly:$RecoverOnly }
if ($UninstallProgram) {
    Write-Host ('Program removal {0}. {1}' -f $taskResult.uninstallation.status, $taskResult.uninstallation.detail)
} elseif ($RecoverOnly) {
    Write-Host ('Recovery {0}. {1}' -f $taskResult.recovery.status, $taskResult.installation.detail)
} else {
    Write-Host ('Program files {0}. Teaching provider {1}. Verification {2} ({3}).' -f $taskResult.installation.status, $taskResult.selected_provider, $taskResult.verification.status, $taskResult.verification.reason)
    if ($taskResult.installation.status -eq 'published') {
        Write-Host ('Installed project: {0}. From that folder run .\bin\ai-tutor.exe --root .' -f $ProjectRoot)
        if ($taskResult.selected_provider -eq 'kimi' -and $taskResult.verification.status -ne 'verified') {
            Write-Host 'From the installed project folder run .\bin\ai-tutor.exe --verify-kimi --root . to verify the existing Kimi login.'
        }
    }
}
# The final output line is ASCII JSON regardless of the host console code page.
ConvertTo-InstallReceiptJson $taskResult
exit $taskResult.exit_code

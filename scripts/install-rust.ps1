# Normal installation only inspects local prerequisites. -VerifyKimi requests
# the existing remote no-tool canary when Kimi is the selected teaching provider.
param([switch]$FunctionsOnly, [switch]$VerifyKimi)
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

function Get-ProjectPath([string]$Root, [string]$Relative) {
    $taskSeparator = [IO.Path]::DirectorySeparatorChar
    $taskBase = [IO.Path]::GetFullPath($Root).TrimEnd($taskSeparator)
    $taskPath = [IO.Path]::GetFullPath((Join-Path $taskBase $Relative))
    if (-not $taskPath.StartsWith($taskBase + $taskSeparator, [StringComparison]::OrdinalIgnoreCase)) { throw 'Update path leaves the project folder.' }
    $taskParent = [IO.Path]::GetDirectoryName($taskPath)
    while ($taskParent -and $taskParent.Length -gt $taskBase.Length) {
        if ((Test-Path -LiteralPath $taskParent) -and ((Get-Item -LiteralPath $taskParent).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Update folders must not redirect outside the project.' }
        $taskParent = [IO.Path]::GetDirectoryName($taskParent)
    }
    return $taskPath
}

function Get-ProjectInstances([string]$Root, [object[]]$Candidates) {
    $taskExpected = Get-ProjectPath $Root 'bin\ai-tutor.exe'
    if (-not $PSBoundParameters.ContainsKey('Candidates')) { $Candidates = @(Get-Process -Name 'ai-tutor' -ErrorAction SilentlyContinue) }
    foreach ($taskProcess in $Candidates) {
        try { $taskExecutable = $taskProcess.Path } catch { throw 'Cannot verify a running AI Tutor executable. Close this project with Stop AI Tutor.cmd before updating.' }
        if ($taskExecutable -and [string]::Equals([IO.Path]::GetFullPath($taskExecutable), $taskExpected, [StringComparison]::OrdinalIgnoreCase)) { $taskProcess }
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

function Get-OmniProgramFiles {
    foreach ($taskName in @('server.py','engine.py','contract.py','inference_lifecycle.py','managed_owner.py')) {
        [PSCustomObject]@{Source=('scripts\omni-service\'+$taskName);Relative=('bin\omni-service\'+$taskName)}
    }
}

function Get-TeachingRuntimeFiles {
    # Exact project-relative names reviewed alongside the readers in TeachingPrompts.
    foreach ($relative in [IO.File]::ReadAllLines((Join-Path $PSScriptRoot 'teaching-runtime-files.txt'))) {
        [PSCustomObject]@{Source=$relative;Relative=$relative}
    }
}

function Test-ManagedProgramDestination([string]$Relative) {
    if ($Relative.Contains('..') -or $Relative.Contains(':') -or $Relative.Contains('\')) { return $false }
    if ($Relative -cmatch '^bin/(local-speech|local-asr|final-asr|local-memory|omni-service)/[A-Za-z0-9][A-Za-z0-9_.-]*$') { return $true }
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

function Stop-ProjectInstances([string]$Root) {
    $taskRunning = @(Get-ProjectInstances $Root)
    if ($taskRunning.Count -eq 0) { return }
    $taskDescriptorPath = Get-ProjectPath $Root 'runtime\server.json'
    if (-not (Test-Path -LiteralPath $taskDescriptorPath)) { throw 'This project is running without its local descriptor. Stop it normally before updating; no process was forced to close.' }
    try { $taskDescriptor = Get-Content -LiteralPath $taskDescriptorPath -Raw -Encoding UTF8 | ConvertFrom-Json } catch { throw 'The local service descriptor is invalid. Stop this project normally before updating.' }
    if (-not ($taskRunning | Where-Object { $_.Id -eq $taskDescriptor.pid })) { throw 'The local descriptor does not identify this project instance. Update stopped without closing another program.' }
    Write-Host 'Build complete. Asking this project to stop normally before updating...'
    $taskExecutable = Get-ProjectPath $Root 'bin\ai-tutor.exe'
    # One shared deadline includes the GPU-final runtime's bounded cleanup and
    # the Windows service's final audio/provider shutdown.
    $taskDeadline = [DateTime]::UtcNow.AddSeconds(50)
    # Root is a Windows filesystem path and cannot contain a quote; one quoted argument preserves spaces.
    $taskStop = Start-Process -FilePath $taskExecutable -ArgumentList @('--stop','--root',('"' + $Root.TrimEnd('\') + '"')) -WindowStyle Hidden -PassThru
    try {
        $taskRemaining = [int][Math]::Max(0, ($taskDeadline - [DateTime]::UtcNow).TotalMilliseconds)
        if (-not $taskStop.WaitForExit($taskRemaining)) { throw 'The normal stop request did not finish. Update cancelled; the existing program and data are retained.' }
        if ($taskStop.ExitCode -ne 0) { throw 'The normal stop request failed. Update cancelled; use Stop AI Tutor.cmd and retry.' }
    } finally { $taskStop.Dispose() }
    foreach ($taskProcess in $taskRunning) {
        $taskRemaining = [int][Math]::Max(0, ($taskDeadline - [DateTime]::UtcNow).TotalMilliseconds)
        if (-not $taskProcess.WaitForExit($taskRemaining)) { throw 'The existing service is still releasing resources. Update cancelled without force-closing it.' }
    }
    if (@(Get-ProjectInstances $Root).Count -ne 0) { throw 'This project started again during the update. Close it normally and retry.' }
}

function Get-PlainUiFiles([string]$Directory) {
    $folder = Get-Item -LiteralPath $Directory -Force
    if (-not $folder.PSIsContainer -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'UI directories must be ordinary project directories.' }
    foreach ($entry in $folder.EnumerateFileSystemInfos()) {
        if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'UI trees must not contain redirected files or directories.' }
        if ($entry.Attributes -band [IO.FileAttributes]::Directory) { Get-PlainUiFiles $entry.FullName } else { $entry }
    }
}

function Get-InstallUiInventory([string]$Directory) {
    $files = @(Get-PlainUiFiles $Directory)
    $manifestPath = Join-Path $Directory 'build-manifest.json'
    $stream = [IO.File]::OpenRead($manifestPath)
    try {
        $manifestHash = (Get-FileHash -Algorithm SHA256 -InputStream $stream).Hash
        $stream.Position = 0
        # Preserve duplicate keys (ConvertFrom-Json can collapse them in Windows PowerShell).
        Add-Type -AssemblyName System.Runtime.Serialization
        $reader = [Runtime.Serialization.Json.JsonReaderWriterFactory]::CreateJsonReader($stream, [Xml.XmlDictionaryReaderQuotas]::Max)
        try { $document = New-Object Xml.XmlDocument; $document.Load($reader) } finally { $reader.Close() }
    } finally { $stream.Dispose() }
    $version = $document.DocumentElement.SelectNodes('schema_version')
    $inventory = $document.DocumentElement.SelectNodes('files')
    if ($version.Count -ne 1 -or $version[0].GetAttribute('type') -cne 'number' -or $version[0].InnerText -cne '1' -or
        $inventory.Count -ne 1 -or $inventory[0].GetAttribute('type') -cne 'object') { throw 'Expected a version 1 UI build manifest.' }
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

function Publish-ProjectFiles([string]$Root, [object[]]$Files, [scriptblock]$BeforeReplace) {
    if (-not $Files -or $Files.Count -eq 0) { throw 'No update files were provided.' }
    $taskUpdateId = [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N')
    $taskStage = Get-ProjectPath $Root ('runtime\program-updates\' + $taskUpdateId)
    $taskBackup = Get-ProjectPath $Root ('runtime\program-backups\' + $taskUpdateId)
    $taskEntries = @()
    $taskSeen = @{}
    $taskReplacing = $false
    $uiDestination = $null
    # Reject the entire input manifest before copying, stopping, or publishing.
    foreach ($taskFile in $Files) {
        $taskDestination = Get-ProjectPath $Root $taskFile.Relative
        $relative = $taskDestination.Substring([IO.Path]::GetFullPath($Root).TrimEnd([IO.Path]::DirectorySeparatorChar).Length + 1).Replace('\','/')
        if (($relative -match '^(prompts|implementation-package)/') -and -not (Test-ManagedProgramDestination $relative)) {
            throw 'Unexpected teaching runtime destination.'
        }
        if ($taskSeen.ContainsKey($taskDestination)) { throw 'Duplicate update destination.' }
        $taskSeen[$taskDestination] = $true
        $taskSource = Get-ProjectPath $Root $taskFile.Source
        $uiTree = $null -ne $taskFile.PSObject.Properties['UiTree'] -and $taskFile.UiTree -eq $true
        $uiFiles = @()
        if ($uiTree) {
            $uiDestination = Get-ProjectPath $Root 'frontend\dist'
            if ($taskDestination -cne $uiDestination) { throw 'Directory replacement is restricted to frontend/dist.' }
            $uiFiles = @(Get-InstallUiInventory $taskSource)
            if (Test-Path -LiteralPath $uiDestination) { Get-PlainUiFiles $uiDestination | Out-Null }
        } elseif (-not (Test-Path -LiteralPath $taskSource -PathType Leaf)) { throw 'A built update file is missing. The installed program was not changed.' }
        elseif (([IO.File]::GetAttributes($taskSource) -band [IO.FileAttributes]::ReparsePoint) -or
                ((Test-Path -LiteralPath $taskDestination) -and ([IO.File]::GetAttributes($taskDestination) -band [IO.FileAttributes]::ReparsePoint))) {
            throw 'Program files must not redirect outside the project.'
        }
        $taskPin = if ($taskFile.PSObject.Properties['Hash']) { $taskFile.Hash } else { $null }
        $taskStaged = Get-ProjectPath $Root ('runtime\program-updates\' + $taskUpdateId + '\' + $taskFile.Relative)
        $taskPrevious = Get-ProjectPath $Root ('runtime\program-backups\' + $taskUpdateId + '\' + $taskFile.Relative)
        $taskEntries += [PSCustomObject]@{ Source=$taskSource; Destination=$taskDestination; Staged=$taskStaged; Previous=$taskPrevious; HadOld=$false; NewInstalled=$false; UiTree=$uiTree; UiFiles=$uiFiles; Hash=$taskPin }
    }
    if ($uiDestination) {
        $uiPrefix = $uiDestination + [IO.Path]::DirectorySeparatorChar
        foreach ($entry in $taskEntries) {
            if ($entry.Destination.StartsWith($uiPrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'An individual file overlaps the UI directory replacement.' }
        }
    }
    try {
        foreach ($taskEntry in $taskEntries) {
            if ($taskEntry.UiTree) {
                foreach ($asset in $taskEntry.UiFiles) {
                    Copy-InstallFile $asset.Source (Get-ProjectPath $taskEntry.Staged $asset.Relative) $asset.Hash
                }
            } else { Copy-InstallFile $taskEntry.Source $taskEntry.Staged $taskEntry.Hash }
        }
        # The normal stop happens only after every staged copy is ready and verified.
        if ($BeforeReplace) {
            try { & $BeforeReplace } catch { $_.Exception.Data['install_phase'] = 'normal_stop'; throw }
        }
        $taskReplacing = $true
        foreach ($taskEntry in $taskEntries) {
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($taskEntry.Destination)) | Out-Null
            if (Test-Path -LiteralPath $taskEntry.Destination) {
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($taskEntry.Previous)) | Out-Null
                Move-InstallPath $taskEntry.Destination $taskEntry.Previous $taskEntry.UiTree
                $taskEntry.HadOld = $true
            }
            Move-InstallPath $taskEntry.Staged $taskEntry.Destination $taskEntry.UiTree
            $taskEntry.NewInstalled = $true
        }
    } catch {
        if (-not $taskReplacing) { throw }
        $taskRestoreFailed = $false
        $taskChanged = $false
        for ($taskIndex=$taskEntries.Count-1; $taskIndex -ge 0; $taskIndex--) {
            $taskEntry=$taskEntries[$taskIndex]
            if (-not ($taskEntry.NewInstalled -or $taskEntry.HadOld)) { continue }
            $taskChanged = $true
            try {
                if ($taskEntry.NewInstalled) { Move-InstallPath $taskEntry.Destination $taskEntry.Staged $taskEntry.UiTree }
                if ($taskEntry.HadOld) { Move-InstallPath $taskEntry.Previous $taskEntry.Destination $taskEntry.UiTree }
            } catch { $taskRestoreFailed=$true }
        }
        $taskFailure = [IO.IOException]::new('Could not replace the program files.')
        $taskFailure.Data['install_phase'] = 'replace'
        if ($taskRestoreFailed) {
            $taskFailure.Data['install_status'] = 'rollback_incomplete'
            $taskFailure.Data['backup'] = $taskBackup
        } elseif ($taskChanged) {
            $taskFailure.Data['install_status'] = 'rolled_back'
        }
        throw $taskFailure
    } finally {
        if ([IO.Directory]::Exists($taskStage)) { Remove-Item -LiteralPath $taskStage -Recurse -Force -ErrorAction SilentlyContinue }
    }
    if ([IO.Directory]::Exists($taskBackup)) {
        return $taskBackup
    }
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

function Get-InstallProviderVerification($Selection, [string]$Root, [switch]$VerifyKimi) {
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
            $omniFiles += @(Get-OmniProgramFiles | ForEach-Object { $_.Relative.Replace('\','/') })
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

function Invoke-ProjectInstall([string]$Root, [object[]]$Files, [switch]$VerifyKimi) {
    $result = [PSCustomObject]@{
        install_result_version = 1
        installation = [PSCustomObject]@{ status='not_published'; phase='lock'; backup=$null; detail=$null }
        selected_provider = $null
        policy_source = $null
        thinking = $null
        verify_kimi_requested = [bool]$VerifyKimi
        verification = [PSCustomObject]@{ status='not_run'; reason='program_not_published'; completed=@(); pending=@(); unavailable_files=@(); verifier_exit_code=$null }
        exit_code = 1
    }
    $lock = $null
    try {
        $Root = [IO.Path]::GetFullPath($Root)
        # Hold one lease across build, replacement and verification. Leaving the
        # empty lock file in place avoids an unlink/reacquire race between installs.
        $lockPath = Get-ProjectPath $Root 'runtime\program-install.lock'
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($lockPath)) | Out-Null
        $lock = [IO.File]::Open($lockPath, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        if (-not $PSBoundParameters.ContainsKey('Files')) {
            $result.installation.phase = 'build'
            $Files = @(Get-BuiltProjectFiles $Root)
        }
        $result.installation.phase = 'staging'
        $result.installation.backup = Publish-ProjectFiles $Root $Files -BeforeReplace { Stop-ProjectInstances $Root }
        $result.installation.status = 'published'
        $result.installation.phase = 'complete'
        $selection = Read-InstallProviderPolicy $Root
        $result.selected_provider = $selection.provider
        $result.policy_source = $selection.source
        $result.thinking = $selection.thinking
        $result.verification = Get-InstallProviderVerification $selection $Root -VerifyKimi:$VerifyKimi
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

if ($FunctionsOnly) { return }
$taskResult = Invoke-ProjectInstall (Split-Path -Parent $PSScriptRoot) -VerifyKimi:$VerifyKimi
Write-Host ('Program files {0}. Teaching provider {1}. Verification {2} ({3}).' -f $taskResult.installation.status, $taskResult.selected_provider, $taskResult.verification.status, $taskResult.verification.reason)
if ($taskResult.selected_provider -eq 'kimi' -and $taskResult.verification.status -ne 'verified') {
    Write-Host 'To verify the existing Kimi login, run bin\ai-tutor.exe --verify-kimi --root . from the project folder.'
}
if ($taskResult.exit_code -eq 0) { Write-Host 'Open Start AI Tutor.cmd to launch the workstation.' }
# The final output line is the machine-readable installation receipt.
$taskResult | ConvertTo-Json -Depth 5 -Compress
exit $taskResult.exit_code

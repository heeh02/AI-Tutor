[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('DeepSeekQwen','Omni')][string]$Mode,
    [Parameter(Mandatory)][string]$ProjectRoot,
    [ValidateRange(1024,65535)][int]$Port=8878,
    [switch]$NoBrowser
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath $ProjectRoot).Path
$runtime=Join-Path $root 'runtime'
$exe=Join-Path $root 'bin/ai-tutor.exe'
$ctl=Join-Path $root 'bin/tutorctl.exe'
$descriptor=Join-Path $runtime 'server.json'
if (![IO.File]::Exists($exe) -or ![IO.File]::Exists($ctl)) { throw 'Install the Windows candidate before selecting a voice.' }

function Write-AtomicBytes([string]$Path,[byte[]]$Bytes) {
    $stage=$Path+'.'+[guid]::NewGuid().ToString('N')+'.tmp'
    try {
        [IO.File]::WriteAllBytes($stage,$Bytes)
        if ([IO.File]::Exists($Path)) {
            $backup=$stage+'.bak'
            [IO.File]::Replace($stage,$Path,$backup)
            [IO.File]::Delete($backup)
        } else { [IO.File]::Move($stage,$Path) }
    } finally { if ([IO.File]::Exists($stage)) { [IO.File]::Delete($stage) } }
}
function Get-Owner {
    if (![IO.File]::Exists($descriptor)) { return $null }
    $d=[IO.File]::ReadAllText($descriptor)|ConvertFrom-Json
    $p=Get-Process -Id $d.pid -ErrorAction SilentlyContinue
    if ($null -eq $p) { return $null }
    if ($p.Path -ne $exe) { throw 'This service descriptor belongs to a different executable.' }
    return $p
}
function Start-Owner {
    $p=Start-Process -FilePath $exe -WorkingDirectory $root -ArgumentList @('--root',('"'+$root+'"'),'--port',"$Port",'--no-browser') -WindowStyle Hidden -PassThru
    $deadline=[DateTime]::UtcNow.AddSeconds(30)
    do {
        if ($p.HasExited) { throw ('AI Tutor startup exited with '+$p.ExitCode) }
        if ([IO.File]::Exists($descriptor)) {
            try {
                $d=[IO.File]::ReadAllText($descriptor)|ConvertFrom-Json
                if ($d.pid -eq $p.Id -and $d.port -eq $Port) {
                    $null=& $ctl --root $root status 2>$null
                    if ($LASTEXITCODE -eq 0) { return $p }
                }
            } catch { }
        }
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    if (!$p.HasExited) {
        # The exact process handle was created by this invocation. A stale
        # descriptor or a reused listener must never stop a different owner.
        $owner=Get-Owner
        if ($null -ne $owner -and $owner.Id -eq $p.Id) { Stop-Owner $p }
        elseif (!$p.HasExited) { $p.Kill(); $null=$p.WaitForExit(10000) }
    }
    throw 'The workstation did not become reachable on its local port.'
}
function Stop-Owner($p) {
    if ($null -eq $p -or $p.HasExited) { return }
    $owner=Get-Owner
    if ($null -eq $owner -or $owner.Id -ne $p.Id) { throw 'The active workstation changed during switching.' }
    $null=& $exe --stop --root $root
    if ($LASTEXITCODE -ne 0 -or !$p.WaitForExit(45000)) { throw 'The previous owner is still releasing its services.' }
}
$files=[ordered]@{}
$files['tutor-delivery.json']=@{protocol_version=1;mode='segments';segment_speech='after_display'}
$files['local-final-asr-policy.json']=@{protocol_version=1;enabled=$false}
$files['gpu-resource-policy.json']=@{protocol_version=1;mode='exclusive'}
if ($Mode -eq 'DeepSeekQwen') {
    $required=@('models/speech/Qwen3-TTS-12Hz-0.6B-CustomVoice/model.safetensors','bin/local-speech/managed_tts.py','runtime/speech-gpu/omni-env-path.txt')
    $files['teaching-provider-policy.json']=@{protocol_version=1;provider='deepseek_flash';thinking='non_thinking'}
    $files['local-speech-policy.json']=@{protocol_version=1;mode='managed';warmup='synthetic_bilingual';managed=@{engine='qwen';distribution='Ubuntu'};disable_sapi=$true}
    $precise=Join-Path $runtime 'voice-presets/qwen-final-asr.json'
    if (Test-Path -LiteralPath $precise) {
        $files['local-final-asr-policy.json']=([IO.File]::ReadAllText($precise)|ConvertFrom-Json)
        $files['gpu-resource-policy.json']=@{protocol_version=1;mode='qwen_pair_12gb_v1'}
    }
} else {
    $required=@('models/qwen-omni/download-manifest.json','runtime/omni-runtime/Scripts/python.exe','bin/omni-service/managed_owner.py')
    $files['teaching-provider-policy.json']=@{protocol_version=1;provider='qwen_omni'}
    $files['local-speech-policy.json']=@{protocol_version=1;mode='disabled';omni_voice='Chelsie';disable_sapi=$true}
}
foreach ($relative in $required) {
    if (![IO.File]::Exists((Join-Path $root $relative))) { throw ("Required local model asset is missing: "+$relative) }
}
# Compare the settings' actual fields; key order in a JSON object has no meaning.
function Same-Setting($a,$b) {
    if ($null -eq $a -or $null -eq $b) { return ($null -eq $a -and $null -eq $b) }
    if ($a -is [pscustomobject] -or $b -is [pscustomobject]) {
        $ka=@($a.PSObject.Properties.Name|Sort-Object); $kb=@($b.PSObject.Properties.Name|Sort-Object)
        if (($ka -join '|') -cne ($kb -join '|')) { return $false }
        foreach ($k in $ka) { if (!(Same-Setting $a.$k $b.$k)) { return $false } }
        return $true
    }
    return ($a.GetType() -eq $b.GetType() -and $a -ceq $b)
}
$sha=[Security.Cryptography.SHA256]::Create()
try { $hash=[BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($root.ToUpperInvariant()))).Replace('-','') } finally { $sha.Dispose() }
$lock=[Threading.Mutex]::new($false,('Local\AI-Tutor-Voice-'+$hash))
$held=$false
try {
    try { $held=$lock.WaitOne(5000) } catch [Threading.AbandonedMutexException] { $held=$true }
    if (!$held) { throw 'Another voice switch is in progress.' }
    $before=@{}; $changed=@{}
    foreach ($name in $files.Keys) {
        $path=Join-Path $runtime $name
        $json=$files[$name]|ConvertTo-Json -Depth 6 -Compress
        $before[$name]=if ([IO.File]::Exists($path)) { ,([IO.File]::ReadAllBytes($path)) } else { $null }
        $same=$false
        if ($null -ne $before[$name]) {
            try { $same=Same-Setting ([IO.File]::ReadAllText($path)|ConvertFrom-Json) ($json|ConvertFrom-Json) } catch { $same=$false }
        }
        if (!$same) { $changed[$name]=[Text.UTF8Encoding]::new($false).GetBytes($json) }
    }
    $old=Get-Owner
    $selected=$null
    if ($null -ne $old) {
        $state=(& $ctl --root $root status)|ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw 'The active workstation could not be checked.' }
        if ($state.session.status -ne 'finished') { $selected=$state.session.learner_id }
    }
    $started=$null
    $portChanged=$null -ne $old -and (([IO.File]::ReadAllText($descriptor)|ConvertFrom-Json).port -ne $Port)
    if ($changed.Count -gt 0 -or $null -eq $old -or $portChanged) {
        if ($null -ne $old -and ($state.audio.recording -or $state.audio.speaking -or
            $state.audio.state -in @('recording','speaking','synthesizing','transcribing') -or
            $state.session.status -in @('generating','running'))) {
            throw 'Finish the recording or interrupt the current reply before switching voices.'
        }
        Stop-Owner $old
        try {
            foreach ($name in $changed.Keys) { Write-AtomicBytes (Join-Path $runtime $name) $changed[$name] }
            $started=Start-Owner
        } catch {
            $failure=$_
            if ($null -ne $started) { Stop-Owner $started }
            foreach ($name in $changed.Keys) {
                $path=Join-Path $runtime $name
                if ($null -ne $before[$name]) { Write-AtomicBytes $path $before[$name] }
                elseif ([IO.File]::Exists($path)) { [IO.File]::Delete($path) }
            }
            if ($null -ne $old) {
                $null=Start-Owner
                if ($selected) { $null=& $ctl --root $root session select --learner $selected }
            }
            throw $failure
        }
        if ($selected) {
            $null=& $ctl --root $root session select --learner $selected
            if ($LASTEXITCODE -ne 0) { throw 'The workstation started. Select the previous learner in the app to resume.' }
        }
    }
    if (!$NoBrowser) {
        $null=Start-Process -FilePath $exe -WorkingDirectory $root -ArgumentList @('--root',('"'+$root+'"'),'--port',"$Port") -WindowStyle Hidden -PassThru
    }
    Write-Output ("Conversation mode: "+$Mode+"; local port "+$Port)
} finally {
    if ($held) { $lock.ReleaseMutex() }
    $lock.Dispose()
}

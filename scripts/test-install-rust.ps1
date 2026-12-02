param(
    [ValidateSet('uninstall_replacing','uninstall_committed')][string]$PauseUninstall,
    [string]$Fixture,
    [ValidatePattern('^[a-f0-9]{32}$')][string]$Nonce
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'install-rust.ps1') -FunctionsOnly

if ($PauseUninstall) {
    # This test-host hook pauses a real rename or commit inside its own
    # nonce-owned temp fixture. The production entry has no such switch.
    $base = [IO.Path]::GetFullPath($Fixture)
    $temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd([IO.Path]::DirectorySeparatorChar)
    if ([IO.Path]::GetDirectoryName($base) -ne $temp -or [IO.Path]::GetFileName($base) -notmatch '^ai-tutor-release-uninstall-[A-Za-z0-9_-]+$' -or
        [IO.File]::ReadAllText((Get-ProjectPath $base 'owner.txt')) -cne $Nonce) { throw 'Unowned uninstall interruption fixture.' }
    $inputPlan = [IO.File]::ReadAllText((Get-ProjectPath $base 'uninstall-input.json')) | ConvertFrom-Json
    $project = Get-ProjectPath $base 'cold project'
    $activity = [PSCustomObject]@{attempts=0}
    function Start-Process { $activity.attempts++; throw 'Unexpected activation during removal.' }
    function Suspend-UninstallTest([string]$Point) {
        $marker = Get-ProjectPath $base ('paused-'+$PauseUninstall+'.json')
        $record = @{schema_version=1;nonce=$Nonce;pid=$PID;point=$Point;process_start_attempts=$activity.attempts}
        [IO.File]::WriteAllText($marker+'.tmp', ($record | ConvertTo-Json -Compress))
        [IO.File]::Move($marker+'.tmp', $marker)
        [Threading.Thread]::Sleep(150000)
        throw 'Uninstall interruption controller did not reap its own child.'
    }
    if ($PauseUninstall -eq 'uninstall_replacing') {
        $originalMove = (Get-Item Function:\Move-InstallPath).ScriptBlock
        function Move-InstallPath([string]$Source,[string]$Destination,[bool]$UiTree) {
            & $originalMove $Source $Destination $UiTree
            if ($Destination.Replace('\','/') -like '*/program-backups/*/bin/ai-tutor.exe') {
                Suspend-UninstallTest 'first_uninstall_file_backed_up'
            }
        }
    } else {
        $originalClear = (Get-Item Function:\Clear-InstallTransaction).ScriptBlock
        function Clear-InstallTransaction($Transaction) {
            if ($Transaction.Phase -eq 'committed') { Suspend-UninstallTest 'uninstall_committed_before_cleanup' }
            & $originalClear $Transaction
        }
    }
    $result = Install-FrozenBundle $project $inputPlan.bundle $inputPlan.checkout $inputPlan.manifest $inputPlan.build $inputPlan.python -UninstallProgram
    ConvertTo-InstallReceiptJson $result
    exit $result.exit_code
}

function Assert-Install([bool]$Condition,[string]$Message) { if (-not $Condition) { throw $Message } }
& {
    $child = @{ calls = 0; arguments = @() }
    function powershell.exe { $child.calls++; $child.arguments = @($args); $global:LASTEXITCODE = 0 }
    Invoke-ProjectNativeBuild 'x86_64-pc-windows-msvc'
    $expected = @('-NoProfile','-ExecutionPolicy','Bypass','-File','scripts\build-rust.ps1','build','--locked','--target-dir','target',
                  '--target','x86_64-pc-windows-msvc','-p','ai-tutor','--features','windows-diagnostics','--bin','ai-tutor',
                  '--bin','ptz-read-probe','--bin','tutorctl','--bin','ptz-calibrate-probe','--release')
    Assert-Install ($child.calls -eq 1 -and ($child.arguments -join ' ') -ceq ($expected -join ' ')) 'Native packaging command drifted.'
}
function Write-TestFile([string]$Path,[string]$Text) {
    New-Item -ItemType Directory -Force -Path ([IO.Path]::GetDirectoryName($Path)) | Out-Null
    [IO.File]::WriteAllText($Path,$Text)
}

function Test-InstallDatabase([string]$Path, [string]$Mode) {
    # Python's standard sqlite3 module exercises real rows and database integrity.
    # All connections after seeding are read-only.
    @'
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

path, mode = Path(sys.argv[1]), sys.argv[2]
row = ("synthetic-learner", "synthetic-install-fixture")
if mode == "seed":
    path.parent.mkdir(parents=True, exist_ok=True)
    with closing(sqlite3.connect(path)) as db:
        db.execute("CREATE TABLE observations (learner TEXT PRIMARY KEY, note TEXT)")
        db.execute("INSERT INTO observations VALUES (?, ?)", row)
        db.commit()
with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
    if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
        raise SystemExit("Synthetic SQLite integrity check failed.")
    if db.execute("SELECT learner, note FROM observations").fetchall() != [row]:
        raise SystemExit("Synthetic SQLite rows changed.")
'@ | & $fixturePython -I - $Path $Mode
    if ($LASTEXITCODE -ne 0) { throw 'The fixture needs Python 3 with a working sqlite3 module and intact synthetic data.' }
}

function Get-TestFileDigest([string]$Path) {
    if (Test-Path -LiteralPath $Path -PathType Leaf) { return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash }
    return 'absent'
}

function Write-TestUiTree([string]$Directory, [string]$Version) {
    $index = Join-Path $Directory 'index.html'
    $asset = Join-Path $Directory 'assets\tutor_ui.js'
    Write-TestFile $index ('synthetic HTML ' + $Version)
    Write-TestFile $asset ('synthetic JS ' + $Version)
    $hashes = [ordered]@{
        'index.html' = (Get-TestFileDigest $index).ToLowerInvariant()
        'assets/tutor_ui.js' = (Get-TestFileDigest $asset).ToLowerInvariant()
    }
    $manifest = [ordered]@{ schema_version=1; files=$hashes }
    Write-TestFile (Join-Path $Directory 'build-manifest.json') ($manifest | ConvertTo-Json -Depth 3 -Compress)
}

function Test-InstallationReceipt([string]$Base, [bool]$WindowsLocks) {
    $candidateRoot = Join-Path $Base 'candidate with spaces'
    $account = Join-Path $Base 'synthetic local profile'
    $credentialPath = Join-Path $account 'AI Tutor\secrets\deepseek.dpapi'
    $policyPath = Join-Path $candidateRoot 'runtime\teaching-provider-policy.json'
    $dbPath = Join-Path $candidateRoot 'runtime\data\simulator.sqlite3'
    $payload = @(
        [PSCustomObject]@{ Source='target\candidate.exe'; Relative='bin\ai-tutor.exe' }
        [PSCustomObject]@{ Source='target\index.html'; Relative='frontend\dist\index.html' }
    )
    $exe = Join-Path $candidateRoot $payload[0].Relative
    $ui = Join-Path $candidateRoot $payload[1].Relative
    $sourceExe = Join-Path $candidateRoot $payload[0].Source
    $sourceUi = Join-Path $candidateRoot $payload[1].Source
    Test-InstallDatabase $dbPath 'seed'
    Write-TestFile $sourceExe 'candidate-exe-v1'
    Write-TestFile $sourceUi 'candidate-ui-v1'
    Write-TestFile (Join-Path $candidateRoot 'runtime\server.json') '{"pid":4242,"port":19999,"token":"fixture-token"}'

    $fake = [PSCustomObject]@{
        service = [PSCustomObject]@{ Id=4242; running=$false }
        calls = [Collections.Generic.List[object]]::new()
        stopExit = 0; verifyExit = 0; queries = 0; receipts = 0; failLaunch = $false; buildCalls = 0; failBuild = $false
    }
    $fake.service | Add-Member ScriptMethod WaitForExit { param([int]$Milliseconds) $this.running = $false; return $true }
    # Build inputs and processes are synthetic. The real installation, normal
    # stop, staging, rollback, policy reader and verification dispatcher run.
    function Send-InstallShutdown($Descriptor, [int]$OwnerPid, [DateTime]$Deadline) {
        $fake.calls.Add([PSCustomObject]@{kind='shutdown';pid=$OwnerPid;port=$Descriptor.port})
        if ($fake.stopExit -ne 0) { throw 'Synthetic service rejected normal shutdown.' }
    }
    function Get-BuiltProjectFiles([string]$Root) {
        $fake.buildCalls++
        if ($fake.failBuild) { throw 'Synthetic build failed.' }
        return $payload
    }
    function Get-ProjectInstances([string]$Root) {
        $fake.queries++
        if ($fake.service.running) { $fake.service }
    }
    function Start-Process {
        param($FilePath, $ArgumentList, $WindowStyle, [switch]$Wait, [switch]$PassThru)
        $fake.calls.Add([PSCustomObject]@{ path=$FilePath; argv=$ArgumentList; hidden=$WindowStyle; wait=[bool]$Wait; pass=[bool]$PassThru })
        if ($ArgumentList[0] -eq '--verify-kimi' -and $fake.failLaunch) { throw 'Synthetic verifier launch failure.' }
        $code = if ($ArgumentList[0] -eq '--stop') { $fake.stopExit } else { $fake.verifyExit }
        $child = [PSCustomObject]@{ ExitCode=$code }
        $child | Add-Member ScriptMethod WaitForExit { param([int]$Milliseconds) return $true }
        $child | Add-Member ScriptMethod Dispose {}
        return $child
    }
    function Assert-InstallCalls([string[]]$Commands) {
        Assert-Install ($Commands.Count -eq $fake.calls.Count) 'Unexpected number of child processes.'
        for ($i=0; $i -lt $Commands.Count; $i++) {
            $call = $fake.calls[$i]
            if ($Commands[$i] -eq '--stop') {
                Assert-Install ($call.kind -ceq 'shutdown' -and $call.pid -eq 4242 -and $call.port -eq 19999) 'Unexpected shutdown owner or endpoint.'
                continue
            }
            Assert-Install ($call.path -eq $exe -and $call.hidden -eq 'Hidden' -and $call.pass) 'Unexpected process executable or launch mode.'
            Assert-Install ($call.argv.Count -eq 3 -and $call.argv[0] -ceq $Commands[$i] -and $call.argv[1] -ceq '--root' -and $call.argv[2] -ceq ('"'+$candidateRoot+'"')) 'Unexpected process arguments or quoting.'
            Assert-Install ($call.wait -eq ($Commands[$i] -eq '--verify-kimi')) 'Unexpected process wait mode.'
        }
    }
    function Invoke-TestInstall([switch]$VerifyKimi, [switch]$UseBuild) {
        $fake.calls.Clear()
        $fake.queries = 0
        $protected = @($dbPath, $credentialPath, $policyPath)
        $before = @{}
        foreach ($path in $protected) { $before[$path] = Get-TestFileDigest $path }
        $receipt = if ($UseBuild) { Invoke-ProjectInstall -Root $candidateRoot -VerifyKimi:$VerifyKimi } else { Invoke-ProjectInstall -Root $candidateRoot -Files $payload -VerifyKimi:$VerifyKimi }
        Assert-Install ($receipt.install_result_version -eq 1) 'The install entry did not return its structured receipt.'
        foreach ($path in $protected) {
            Assert-Install ((Get-TestFileDigest $path) -ceq $before[$path]) 'Installation changed a synthetic database, credential or teaching policy.'
        }
        Test-InstallDatabase $dbPath 'check'
        $fake.receipts++
        return $receipt
    }
    function Assert-ProgramHashes([string]$ExeHash, [string]$UiHash) {
        Assert-Install ((Get-TestFileDigest $exe) -ceq $ExeHash -and (Get-TestFileDigest $ui) -ceq $UiHash) 'Installed executable or UI digest differs.'
    }
    $previousAccount = [Environment]::GetEnvironmentVariable('LOCALAPPDATA')
    [Environment]::SetEnvironmentVariable('LOCALAPPDATA', $account)
    try {
        # Fresh install with no policy or user credentials. No implicit remote call.
        $v1Exe = Get-TestFileDigest $sourceExe
        $v1Ui = Get-TestFileDigest $sourceUi
        $fake.failBuild = $true
        $receipt = Invoke-TestInstall -UseBuild -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.phase -eq 'build' -and $receipt.verification.status -eq 'not_run' -and $fake.buildCalls -eq 1) 'Build failure crossed the publication boundary.'
        Assert-InstallCalls @()
        Assert-ProgramHashes 'absent' 'absent'
        $fake.failBuild = $false
        $receipt = Invoke-TestInstall -UseBuild
        Assert-Install ($receipt.exit_code -eq 0 -and $receipt.installation.status -eq 'published' -and $null -eq $receipt.installation.backup) 'Fresh installation receipt is wrong.'
        Assert-Install ($receipt.selected_provider -eq 'kimi' -and $receipt.policy_source -eq 'default_missing' -and $receipt.verification.status -eq 'pending') 'Missing policy did not select pending Kimi.'
        Assert-InstallCalls @()
        Assert-ProgramHashes $v1Exe $v1Ui

        # Upgrade, bounded normal stop, backups and an explicit successful canary.
        Write-TestFile $policyPath '{"protocol_version":1,"provider":"kimi","thinking":null}'
        Write-TestFile $credentialPath 'synthetic credential retained across upgrade and rollback'
        Write-TestFile $sourceExe 'candidate-exe-v2'
        Write-TestFile $sourceUi 'candidate-ui-v2'
        $v2Exe = Get-TestFileDigest $sourceExe
        $v2Ui = Get-TestFileDigest $sourceUi
        $fake.service.running = $true
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 0 -and $receipt.installation.status -eq 'published' -and $receipt.verification.status -eq 'verified' -and $receipt.verification.verifier_exit_code -eq 0) 'Explicit successful canary result was lost.'
        Assert-Install ($receipt.verification.completed -contains 'kimi_remote_no_tool_canary' -and $receipt.verification.pending.Count -eq 0) 'Canary evidence is incorrect.'
        Assert-InstallCalls @('--stop','--verify-kimi')
        Assert-ProgramHashes $v2Exe $v2Ui
        Assert-Install ((Get-TestFileDigest (Join-Path $receipt.installation.backup $payload[0].Relative)) -ceq $v1Exe -and (Get-TestFileDigest (Join-Path $receipt.installation.backup $payload[1].Relative)) -ceq $v1Ui) 'Upgrade backup lost the old binary or UI.'

        # Staging and stop failures precede publication; neither can run a verifier.
        Write-TestFile $sourceExe 'candidate-exe-v3'
        Remove-Item -LiteralPath $sourceUi
        $fake.service.running = $true
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.status -eq 'not_published' -and $receipt.installation.phase -eq 'staging' -and $receipt.verification.status -eq 'not_run' -and $fake.queries -eq 0) 'Missing second source did not fail before stop.'
        Assert-InstallCalls @()
        Assert-ProgramHashes $v2Exe $v2Ui
        Write-TestFile $sourceUi 'candidate-ui-v3'
        $fake.stopExit = 7
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.status -eq 'not_published' -and $receipt.installation.phase -eq 'normal_stop' -and $receipt.verification.status -eq 'not_run') 'Normal-stop refusal was reported as a provider failure.'
        Assert-InstallCalls @('--stop')
        Assert-ProgramHashes $v2Exe $v2Ui
        $fake.service.running = $false
        $fake.stopExit = 0
        $lease = [IO.File]::Open((Join-Path $candidateRoot 'runtime\program-install.lock'), [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        try { $receipt = Invoke-TestInstall -VerifyKimi } finally { $lease.Dispose() }
        Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.phase -eq 'lock' -and $receipt.installation.status -eq 'not_published' -and $fake.queries -eq 0) 'Concurrent install crossed the project lease.'
        Assert-InstallCalls @()
        Assert-ProgramHashes $v2Exe $v2Ui

        # A regular file blocks the second destination's parent on every OS.
        Write-TestFile (Join-Path $candidateRoot 'bin\local-asr') 'ordinary file'
        $payload[1].Relative = 'bin\local-asr\recognizer.py'
        $receipt = Invoke-TestInstall -VerifyKimi
        $payload[1].Relative = 'frontend\dist\index.html'
        Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.status -eq 'rolled_back' -and $receipt.installation.phase -eq 'replace' -and $receipt.verification.status -eq 'not_run') 'Mid-replacement rollback did not reach the receipt.'
        Assert-InstallCalls @()
        Assert-ProgramHashes $v2Exe $v2Ui
        if ($WindowsLocks) {
            $lockedUi = [IO.File]::Open($ui, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
            try { $receipt = Invoke-TestInstall -VerifyKimi } finally { $lockedUi.Dispose() }
            Assert-Install ($receipt.exit_code -eq 1 -and $receipt.installation.status -eq 'rolled_back' -and $receipt.verification.status -eq 'not_run') 'Locking the second target did not roll back the first.'
            Assert-InstallCalls @()
            Assert-ProgramHashes $v2Exe $v2Ui
        }

        # The exact same candidate stays published when only the subsequent verifier fails.
        $fake.verifyExit = 19
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 2 -and $receipt.installation.status -eq 'published' -and $receipt.verification.status -eq 'failed' -and $receipt.verification.verifier_exit_code -eq 19) 'Post-publication verification failure was reported as an installation failure.'
        Assert-Install ($receipt.verification.completed.Count -eq 0 -and $receipt.verification.pending -contains 'kimi_remote_no_tool_canary') 'A failed canary was marked complete.'
        Assert-InstallCalls @('--verify-kimi')
        Assert-ProgramHashes (Get-TestFileDigest $sourceExe) (Get-TestFileDigest $sourceUi)
        $fake.failLaunch = $true
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 2 -and $receipt.installation.status -eq 'published' -and $receipt.verification.reason -eq 'kimi_verifier_process_error' -and $null -eq $receipt.verification.verifier_exit_code) 'Verifier launch failure did not preserve the published result.'
        Assert-InstallCalls @('--verify-kimi')
        $fake.failLaunch = $false

        # The real installer's generated UI tree is swapped as a unit. Old
        # releases may contain extra files and may predate build-manifest.json.
        $originalPayload = $payload
        $uiEntry = [PSCustomObject]@{ Source='target\complete-ui'; Relative='frontend\dist'; UiTree=$true }
        $uiSource = Join-Path $candidateRoot $uiEntry.Source
        $uiDest = Join-Path $candidateRoot $uiEntry.Relative
        $staleUi = Join-Path $uiDest 'assets\retired.js'
        Write-TestFile $staleUi 'old generated asset'
        $staleDigest = Get-TestFileDigest $staleUi
        $oldIndexDigest = Get-TestFileDigest $ui
        Write-TestUiTree $uiSource 'v4'
        $payload = @($uiEntry, $originalPayload[0])
        $receipt = Invoke-TestInstall
        Assert-Install ($receipt.installation.status -eq 'published' -and $receipt.exit_code -eq 0) ('Complete UI tree upgrade failed: ' + $receipt.installation.detail)
        Assert-InstallCalls @()
        Assert-Install ((Get-TestFileDigest $staleUi) -eq 'absent' -and @(Get-PlainUiFiles $uiDest).Count -eq 3) 'Published UI set retained an obsolete asset.'
        $oldTree = Join-Path $receipt.installation.backup $uiEntry.Relative
        Assert-Install ((Get-TestFileDigest (Join-Path $oldTree 'assets\retired.js')) -ceq $staleDigest -and (Get-TestFileDigest (Join-Path $oldTree 'index.html')) -ceq $oldIndexDigest) 'UI upgrade lost the original tree backup.'
        foreach ($relative in @('index.html','assets/tutor_ui.js','build-manifest.json')) {
            Assert-Install ((Get-TestFileDigest (Join-Path $uiDest $relative)) -ceq (Get-TestFileDigest (Join-Path $uiSource $relative))) 'Published UI differs from its candidate.'
        }

        # With the UI already swapped, fail a later ordinary destination. All
        # old assets (including another unlisted file) and the manifest return.
        Write-TestFile $staleUi 'second old generated asset'
        $oldTreeHashes = @{}
        foreach ($relative in @('index.html','assets/tutor_ui.js','build-manifest.json','assets/retired.js')) {
            $oldTreeHashes[$relative] = Get-TestFileDigest (Join-Path $uiDest $relative)
        }
        Write-TestUiTree $uiSource 'v5'
        $payload = @($uiEntry, [PSCustomObject]@{ Source=$originalPayload[0].Source; Relative='bin\local-asr\recognizer.py' })
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.installation.status -eq 'rolled_back' -and $receipt.exit_code -eq 1 -and $receipt.verification.status -eq 'not_run') 'UI tree rollback was not reported.'
        foreach ($relative in $oldTreeHashes.Keys) {
            Assert-Install ((Get-TestFileDigest (Join-Path $uiDest $relative)) -ceq $oldTreeHashes[$relative]) 'Original UI file did not return after rollback.'
        }
        Assert-InstallCalls @()
        $payload = @($uiEntry, $originalPayload[0])
        $assetPath = Join-Path $uiSource 'assets\tutor_ui.js'
        Remove-Item -LiteralPath $assetPath
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.installation.status -eq 'not_published' -and $fake.queries -eq 0) 'Missing manifest asset reached normal stop.'
        Assert-InstallCalls @()
        Write-TestFile $assetPath 'altered after build'
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.installation.status -eq 'not_published' -and $receipt.installation.detail -match 'checksum' -and $fake.queries -eq 0) 'Changed manifest asset reached normal stop.'
        Assert-InstallCalls @()
        Write-TestUiTree $uiSource 'v5'
        $unlisted = Join-Path $uiSource 'unlisted.js'
        Write-TestFile $unlisted 'unlisted build output'
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.installation.status -eq 'not_published' -and $fake.queries -eq 0) 'Unlisted candidate UI file was accepted.'
        Assert-InstallCalls @()
        Remove-Item -LiteralPath $unlisted

        # A link under the old UI must never pull an external directory into a backup.
        $redirect = Join-Path $uiDest 'outside'
        $linkKind = if ($WindowsLocks) { 'Junction' } else { 'SymbolicLink' }
        New-Item -ItemType $linkKind -Path $redirect -Target $account | Out-Null
        try {
            $receipt = Invoke-TestInstall -VerifyKimi
            Assert-Install ($receipt.installation.status -eq 'not_published' -and $fake.queries -eq 0) 'An installed UI reparse point was accepted.'
            Assert-InstallCalls @()
        } finally { [IO.Directory]::Delete($redirect) }
        $payload = @([PSCustomObject]@{ Source=$uiEntry.Source; Relative='runtime\data'; UiTree=$true })
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.installation.status -eq 'not_published' -and $fake.queries -eq 0) 'UI directory replacement reached a non-UI path.'
        Assert-InstallCalls @()
        $payload = $originalPayload

        foreach ($thinking in @('non_thinking','thinking_low')) {
            Write-TestFile $policyPath ('{"protocol_version":1,"provider":"deepseek_flash","thinking":"' + $thinking + '"}')
            if (Test-Path -LiteralPath $credentialPath) { Remove-Item -LiteralPath $credentialPath }
            $receipt = Invoke-TestInstall -VerifyKimi
            Assert-Install ($receipt.exit_code -eq 2 -and $receipt.installation.status -eq 'published' -and $receipt.selected_provider -eq 'deepseek_flash' -and $receipt.thinking -eq $thinking -and $receipt.verification.reason -eq 'credential_missing') 'Missing DeepSeek credential lost the selected arm or publication result.'
            Assert-InstallCalls @()
            Write-TestFile $credentialPath 'synthetic DPAPI fixture only'
            $receipt = Invoke-TestInstall -VerifyKimi
            Assert-Install ($receipt.exit_code -eq 0 -and $receipt.verification.status -eq 'pending' -and $receipt.verification.completed -contains 'credential_file_present' -and $receipt.verification.pending -contains 'deepseek_dpapi_preflight' -and $receipt.verification.pending -contains 'deepseek_remote_inference') 'Credential file presence was promoted to real model verification.'
            Assert-InstallCalls @()
        }
        Write-TestFile $credentialPath ''
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.selected_provider -eq 'deepseek_flash' -and $receipt.verification.status -eq 'blocked' -and $receipt.verification.reason -eq 'credential_file_size_invalid') 'An empty synthetic credential was accepted.'
        Assert-InstallCalls @()
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', $null)
        try { $receipt = Invoke-TestInstall -VerifyKimi } finally { [Environment]::SetEnvironmentVariable('LOCALAPPDATA', $account) }
        Assert-Install ($receipt.selected_provider -eq 'deepseek_flash' -and $receipt.verification.reason -eq 'credential_directory_unavailable') 'Unavailable credential directory lost the selected provider.'
        Assert-InstallCalls @()
        Write-TestFile $policyPath '{"protocol_version":1,"provider":"qwen_omni"}'
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 2 -and $receipt.selected_provider -eq 'qwen_omni' -and $receipt.verification.unavailable_files.Count -eq 11) 'Missing Omni files were not reported.'
        Assert-InstallCalls @()
        foreach ($relative in $receipt.verification.unavailable_files) { Write-TestFile (Join-Path $candidateRoot $relative) 'synthetic prerequisite only' }
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.exit_code -eq 0 -and $receipt.verification.status -eq 'pending' -and $receipt.verification.pending -contains 'omni_model_health_and_warmup' -and $receipt.verification.pending -contains 'omni_local_inference') 'Omni file presence was promoted to real inference.'
        Assert-InstallCalls @()

        foreach ($invalid in @(
            '{"protocol_version":2,"provider":"kimi"}', '{"protocol_version":"1","provider":"kimi"}',
            '{"protocol_version":1.0,"provider":"kimi"}', '{"protocol_version":true,"provider":"kimi"}',
            '{"protocol_version":1,"provider":"KIMI"}', '{"protocol_version":1,"provider":"deepseek_flash"}',
            '{"protocol_version":1,"provider":"deepseek_flash","thinking":"high"}', '{"protocol_version":1,"provider":"qwen_omni","thinking":"thinking_low"}',
            '{"protocol_version":1,"provider":"kimi","extra":"PRIVATE_CANARY"}', '{"protocol_version":1,"Provider":"kimi"}',
            '{"protocol_version":1,"provider":"qwen_omni","provider":"kimi"}', '{"protocol_version":1,"provider":"kimi",}',
            '{"protocol_version":1,"provider":"kimi"} trailing', '[{"protocol_version":1,"provider":"kimi"}]', 'null', '{}'
        )) {
            Write-TestFile $policyPath $invalid
            $receipt = Invoke-TestInstall -VerifyKimi
            Assert-Install ($receipt.exit_code -eq 2 -and $receipt.installation.status -eq 'published' -and $receipt.selected_provider -eq 'invalid' -and $receipt.verification.reason -eq 'foreground_policy_invalid') 'Invalid policy silently selected a provider.'
            Assert-Install (($receipt | ConvertTo-Json -Depth 5) -notmatch 'PRIVATE_CANARY') 'Receipt leaked raw policy data.'
            Assert-InstallCalls @()
        }
        $valid = '{"provider":"\u006bimi","protocol_version":1}'
        Write-TestFile $policyPath ($valid.PadRight(2048))
        $receipt = Invoke-TestInstall
        Assert-Install ($receipt.selected_provider -eq 'kimi' -and $receipt.policy_source -eq 'policy_file' -and $receipt.verification.status -eq 'pending') 'Valid escaped, reordered or at-limit JSON was rejected.'
        Assert-InstallCalls @()
        Write-TestFile $policyPath ($valid.PadRight(2049))
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.selected_provider -eq 'invalid' -and $receipt.verification.reason -eq 'foreground_policy_too_large') 'Oversize policy did not block verification.'
        Assert-InstallCalls @()
        [IO.File]::WriteAllBytes($policyPath, [byte[]](0xFF,0xFE))
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.selected_provider -eq 'invalid' -and $receipt.verification.reason -eq 'foreground_policy_invalid') 'Invalid UTF-8 was accepted.'
        Assert-InstallCalls @()
        Write-TestFile $policyPath '[1,"qwen_omni",null]'
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.selected_provider -eq 'qwen_omni' -and $receipt.verification.status -eq 'pending') 'Serde positional policy changed selection.'
        Assert-InstallCalls @()
        Remove-Item -LiteralPath $policyPath
        [IO.Directory]::CreateDirectory($policyPath) | Out-Null
        $receipt = Invoke-TestInstall -VerifyKimi
        Assert-Install ($receipt.selected_provider -eq 'invalid' -and $receipt.verification.reason -eq 'foreground_policy_read_failed') 'An unreadable policy was treated as a missing policy.'
        Assert-InstallCalls @()
        Write-Host ("PASS {0} install receipts using synthetic SQLite, retained policy and credential digests, and recorded child commands." -f $fake.receipts)
    } finally {
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', $previousAccount)
    }
}

function Test-TeachingAssetTransaction([string]$Fixture) {
    $source = Split-Path -Parent $PSScriptRoot
    $files = @()
    $old = @{}
    $assets = @(Get-TeachingRuntimeFiles)
    $expectedTeachingFiles = @(
        'prompts/tutor-agent.md',
        'prompts/tutor_core.md',
        'implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json',
        'scripts/senior-teacher-session.py',
        'scripts/validation/c_teaching_permission.py',
        'Parent-Tutor.cmd'
    )
    $different = @(Compare-Object -CaseSensitive $expectedTeachingFiles @($assets.Relative))
    Assert-Install ($different.Count -eq 0) 'Expected the reviewed teaching files and local parent controls.'
    foreach ($asset in $assets) {
        $relative = $asset.Relative
        $from = 'inputs/program-files/' + $relative
        $incoming = Get-ProjectPath $Fixture $from
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($incoming)) | Out-Null
        [IO.File]::Copy((Get-ProjectPath $source $asset.Source), $incoming)
        $files += [PSCustomObject]@{ Source=$from; Relative=$relative; Hash=(Get-TestFileDigest $incoming) }
        if ($old.Count -lt 2) {
            $before = Get-ProjectPath $Fixture $relative
            Write-TestFile $before ('old-' + $relative)
            $old[$relative] = Get-TestFileDigest $before
        }
    }
    $custom = Get-ProjectPath $Fixture 'prompts/custom.md'
    Write-TestFile $custom 'operator-owned extra file'
    $customPin = Get-TestFileDigest $custom
    Write-TestFile (Get-ProjectPath $Fixture 'bin/local-asr') 'regular file blocks a later publish'
    $late = [PSCustomObject]@{Source=$files[0].Source;Relative='bin/local-asr/recognizer.py'}
    $failed = $false
    try { Publish-ProjectFiles $Fixture ($files + @($late)) | Out-Null }
    catch {
        if ($_.Exception.Data['install_status'] -ne 'rolled_back') { throw }
        $failed = $true
    }
    Assert-Install $failed 'Expected the late fault to revert the teaching assets.'
    foreach ($asset in $assets) {
        $target = Get-ProjectPath $Fixture $asset.Relative
        if ($old.ContainsKey($asset.Relative)) {
            Assert-Install ((Get-TestFileDigest $target) -ceq $old[$asset.Relative]) 'Rollback lost an earlier teaching asset.'
        } else { Assert-Install (-not (Test-Path -LiteralPath $target)) 'Rollback left a newly added teaching asset.' }
    }
    Assert-Install (-not (Test-Path -LiteralPath (Join-Path $Fixture 'implementation-package'))) 'Rollback left a program directory which was absent before the transaction.'
    $backup = Publish-ProjectFiles $Fixture $files
    foreach ($file in $files) {
        Assert-Install ((Get-TestFileDigest (Get-ProjectPath $Fixture $file.Relative)) -ceq $file.Hash) 'Teaching asset differs after publish.'
        if ($old.ContainsKey($file.Relative)) {
            Assert-Install ((Get-TestFileDigest (Get-ProjectPath $backup $file.Relative)) -ceq $old[$file.Relative]) 'Previous teaching asset missing from backup.'
        }
    }
    $unreviewed = [PSCustomObject]@{ Source=$files[0].Source; Relative='prompts/custom.md' }
    $rejected = $false
    try { Publish-ProjectFiles $Fixture @($unreviewed) | Out-Null } catch { $rejected = $true }
    Assert-Install ($rejected -and (Get-TestFileDigest $custom) -ceq $customPin) 'An unlisted custom prompt entered the publication.'
}

# Leave room for the schema's directory and the transaction's backup name on
# Windows PowerShell. The fixture still exercises spaces and exclusive creation.
$taskTestRoot = Join-Path ([IO.Path]::GetTempPath()) ('ai test ' + [Guid]::NewGuid().ToString('N').Substring(0,12))
New-Item -ItemType Directory -Path $taskTestRoot | Out-Null
try {
    $v2Ui = Join-Path $taskTestRoot 'version 2 development UI'
    Write-TestUiTree $v2Ui 'development'
    $v2Manifest = Join-Path $v2Ui 'build-manifest.json'
    $v2Json = Get-Content -LiteralPath $v2Manifest -Raw | ConvertFrom-Json
    $v2Json.schema_version = 2
    $v2Json | Add-Member NoteProperty build_mode 'development'
    $v2Json | Add-Member NoteProperty git $null
    $v2Json | Add-Member NoteProperty source_inputs @{kind='build_source_inputs'}
    $v2Json | Add-Member NoteProperty tools @{fixture='UI reader metadata shape only'}
    Write-TestFile $v2Manifest ($v2Json | ConvertTo-Json -Depth 5)
    Assert-Install (@(Get-InstallUiInventory $v2Ui (Get-TestFileDigest $v2Manifest)).Count -eq 3) 'Source-distribution development UI lost v2 compatibility.'
    $v2Json.build_mode = 'release'
    Write-TestFile $v2Manifest ($v2Json | ConvertTo-Json -Depth 5)
    $rejected = $false
    try { Get-InstallUiInventory $v2Ui | Out-Null } catch { $rejected=$true }
    Assert-Install $rejected 'A version 2 release UI requires a Git build record.'
    Test-TeachingAssetTransaction (Join-Path $taskTestRoot 'cold teaching install')
    $taskWindowsLocks = [IO.Path]::DirectorySeparatorChar -eq '\'
    $fixturePython = (Get-Command -Name python,python3 -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if (-not $fixturePython) { throw 'Install Python 3 with its standard sqlite3 module to run installation fixtures.' }
    Test-InstallationReceipt $taskTestRoot $taskWindowsLocks
    $taskOwned = Join-Path $taskTestRoot 'bin\ai-tutor.exe'
    $taskForeign = Join-Path $taskTestRoot 'other\ai-tutor.exe'
    $taskInstances = @(Get-ProjectInstances $taskTestRoot -Candidates @([PSCustomObject]@{Id=1;Path=$taskOwned},[PSCustomObject]@{Id=2;Path=$taskForeign}))
    Assert-Install ($taskInstances.Count -eq 1 -and $taskInstances[0].Id -eq 1) 'Process ownership must match this exact project executable.'

    $rejected = $false
    try { Get-ProjectInstances $taskTestRoot -Candidates @([PSCustomObject]@{Id=3;Path=$null}) | Out-Null }
    catch { $rejected=$true }
    Assert-Install $rejected 'An unreadable executable path must block ownership-sensitive work.'
    & {
        function Get-NetTCPConnection { [PSCustomObject]@{LocalAddress='127.0.0.1'; OwningProcess=902} }
        $rejected = $false
        try { Assert-InstallListenerOwner ([PSCustomObject]@{pid=901;port=9021;token='fixture'}) 901 } catch { $rejected=$true }
        Assert-Install $rejected 'A foreign loopback listener was accepted as the verified shutdown owner.'
    }
    foreach ($privatePath in @('runtime/data/simulator.sqlite3','runtime/teaching-provider-policy.json','models/local.safetensors','AI Tutor/secrets/deepseek.dpapi','prompts/custom.md')) {
        Write-TestFile (Join-Path $taskTestRoot 'inputs/known-file') 'replacement'
        $rejected = $false
        try { Publish-ProjectFiles $taskTestRoot @([PSCustomObject]@{Source='inputs/known-file';Relative=$privatePath}) | Out-Null } catch { $rejected=$true }
        Assert-Install $rejected 'Private data, models and local policy must not be ordinary update destinations.'
    }

    $taskFiles = @()
    foreach ($taskName in @('ai-tutor.exe','ptz-read-probe.exe','tutorctl.exe','ptz-calibrate-probe.exe')) {
        Write-TestFile (Join-Path $taskTestRoot ('target\release\'+$taskName)) ('new-'+$taskName)
        Write-TestFile (Join-Path $taskTestRoot ('bin\'+$taskName)) ('old-'+$taskName)
        $taskFiles += [PSCustomObject]@{Source=('target\release\'+$taskName);Relative=('bin\'+$taskName)}
    }
    $taskSpeechFiles = @(Get-LocalSpeechProgramFiles)
    Assert-Install ($taskSpeechFiles.Count -eq 8) 'The managed voice bundle must contain eight reviewed program assets.'
    foreach ($taskFile in $taskSpeechFiles) {
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Source) ('new-'+(Split-Path $taskFile.Relative -Leaf))
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Relative) ('old-'+(Split-Path $taskFile.Relative -Leaf))
    }
    $taskFiles += $taskSpeechFiles
    $taskAsrFiles = @(Get-LocalAsrProgramFiles)
    Assert-Install ($taskAsrFiles.Count -eq 3) 'The managed recognition bundle must contain three reviewed program assets.'
    $taskAsrNames = @('managed_asr.py','asr_service.py','recognizer.py')
    for ($taskIndex=0; $taskIndex -lt $taskAsrNames.Count; $taskIndex++) {
        $taskFile = $taskAsrFiles[$taskIndex]
        $taskName = $taskAsrNames[$taskIndex]
        Assert-Install ($taskFile.Source -eq ('scripts\speech-service\'+$taskName) -and $taskFile.Relative -eq ('bin\local-asr\'+$taskName)) 'Recognition program paths differ from the runtime bundle contract.'
        Assert-Install (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) $taskFile.Source) -PathType Leaf) 'A real recognition program source is missing.'
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Source) ('new-'+$taskName)
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Relative) ('old-'+$taskName)
    }
    $taskFiles += $taskAsrFiles
    $taskFinalAsrFiles = @(Get-FinalAsrProgramFiles)
    Assert-Install ($taskFinalAsrFiles.Count -eq 6) 'The precise transcription bundle needs six program/manifest files.'
    foreach ($taskFile in $taskFinalAsrFiles) {
        Assert-Install (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) $taskFile.Source) -PathType Leaf) 'A precise transcription source is missing.'
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Source) ('new-'+(Split-Path $taskFile.Relative -Leaf))
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Relative) ('old-'+(Split-Path $taskFile.Relative -Leaf))
    }
    $taskFiles += $taskFinalAsrFiles
    $taskMemoryFiles = @(Get-LocalMemoryProgramFiles)
    Assert-Install ($taskMemoryFiles.Count -eq 2) 'The semantic retrieval bundle needs two program files.'
    $taskMemoryNames = @('managed_embedding.py','embedding_worker.py')
    for ($taskIndex=0; $taskIndex -lt $taskMemoryNames.Count; $taskIndex++) {
        $taskFile = $taskMemoryFiles[$taskIndex]
        $taskName = $taskMemoryNames[$taskIndex]
        Assert-Install ($taskFile.Source -eq ('scripts\local-memory\'+$taskName) -and $taskFile.Relative -eq ('bin\local-memory\'+$taskName)) 'Semantic retrieval program paths differ from the runtime bundle contract.'
        Assert-Install (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) $taskFile.Source) -PathType Leaf) 'A real semantic retrieval program source is missing.'
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Source) ('new-'+$taskName)
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Relative) ('old-'+$taskName)
    }
    $taskFiles += $taskMemoryFiles
    $taskOmniFiles = @(Get-OmniProgramFiles)
    Assert-Install ($taskOmniFiles.Count -eq 9 -and @(Get-OmniProgramFiles -Version 1).Count -eq 5) 'Omni requires five service modules and four pinned vendor files.'
    foreach ($taskFile in $taskOmniFiles) {
        $taskName = Split-Path $taskFile.Relative -Leaf
        Assert-Install (Test-ManagedProgramDestination $taskFile.Relative.Replace('\','/')) 'Omni destination differs from the runtime contract.'
        Assert-Install (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) $taskFile.Source) -PathType Leaf) 'An Omni source is missing.'
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Source) ('new-'+$taskName)
        Write-TestFile (Join-Path $taskTestRoot $taskFile.Relative) ('old-'+$taskName)
    }
    Assert-Install (-not (Test-ManagedProgramDestination 'bin/omni-service/vendor/unreviewed.py')) 'Unreviewed nested Omni files must be rejected.'
    Assert-Install (-not (Test-ManagedProgramDestination 'bin/omni-service/vendor/../engine.py')) 'Nested traversal must be rejected.'
    $taskFiles += $taskOmniFiles
    Write-TestFile (Join-Path $taskTestRoot 'target\test-ui\index.html') 'new-ui'
    Write-TestFile (Join-Path $taskTestRoot 'frontend\dist\index.html') 'old-ui'
    $taskBundleDb = Join-Path $taskTestRoot 'runtime\data\simulator.sqlite3'
    Test-InstallDatabase $taskBundleDb 'seed'
    $taskBundleDbDigest = Get-TestFileDigest $taskBundleDb
    $taskRetained = @('runtime\speech-cosy\api-key','runtime\speech-gpu\omni-api-key','runtime\speech-gpu\omni-env-path.txt','runtime\local-speech-policy.json','runtime\tts-references.json','models\speech\model.safetensors','runtime\local-asr-policy.json','runtime\speech-service.json','runtime\speech-asr-venv\Scripts\python.exe','models\speech\sherpa-onnx-streaming-zipformer-bilingual-zh-en-2023-02-20\encoder.onnx')
    $taskRetained += @('runtime\gpu-resource-policy.json','runtime\local-final-asr-policy.json')
    $taskRetained += @('runtime\local-memory-policy.json','models\memory\bge-m3\pytorch_model.bin')
    foreach ($taskRelative in $taskRetained) { Write-TestFile (Join-Path $taskTestRoot $taskRelative) 'keep-local-dependency' }
    $taskFiles += [PSCustomObject]@{Source='target\test-ui\index.html';Relative='frontend\dist\index.html'}
    $taskBackup = Publish-ProjectFiles $taskTestRoot $taskFiles
    Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'New program was not installed.'
    Assert-Install (([IO.File]::ReadAllText((Join-Path $taskBackup 'bin\ai-tutor.exe'))) -eq 'old-ai-tutor.exe') 'Previous program backup is missing.'
    Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot 'bin\ptz-calibrate-probe.exe'))) -eq 'new-ptz-calibrate-probe.exe') 'Calibration tool was not staged and installed.'
    Assert-Install (([IO.File]::ReadAllText((Join-Path $taskBackup 'bin\ptz-calibrate-probe.exe'))) -eq 'old-ptz-calibrate-probe.exe') 'Previous calibration tool backup is missing.'
    Assert-Install (([IO.File]::ReadAllText((Join-Path $taskBackup 'frontend\dist\index.html'))) -eq 'old-ui') 'Previous UI backup is missing.'
    Assert-Install ((Get-TestFileDigest $taskBundleDb) -ceq $taskBundleDbDigest) 'Learning data changed during deployment.'
    Test-InstallDatabase $taskBundleDb 'check'
    foreach ($taskFile in ($taskSpeechFiles + $taskAsrFiles + $taskFinalAsrFiles + $taskMemoryFiles)) {
        $taskName = (Split-Path $taskFile.Relative -Leaf)
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot $taskFile.Relative))) -eq ('new-'+$taskName)) 'A managed speech program asset was not installed.'
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskBackup $taskFile.Relative))) -eq ('old-'+$taskName)) 'A managed speech program asset backup is missing.'
    }
    foreach ($taskRelative in $taskRetained) {
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot $taskRelative))) -eq 'keep-local-dependency') 'A local voice dependency or credential was replaced.'
        Assert-Install (-not (Test-Path -LiteralPath (Join-Path $taskBackup $taskRelative))) 'Local dependencies must not enter program backups.'
    }

    if ($taskWindowsLocks) {
        # Lock the second installed file. The first file has already moved when this fails.
        $taskLocked = [IO.File]::Open((Join-Path $taskTestRoot 'bin\ptz-read-probe.exe'),[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        $taskRejected = $false
        try {
            Write-TestFile (Join-Path $taskTestRoot 'target\release\ai-tutor.exe') 'second-update'
            try { Publish-ProjectFiles $taskTestRoot $taskFiles | Out-Null } catch { $taskRejected = $true }
        } finally { $taskLocked.Dispose() }
        Assert-Install $taskRejected 'A locked program should abort deployment.'
        Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'Failed deployment did not restore the first program.'
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot 'bin\ptz-calibrate-probe.exe'))) -eq 'new-ptz-calibrate-probe.exe') 'Failed deployment changed the calibration tool.'
        Assert-Install ((Get-TestFileDigest $taskBundleDb) -ceq $taskBundleDbDigest) 'Failed deployment changed learning data.'
        Test-InstallDatabase $taskBundleDb 'check'

        # Fail in the voice bundle after binaries and earlier voice assets moved.
        $taskLocked = [IO.File]::Open((Join-Path $taskTestRoot 'bin\local-speech\start_cosy_omni.sh'),[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        $taskRejected = $false
        try {
            Write-TestFile (Join-Path $taskTestRoot 'scripts\speech-lab\managed_tts.py') 'changed-wrapper'
            try { Publish-ProjectFiles $taskTestRoot $taskFiles | Out-Null } catch { $taskRejected = $true }
        } finally { $taskLocked.Dispose() }
        Assert-Install $taskRejected 'A locked voice asset should abort the whole deployment.'
        Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'Voice bundle failure did not restore the program.'
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot 'bin\local-speech\managed_tts.py'))) -eq 'new-managed_tts.py') 'Voice bundle failure did not restore an earlier asset.'

        # Recognition files share the same transaction with native binaries and TTS.
        $taskLocked = [IO.File]::Open((Join-Path $taskTestRoot 'bin\local-asr\recognizer.py'),[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
        $taskRejected = $false
        try {
            Write-TestFile (Join-Path $taskTestRoot 'scripts\speech-service\managed_asr.py') 'changed-asr-wrapper'
            try { Publish-ProjectFiles $taskTestRoot $taskFiles | Out-Null } catch { $taskRejected = $true }
        } finally { $taskLocked.Dispose() }
        Assert-Install $taskRejected 'A locked recognition asset should abort the whole deployment.'
        Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'Recognition failure did not restore the program.'
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot 'bin\local-speech\managed_tts.py'))) -eq 'new-managed_tts.py') 'Recognition failure did not restore the voice bundle.'
        foreach ($taskFile in $taskAsrFiles) {
            Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot $taskFile.Relative))) -eq ('new-'+(Split-Path $taskFile.Relative -Leaf))) 'Recognition failure did not restore an earlier recognition asset.'
        }
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot 'frontend\dist\index.html'))) -eq 'new-ui') 'Recognition failure changed the installed UI.'
        Write-Host 'PASS four Windows locked-target transaction checks.'
    } else {
        Write-Host 'WAIT_ENV Windows file-sharing semantics: four locked-target cases (UI, second executable, voice and recognition). Run this same script on Windows.'
    }

    $taskGate = [PSCustomObject]@{Called=$false;AllStaged=$false}
    $taskRejected=$false
    try {
        Publish-ProjectFiles $taskTestRoot $taskFiles -BeforeReplace {
            $taskGate.Called=$true
            $taskGate.AllStaged=(@($taskEntries | Where-Object { -not (Test-Path -LiteralPath $_.Staged -PathType Leaf) }).Count -eq 0)
            throw 'Simulated normal-stop refusal; no actual process was contacted.'
        } | Out-Null
    } catch { $taskRejected=$true }
    Assert-Install ($taskRejected -and $taskGate.Called -and $taskGate.AllStaged) 'Stop gate did not run after all staged copies were ready.'
    Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'A failed normal-stop gate changed the installed program.'

    $taskRejected=$false
    try { Publish-ProjectFiles $taskTestRoot @([PSCustomObject]@{Source='target\release\ai-tutor.exe';Relative='..\outside.exe'}) | Out-Null } catch { $taskRejected=$true }
    Assert-Install $taskRejected 'An update path outside the project was accepted.'
    $taskRejected=$false
    try { Publish-ProjectFiles $taskTestRoot @([PSCustomObject]@{Source='target\missing.exe';Relative='bin\ai-tutor.exe'}) | Out-Null } catch { $taskRejected=$true }
    Assert-Install $taskRejected 'A missing build output was accepted.'
    Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'Preflight failure changed the installed program.'

    foreach ($taskFile in ($taskAsrFiles + $taskMemoryFiles)) {
        $taskSource = Join-Path $taskTestRoot $taskFile.Source
        $taskOriginal = [IO.File]::ReadAllText($taskSource)
        Remove-Item -LiteralPath $taskSource
        $taskGate.Called=$false
        $taskRejected=$false
        try {
            try { Publish-ProjectFiles $taskTestRoot $taskFiles -BeforeReplace { $taskGate.Called=$true } | Out-Null } catch { $taskRejected=$true }
            Assert-Install ($taskRejected -and -not $taskGate.Called) 'Each missing managed program asset must fail before asking the current service to stop.'
            Assert-Install (([IO.File]::ReadAllText($taskOwned)) -eq 'new-ai-tutor.exe') 'Recognition preflight failure changed the installed program.'
        } finally { Write-TestFile $taskSource $taskOriginal }
    }

    Remove-Item -LiteralPath (Join-Path $taskTestRoot 'scripts\speech-lab\tts_gpu_lease.sh')
    $taskGate.Called=$false
    $taskRejected=$false
    try { Publish-ProjectFiles $taskTestRoot $taskFiles -BeforeReplace { $taskGate.Called=$true } | Out-Null } catch { $taskRejected=$true }
    Assert-Install ($taskRejected -and -not $taskGate.Called) 'Missing voice assets must fail before asking the current service to stop.'

    # The transport and wait share one absolute shutdown deadline.
    & {
        $service = [PSCustomObject]@{Id=777;Budget=0}
        $service | Add-Member ScriptMethod WaitForExit { param([int]$Milliseconds) $this.Budget=$Milliseconds; return $true }
        $scenario = [PSCustomObject]@{Queries=0;Budget=0;Reject=$false}
        Write-TestFile (Join-Path $taskTestRoot 'runtime/server.json') '{"pid":777,"port":19999,"token":"fixture-token"}'
        function Get-ProjectInstances { $scenario.Queries++; if ($scenario.Queries -eq 1) { $service } }
        function Send-InstallShutdown($Descriptor, [int]$OwnerPid, [DateTime]$Deadline) {
            Assert-Install ($OwnerPid -eq $service.Id -and $Descriptor.port -eq 19999) 'Shutdown must be bound to the verified service.'
            $scenario.Budget = Get-InstallStopBudget $Deadline
            if ($scenario.Reject) { throw 'Synthetic stop request refused.' }
            Start-Sleep -Milliseconds 40
        }
        Stop-ProjectInstances $taskTestRoot
        Assert-Install ($scenario.Budget -gt 45000 -and $scenario.Budget -le 50000) 'Normal shutdown did not receive the bounded managed cleanup budget.'
        Assert-Install ($service.Budget -gt 0 -and $service.Budget -lt $scenario.Budget) 'Shutdown and resource cleanup need one shared deadline.'
        $scenario.Queries=0
        $scenario.Reject=$true
        $service.Budget=0
        $rejected=$false
        try { Stop-ProjectInstances $taskTestRoot } catch { $rejected=$true }
        Assert-Install ($rejected -and $service.Budget -eq 0) 'An unverified shutdown must reject the update without forcing service exit.'
    }
    foreach ($taskRelative in $taskRetained) {
        Assert-Install (([IO.File]::ReadAllText((Join-Path $taskTestRoot $taskRelative))) -eq 'keep-local-dependency') 'A failed update changed a local model, environment, policy or credential.'
    }
    Assert-Install ((Get-TestFileDigest $taskBundleDb) -ceq $taskBundleDbDigest) 'Managed bundle tests changed the synthetic database.'
    Test-InstallDatabase $taskBundleDb 'check'
    Write-Host 'PASS project ownership, staged binary/UI/voice/ASR/retrieval assets, exact bundle paths, dependency retention, missing files before stop, shared bounded stop deadline and path guards.'
} finally {
    $taskResolved = [IO.Path]::GetFullPath($taskTestRoot)
    $taskSeparator = [IO.Path]::DirectorySeparatorChar
    $taskTempBase = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd($taskSeparator) + $taskSeparator
    if ([IO.Path]::GetDirectoryName($taskResolved) -ne $taskTempBase.TrimEnd($taskSeparator) -or [IO.Path]::GetFileName($taskResolved) -cnotmatch '^ai test [a-f0-9]{12}$') { throw 'Refusing to clean an unverified test path.' }
    Remove-Item -LiteralPath $taskResolved -Recurse -Force
}

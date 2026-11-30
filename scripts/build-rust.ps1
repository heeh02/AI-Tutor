$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$cargoArguments = $args
# Python or another PowerShell edition may pass its own PSModulePath. Resolve
# the Windows engine's built-ins locally before calling Join-Path or other cmdlets.
foreach ($taskModule in @('Microsoft.PowerShell.Management', 'Microsoft.PowerShell.Utility')) {
    $taskModulePath = [IO.Path]::Combine($PSHOME, 'Modules', $taskModule, ($taskModule + '.psd1'))
    Import-Module -Name $taskModulePath -Scope Local -ErrorAction Stop
}
. (Join-Path $PSScriptRoot 'windows-toolchain.ps1')

$original = @{}
Get-ChildItem Env: | ForEach-Object { $original[$_.Name] = $_.Value }
$compileReceipt = $original['AI_TUTOR_COMPILE_RECEIPT']
$compileOnly = $cargoArguments.Count -gt 0 -and $cargoArguments -cnotcontains '--' -and
    ($cargoArguments[0] -ceq 'build' -or ($cargoArguments[0] -ceq 'test' -and $cargoArguments -ccontains '--no-run'))
$buildInput = $original.Clone()
if ($compileReceipt -and $compileOnly) { $buildInput.VSCMD_SKIP_SENDTELEMETRY = '1' }
$build = Resolve-WindowsCargoEnvironment $buildInput
if ($compileReceipt -and $compileOnly) { $build.VSCMD_SKIP_SENDTELEMETRY = '1' }
$sdk = Find-WindowsBuildFile $build.LIB 'kernel32.lib'
Write-Host "Windows x64 Cargo linker: $($build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER)"
Write-Host "Windows SDK library: $sdk"
$cargoProgram = 'cargo'
if ($build.AI_TUTOR_BUILD_CARGO) {
    $cargoProgram = $build.AI_TUTOR_BUILD_CARGO
    if (![IO.Path]::IsPathRooted($cargoProgram) -or ![IO.File]::Exists($cargoProgram)) {
        throw 'The selected Cargo executable is missing or is not an absolute path.'
    }
}
$changed = @{}
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    foreach ($name in (@($original.Keys) + @($build.Keys) | Select-Object -Unique)) {
        if ($original[$name] -ceq $build[$name]) { continue }
        $changed[$name] = $original[$name]
        [Environment]::SetEnvironmentVariable($name, $build[$name], 'Process')
    }
    if ($compileReceipt -and $compileOnly) {
        $python = $build['AI_TUTOR_COMPILE_PYTHON']
        if (!$python -or ![IO.Path]::IsPathRooted($python) -or ![IO.File]::Exists($python) -or
            ![IO.Path]::IsPathRooted($compileReceipt)) { throw 'Compile evidence requires an absolute Python executable and receipt path.' }
        $cargo = (Get-Command $cargoProgram -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
        $link = Resolve-WindowsProgramFile $build.PATH $build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER
        if (!$link) { throw 'Cannot identify the actual configured linker for compile evidence.' }
        $helper = Join-Path $PSScriptRoot 'validation/release_acceptance.py'
        $arguments = @('-B',$helper,'_windows_compile','--linker',$link,'--report',$compileReceipt,'--',$cargo) + $cargoArguments
        & $python @arguments
    } else {
        & $cargoProgram @cargoArguments
    }
    $cargoExit = $LASTEXITCODE
} finally {
    foreach ($name in $changed.Keys) {
        [Environment]::SetEnvironmentVariable($name, $changed[$name], 'Process')
    }
    Pop-Location
}
exit $cargoExit

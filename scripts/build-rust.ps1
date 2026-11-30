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
$build = Resolve-WindowsCargoEnvironment ($original.Clone())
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
    & $cargoProgram @cargoArguments
    $cargoExit = $LASTEXITCODE
} finally {
    foreach ($name in $changed.Keys) {
        [Environment]::SetEnvironmentVariable($name, $changed[$name], 'Process')
    }
    Pop-Location
}
exit $cargoExit

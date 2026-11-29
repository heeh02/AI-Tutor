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
$build = Resolve-WindowsToolchain ($original.Clone())
$linker = Find-WindowsBuildFile $build.PATH 'link.exe'
$sdk = Find-WindowsBuildFile $build.LIB 'kernel32.lib'
if (!$build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER) {
    $build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $linker
}
Write-Host "Windows x64 Cargo linker: $($build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER)"
Write-Host "Windows SDK library: $sdk"

# Keep an explicitly configured CMake first, otherwise use the VS bundled copy if present.
if ($build.VSINSTALLDIR -and !(Find-WindowsBuildFile $build.PATH 'cmake.exe')) {
    $cmake = Join-Path $build.VSINSTALLDIR 'Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin'
    if ([IO.File]::Exists((Join-Path $cmake 'cmake.exe'))) { $build.PATH = "$cmake;$($build.PATH)" }
}
$build.Remove('WHISPER_DONT_GENERATE_BINDINGS')
$changed = @{}
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    foreach ($name in (@($original.Keys) + @($build.Keys) | Select-Object -Unique)) {
        if ($original[$name] -ceq $build[$name]) { continue }
        $changed[$name] = $original[$name]
        [Environment]::SetEnvironmentVariable($name, $build[$name], 'Process')
    }
    & cargo @cargoArguments
    $cargoExit = $LASTEXITCODE
} finally {
    foreach ($name in $changed.Keys) {
        [Environment]::SetEnvironmentVariable($name, $changed[$name], 'Process')
    }
    Pop-Location
}
exit $cargoExit

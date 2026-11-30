$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
. (Join-Path $PSScriptRoot 'windows-toolchain.ps1')
$wrapper = Join-Path $PSScriptRoot 'build-rust.ps1'
$fixtureRoot = Join-Path ([IO.Path]::GetTempPath()) ("ai tutor " + [char]0x8bfe + [char]0x7a0b + " toolchain " + [guid]::NewGuid().ToString('N'))
$onWindows = [Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT
$testCount = 0
$taskChmod = if (!$onWindows) { (Get-Command chmod -CommandType Application | Select-Object -First 1).Source }

function Assert-Case([bool]$Condition, [string]$Case) {
    if (!$Condition) { throw "FAIL $Case" }
    $script:testCount++
    Write-Host "PASS $Case"
}

function Write-FixtureFile([string]$File, [string]$Content = '') {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($File))
    if ([IO.Path]::GetExtension($File) -in '.bat', '.cmd') { $Content = $Content -replace '\r?\n', "`r`n" }
    [IO.File]::WriteAllText($File, $Content, [Text.UTF8Encoding]::new($false))
}

function New-FixtureInstallation([string]$Root, [string]$VcVersion, [string]$SdkFolder, [string]$SdkVersion) {
    $toolset = Join-Path $Root "VC/Tools/MSVC/$VcVersion"
    $bin = Join-Path $toolset 'bin/Hostx64/x64'
    $sdkRoot = Join-Path $fixtureRoot $SdkFolder
    $include = Join-Path $sdkRoot "Include/$SdkVersion"
    $lib = Join-Path $sdkRoot "Lib/$SdkVersion"
    foreach ($tool in 'link.exe', 'cl.exe') { Write-FixtureFile (Join-Path $bin $tool) }
    Write-FixtureFile (Join-Path $toolset 'include/vcruntime.h')
    Write-FixtureFile (Join-Path $toolset 'lib/x64/libcmt.lib')
    foreach ($header in 'um/Windows.h', 'ucrt/corecrt.h', 'shared/sdkddkver.h') {
        Write-FixtureFile (Join-Path $include $header)
    }
    foreach ($library in 'um/x64/kernel32.lib', 'ucrt/x64/ucrt.lib') {
        Write-FixtureFile (Join-Path $lib $library)
    }
    $tools = Join-Path $Root 'Common7/Tools'
    $batch = @"
@echo off
if /i not "%*"=="-no_logo -arch=amd64 -host_arch=amd64" exit /b 91
if defined VSCMD_ARG_TGT_ARCH exit /b 92
for %%i in ("%~dp0..\..") do set "VSINSTALLDIR=%%~fi"
set "VSCMD_ARG_TGT_ARCH=x64"
set "VCToolsVersion=$VcVersion"
set "WindowsSDKVersion=$SdkVersion"
set "VCToolsInstallDir=%VSINSTALLDIR%\VC\Tools\MSVC\$VcVersion"
set "PATH=%VCToolsInstallDir%\bin\Hostx64\x64;%PATH%"
set "WindowsSdkDir=%F1_TEMP_ROOT%\$($SdkFolder.Replace('/','\'))"
set "INCLUDE=%VCToolsInstallDir%\include;%WindowsSdkDir%\Include\$SdkVersion\um;%WindowsSdkDir%\Include\$SdkVersion\shared;%WindowsSdkDir%\Include\$SdkVersion\ucrt"
set "LIB=%VCToolsInstallDir%\lib\x64;%WindowsSdkDir%\Lib\$SdkVersion\um\x64;%WindowsSdkDir%\Lib\$SdkVersion\ucrt\x64"
exit /b 0
"@
    Write-FixtureFile (Join-Path $tools 'VsDevCmd.bat') $batch
    $fixture = @{
        VSINSTALLDIR = $Root
        VSCMD_ARG_TGT_ARCH = 'x64'
        VCToolsVersion = $VcVersion
        WindowsSDKVersion = $SdkVersion
        PATH = $bin
        LIB = @((Join-Path $toolset 'lib/x64'), (Join-Path $lib 'um/x64'), (Join-Path $lib 'ucrt/x64')) -join ';'
        INCLUDE = @((Join-Path $toolset 'include'), (Join-Path $include 'um'), (Join-Path $include 'shared'), (Join-Path $include 'ucrt')) -join ';'
    }
    $fixtureByTools[$tools] = $fixture
    return $fixture
}

# Replace the external vswhere result with its fixture file. On Windows use the actual
# cmd.exe and temporary VsDevCmd.bat; elsewhere supply that batch's output environment
# and run the real native-process/serialization round trip through the current PowerShell.
$nativeProbe = ${function:Invoke-WindowsToolchainProbe}
$probes = [Collections.Generic.List[string]]::new()
$fixtureByTools = @{}
function Invoke-WindowsToolchainProbe([string]$File, [string]$CommandLine, [hashtable]$Environment, [string]$WorkingDirectory) {
    $probes.Add($File)
    if ([IO.Path]::GetFileName($File) -eq 'vswhere.exe') {
        if (!$CommandLine.Contains('-requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64') -or
            !$CommandLine.Contains('-products *') -or !$CommandLine.Contains('-property installationPath')) {
            throw 'vswhere query did not request installed desktop VC tools.'
        }
        return [IO.File]::ReadAllText($File)
    }
    if ($onWindows) { return (& $nativeProbe @PSBoundParameters) }
    if ($Environment.VSCMD_ARG_TGT_ARCH -or !$CommandLine.Contains('-arch=amd64 -host_arch=amd64') -or
        $CommandLine -notmatch '-EncodedCommand ([A-Za-z0-9+/=]+)"$') { throw 'Unexpected VS setup arguments.' }
    $export = $Matches[1]
    $simulated = $Environment.Clone()
    foreach ($entry in $fixtureByTools[$WorkingDirectory].GetEnumerator()) { $simulated[$entry.Key] = $entry.Value }
    # Unix pwsh prepends its own bin with ':'. Keep that host entry away from
    # the ';'-separated Windows fixture directories.
    $simulated.PATH = "$PSHOME;$($simulated.PATH)"
    return (& $nativeProbe (Join-Path $PSHOME 'pwsh') "-NoProfile -NonInteractive -EncodedCommand $export" $simulated $WorkingDirectory)
}

function Assert-DiscoveryFailure([hashtable]$Environment, [string]$Expected, [string]$Case) {
    $message = ''
    try { $null = Resolve-WindowsToolchain $Environment } catch { $message = $_.Exception.Message }
    if (!$message.Contains($Expected)) { throw "$Case expected '$Expected', received '$message'." }
    Assert-Case $true $Case
}

try {
    $programFiles = Join-Path $fixtureRoot 'Program Files'
    $programFilesX86 = Join-Path $fixtureRoot 'Program Files (x86)'
    $defaultVS = New-FixtureInstallation (Join-Path $programFiles 'Microsoft Visual Studio/2022/BuildTools') '14.40.33812' 'Program Files (x86)/Windows Kits/10' '10.0.22621.0'
    $customVS = New-FixtureInstallation (Join-Path $fixtureRoot 'Custom builds/VS Build Tools') '14.40.33816' 'Custom kits/Desktop SDK' '10.0.22621.9'
    $defaultFinder = Join-Path $programFilesX86 'Microsoft Visual Studio/Installer/vswhere.exe'
    $customFinder = Join-Path $fixtureRoot 'Utilities with spaces/vswhere.exe'
    Write-FixtureFile $defaultFinder $defaultVS.VSINSTALLDIR
    Write-FixtureFile $customFinder $customVS.VSINSTALLDIR
    $clean = @{}
    Get-ChildItem Env: | ForEach-Object { $clean[$_.Name] = $_.Value }
    foreach ($name in 'VSINSTALLDIR', 'VSCMD_ARG_TGT_ARCH', '__VSCMD_PREINIT_PATH') { $clean.Remove($name) }
    $clean['ProgramFiles(x86)'] = $programFilesX86
    $clean.ProgramFiles = $programFiles
    $clean.PATH = ''
    $clean.LIB = ''
    $clean.INCLUDE = ''
    $clean.F1_TEMP_ROOT = $fixtureRoot
    $clean.F1_MULTILINE = "first=one`nsecond=two"
    $clean.F1_TIMESTAMP = '2026-11-29T10:00:10.000Z'
    if (!$onWindows) { $clean.SystemRoot = Join-Path $fixtureRoot 'Windows' }

    $found = Resolve-WindowsToolchain $customVS
    Assert-Case ($found.PATH -eq $customVS.PATH -and $probes.Count -eq 0) 'Valid x64 developer environment skips all discovery processes'

    $found = Resolve-WindowsToolchain $clean
    Assert-Case ($probes[0] -eq $defaultFinder -and $found.VCToolsVersion -eq $defaultVS.VCToolsVersion -and
        $found.F1_MULTILINE -ceq $clean.F1_MULTILINE -and $found.F1_TIMESTAMP -is [string] -and
        $found.F1_TIMESTAMP -ceq $clean.F1_TIMESTAMP -and $found.PSModulePath -ceq $clean.PSModulePath
    ) 'Default Installer location, MSVC/SDK paths and exact caller environment strings'

    $custom = $clean.Clone()
    $custom['ProgramFiles(x86)'] = $fixtureRoot
    $custom.PATH = [IO.Path]::GetDirectoryName($customFinder)
    $custom.VSCMD_ARG_TGT_ARCH = 'x86'
    $probes.Clear()
    $found = Resolve-WindowsToolchain $custom
    Assert-Case ($probes[0] -eq $customFinder -and $found.VSCMD_ARG_TGT_ARCH -eq 'x64' -and
        $found.VCToolsVersion -eq $customVS.VCToolsVersion -and $found.WindowsSDKVersion -eq $customVS.WindowsSDKVersion) 'x86 prompt switches to a custom VS location and different VC/SDK patches'

    # Real PE metadata from this engine's .NET assembly supplies versions for
    # fixture compiler/linker files. No Windows compiler is run by this test.
    $pe = [System.Numerics.BigInteger].Assembly.Location
    foreach ($name in 'cl.exe','link.exe') { [IO.File]::Copy($pe,(Join-Path $customVS.PATH $name),$true) }
    $cmake = Join-Path $customVS.VSINSTALLDIR 'Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe'
    Write-FixtureFile $cmake 'synthetic cmake file'
    $evidence = Get-WindowsNativeBuildTools $customVS
    Assert-Case ($evidence.windows_sdk.version -ceq '10.0.22621.9' -and $evidence.cmake.path -ceq $cmake -and
        $evidence.msvc_cl.version -match '^\d+\.\d+\.\d+\.\d+$' -and $evidence.msvc_link.path -ceq (Join-Path $customVS.PATH 'link.exe')
    ) 'Candidate evidence identifies selected PE versions, actual SDK marker and VS-bundled CMake under Unicode paths'
    # VsDevCmd on windows-2022 supplies doubled internal separators around Lib and um.
    $runnerEnv = $customVS.Clone()
    $separator = [string][IO.Path]::DirectorySeparatorChar
    foreach ($part in 'Lib','um') {
        $runnerEnv.LIB = $runnerEnv.LIB.Replace($separator + $part + $separator, $separator + $separator + $part + $separator)
    }
    $runnerEnv.WindowsSDKVersion = '10.0.99999.0'
    $runnerEvidence = Get-WindowsNativeBuildTools $runnerEnv
    Assert-Case ($runnerEvidence.windows_sdk.version -ceq '10.0.22621.9' -and
        $runnerEvidence.windows_sdk.path -ceq $evidence.windows_sdk.path
    ) 'Hosted VsDevCmd search entries with doubled separators identify the same SDK file and version'
    $customCMake = Join-Path $fixtureRoot 'Compiler tools/cmake.exe'
    Write-FixtureFile $customCMake 'configured CMake'
    $override = $customVS.Clone()
    $override['CMAKE_x86_64-pc-windows-msvc'] = $customCMake
    $override.HOST_CMAKE = 'missing.exe'
    $override.CMAKE = 'another-missing.exe'
    $chosenEvidence = Get-WindowsNativeBuildTools $override
    Assert-Case ($chosenEvidence.cmake.path -ceq $customCMake) 'Native target-specific CMake takes precedence over generic and host overrides'
    [IO.File]::Delete($cmake)  # Restore the single-directory PATH fixture for the Unix host's native process test.

    $shadow = $customVS.Clone()
    $shadow.Remove('VSINSTALLDIR')
    $x86Bin = Join-Path $fixtureRoot 'VC/bin/Hostx64/x86'
    Write-FixtureFile (Join-Path $x86Bin 'link.exe')
    $shadow.PATH = "$x86Bin;$($customVS.PATH)"
    Assert-DiscoveryFailure $shadow 'x64-targeting MSVC link.exe' 'x86 linker ahead of x64 is rejected even with x64 shell marker'
    $shadow.PATH = $customVS.PATH
    $x86Lib = Join-Path $fixtureRoot 'Lib/um/x86'
    Write-FixtureFile (Join-Path $x86Lib 'kernel32.lib')
    $shadow.LIB = "$x86Lib;$($customVS.LIB)"
    Assert-DiscoveryFailure $shadow 'x64 kernel32.lib' 'x86 SDK import library ahead of x64 is rejected'

    # Invoke the actual entry point with a native Cargo substitute in the temporary
    # x64 bin directory. It checks the working directory, environment and argv, then fails.
    if ($onWindows) {
        Write-FixtureFile (Join-Path $customVS.PATH 'cargo.cmd') @'
@echo off
if not exist "Cargo.toml" exit /b 81
if defined WHISPER_DONT_GENERATE_BINDINGS exit /b 82
if "%~1"=="--version" (
    if not "%~2"=="" exit /b 85
    if not "%PSModulePath%"=="%F1_EXPECT_MODULE_PATH%" exit /b 86
    echo fixture-cargo version response
    exit /b 0
)
if not "%~1/%~2/%~3/%~4/%~5/%~6/%~7"=="test/--locked/--target-dir/fixture dir/--/--nocapture/" exit /b 83
if not "%CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER%"=="%F1_EXPECT_LINKER%" exit /b 84
exit /b 37
'@
    } else {
        $cargo = Join-Path $customVS.PATH 'cargo'
        Write-FixtureFile $cargo @'
#!/bin/sh
[ -f Cargo.toml ] || exit 81
[ -z "${WHISPER_DONT_GENERATE_BINDINGS+x}" ] || exit 82
if [ "$1" = "--version" ]; then
    [ "$#" -eq 1 ] && [ "$PSModulePath" = "$F1_EXPECT_MODULE_PATH" ] || exit 86
    echo 'fixture-cargo version response'
    exit 0
fi
[ "$#" -eq 6 ] && [ "$1/$2/$3/$4/$5/$6" = "test/--locked/--target-dir/fixture dir/--/--nocapture" ] || exit 83
[ "$CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER" = "$F1_EXPECT_LINKER" ] || exit 84
exit 37
'@
        & chmod u+x $cargo
        if ($LASTEXITCODE -ne 0) { throw 'Could not make the fixture cargo executable.' }
    }
    $variables = $customVS.Clone()
    $variables.AI_TUTOR_BUILD_CARGO = $null
    $variables.AI_TUTOR_COMPILE_RECEIPT = $null
    $variables.AI_TUTOR_COMPILE_PYTHON = $null
    $variables.WHISPER_DONT_GENERATE_BINDINGS = 'caller value'
    $variables.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $null
    $variables.F1_EXPECT_LINKER = Find-WindowsBuildFile $customVS.PATH 'link.exe'
    $variables.F1_BUILD_WRAPPER = $wrapper
    $variables.F1_CARGO_BIN = $customVS.PATH
    $variables.F1_EXPECT_MODULE_PATH = Join-Path $fixtureRoot 'other engine modules'
    [void][IO.Directory]::CreateDirectory($variables.F1_EXPECT_MODULE_PATH)
    $saved = @{}
    Push-Location -LiteralPath $fixtureRoot
    try {
        foreach ($name in $variables.Keys) {
            $saved[$name] = [Environment]::GetEnvironmentVariable($name)
            [Environment]::SetEnvironmentVariable($name, $variables[$name])
        }
        $requested = @('test', '--locked', '--target-dir', 'fixture dir', '--', '--nocapture')
        & $wrapper @requested
        Assert-Case ($LASTEXITCODE -eq 37 -and (Get-Location).Path -eq $fixtureRoot -and
            !$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER -and $env:WHISPER_DONT_GENERATE_BINDINGS -ceq 'caller value' -and
            $env:PATH -ceq $variables.PATH) 'Cargo receives selected linker, all arguments and repository cwd; exit 37 and caller state survive'
        # A stand-in for the compile supervisor records its exact arguments and status.
        $env:AI_TUTOR_COMPILE_PYTHON = Join-Path $fixtureRoot 'compiler supervisor.ps1'
        $env:AI_TUTOR_COMPILE_RECEIPT = Join-Path $fixtureRoot 'compiler command.json'
        Write-FixtureFile $env:AI_TUTOR_COMPILE_PYTHON @'
$value = @{arguments=@($args);skip_telemetry=$env:VSCMD_SKIP_SENDTELEMETRY}
[IO.File]::WriteAllText($env:AI_TUTOR_COMPILE_RECEIPT, ($value | ConvertTo-Json -Depth 3))
exit 29
'@
        & $wrapper @requested
        Assert-Case ($LASTEXITCODE -eq 37 -and ![IO.File]::Exists($env:AI_TUTOR_COMPILE_RECEIPT)) 'Compiler receipts cannot turn a test run into a compilation'
        & $wrapper test --locked --no-run
        $compileExit = $LASTEXITCODE
        $observed = ConvertFrom-Json ([IO.File]::ReadAllText($env:AI_TUTOR_COMPILE_RECEIPT))
        $expected = @('-B',(Join-Path $PSScriptRoot 'validation/release_acceptance.py'),'_windows_compile',
            '--linker',$variables.F1_EXPECT_LINKER,'--report',$env:AI_TUTOR_COMPILE_RECEIPT,'--',
            (Get-Command cargo -CommandType Application | Select-Object -First 1).Source,'test','--locked','--no-run')
        Assert-Case ($compileExit -eq 29 -and $observed.skip_telemetry -ceq '1' -and
            ($observed.arguments -join [char]0) -ceq ($expected -join [char]0)) 'Compilation forwards exact Cargo, linker, receipt and command to the owner and returns its status'
        $env:AI_TUTOR_COMPILE_PYTHON = $null
        $env:AI_TUTOR_COMPILE_RECEIPT = $null
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = 'caller linker'
        $env:F1_EXPECT_LINKER = 'caller linker'
        & $wrapper @requested
        Assert-Case ($LASTEXITCODE -eq 37 -and $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER -ceq 'caller linker') 'Explicit Cargo linker override is honored and preserved'
        $chosen = Join-Path $fixtureRoot ('selected cargo ' + [char]0x8bfe)
        [void][IO.Directory]::CreateDirectory($chosen)
        $cargoName = if ($onWindows) { 'cargo.cmd' } else { 'cargo' }
        $env:AI_TUTOR_BUILD_CARGO = Join-Path $chosen $cargoName
        [IO.File]::Copy((Join-Path $customVS.PATH $cargoName),$env:AI_TUTOR_BUILD_CARGO)
        if (!$onWindows) { & $taskChmod u+x $env:AI_TUTOR_BUILD_CARGO }
        # A different Cargo at the head of PATH would exit 91. The selected
        # binary must still receive all of the existing wrapper's arguments.
        $originalCargo = [IO.File]::ReadAllBytes((Join-Path $customVS.PATH $cargoName))
        try {
            $wrong = if ($onWindows) { "@exit /b 91" } else { "#!/bin/sh`nexit 91" }
            Write-FixtureFile (Join-Path $customVS.PATH $cargoName) $wrong
            & $wrapper @requested
            Assert-Case ($LASTEXITCODE -eq 37) 'Explicit observed Cargo binary wins over a different PATH command'
        } finally {
            [IO.File]::WriteAllBytes((Join-Path $customVS.PATH $cargoName),$originalCargo)
            $env:AI_TUTOR_BUILD_CARGO = $null
        }


        # Use the actual Windows PowerShell 5.1 executable even when the test
        # host is pwsh. Set the foreign path inside the fresh engine so its
        # startup normalization cannot conceal the missing built-in modules.
        $engine = if ($onWindows) {
            [IO.Path]::Combine([Environment]::SystemDirectory, 'WindowsPowerShell', 'v1.0', 'powershell.exe')
        } else { [IO.Path]::Combine($PSHOME, 'pwsh') }
        $child = @'
$ErrorActionPreference = 'Stop'
Remove-Module Microsoft.PowerShell.Management,Microsoft.PowerShell.Utility -ErrorAction SilentlyContinue
$env:PSModulePath = $env:F1_EXPECT_MODULE_PATH
$env:PATH = $env:F1_CARGO_BIN
# Newer engines can auto-discover their own built-ins despite the foreign path.
$PSModuleAutoLoadingPreference = 'None'
& $env:F1_BUILD_WRAPPER --version 6>$null
$cargoExit = $LASTEXITCODE
if ($env:PSModulePath -cne $env:F1_EXPECT_MODULE_PATH) { exit 87 }
exit $cargoExit
'@
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($child))
        $response = @(& $engine -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand $encoded)
        if ($LASTEXITCODE -ne 0) { throw "Fresh PowerShell wrapper fixture exited $LASTEXITCODE." }
        Assert-Case ($response -contains 'fixture-cargo version response') 'Fresh PowerShell loads its built-ins and preserves the foreign module path for Cargo and its caller'
    } finally {
        foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
        Pop-Location
    }

    [IO.File]::Delete((Join-Path $defaultVS.PATH 'link.exe'))
    Assert-DiscoveryFailure $clean "$($defaultVS.VSINSTALLDIR): MSVC link.exe is missing" 'VS instance without linker reports link.exe'
    Write-FixtureFile $defaultFinder ($defaultVS.VSINSTALLDIR + "`r`n" + $customVS.VSINSTALLDIR)
    $found = Resolve-WindowsToolchain $clean
    Assert-Case ($found.VCToolsVersion -eq $customVS.VCToolsVersion) 'Continues from incomplete VS installation to a working instance'
    [IO.File]::Delete((Find-WindowsBuildFile $customVS.LIB 'ucrt.lib'))
    Assert-DiscoveryFailure $custom 'ucrt.lib is missing' 'Incomplete Windows SDK reports the missing x64 UCRT library'
    [IO.File]::Delete((Find-WindowsBuildFile $defaultVS.INCLUDE 'Windows.h'))
    Write-FixtureFile (Join-Path $defaultVS.PATH 'link.exe')
    Assert-DiscoveryFailure $clean 'Windows.h is missing' 'Incomplete Windows SDK reports the missing UM header'
    Write-Host "$testCount toolchain fixture checks passed."
} finally {
    if ([IO.Directory]::Exists($fixtureRoot)) { [IO.Directory]::Delete($fixtureRoot, $true) }
}

# Shared by the Cargo entry point and its temporary Visual Studio installation tests.
function Find-WindowsBuildFile([string]$SearchPath, [string]$Name) {
    foreach ($entry in ($SearchPath -split ';')) {
        $directory = $entry.Trim().Trim('"')
        if (!$directory) { continue }
        $file = [IO.Path]::Combine($directory, $Name)
        # VsDevCmd may leave redundant separators inside valid LIB and PATH entries.
        if ([IO.File]::Exists($file)) { return [IO.Path]::GetFullPath($file) }
    }
}

function Get-WindowsToolchainProblem([hashtable]$Environment) {
    if ($Environment.VSCMD_ARG_TGT_ARCH -and $Environment.VSCMD_ARG_TGT_ARCH -notin 'x64', 'amd64') {
        return "Developer shell targets '$($Environment.VSCMD_ARG_TGT_ARCH)'; x64 is required."
    }
    # Check the first match, as the compiler/linker will. An x86 or Git tool can shadow x64.
    foreach ($tool in 'link.exe', 'cl.exe') {
        $file = Find-WindowsBuildFile $Environment.PATH $tool
        if (!$file) { return "MSVC $tool is missing from PATH." }
        if ($file -notmatch '[\\/]bin[\\/]Host(?:x64|x86|arm64)[\\/]x64[\\/][^\\/]+$') {
            return "PATH selects '$file' instead of an x64-targeting MSVC $tool."
        }
    }
    foreach ($library in 'libcmt.lib', 'kernel32.lib', 'ucrt.lib') {
        $file = Find-WindowsBuildFile $Environment.LIB $library
        if (!$file) { return "MSVC/Windows SDK x64 library $library is missing from LIB." }
        if ($file -notmatch '[\\/]x64[\\/][^\\/]+$') {
            return "LIB selects '$file' instead of the x64 $library."
        }
    }
    foreach ($header in 'vcruntime.h', 'Windows.h', 'sdkddkver.h', 'corecrt.h') {
        if (!(Find-WindowsBuildFile $Environment.INCLUDE $header)) {
            return "MSVC/Windows SDK header $header is missing from INCLUDE."
        }
    }
}

function Invoke-WindowsToolchainProbe(
    [string]$File, [string]$CommandLine, [hashtable]$Environment, [string]$WorkingDirectory
) {
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = $File
    $start.Arguments = $CommandLine
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.StandardOutputEncoding = [Text.Encoding]::UTF8
    if ($WorkingDirectory) { $start.WorkingDirectory = $WorkingDirectory }
    $start.EnvironmentVariables.Clear()
    foreach ($name in $Environment.Keys) { $start.EnvironmentVariables[$name] = $Environment[$name] }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $output = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw "$File exited with code $($process.ExitCode)." }
        return $output
    } finally {
        $process.Dispose()
    }
}

function Get-VsDeveloperEnvironment([string]$Installation, [hashtable]$Environment) {
    $tools = Join-Path $Installation 'Common7/Tools'
    if (![IO.File]::Exists((Join-Path $tools 'VsDevCmd.bat'))) { throw 'Common7/Tools/VsDevCmd.bat is missing.' }

    # Initialize each installation in its own process. A stale x86 prompt can carry
    # toolset/SDK selections from another instance. Keep user paths and preferences.
    $inputEnvironment = $Environment.Clone()
    foreach ($name in 'PATH', 'INCLUDE', 'LIB', 'LIBPATH') {
        $previous = $Environment["__VSCMD_PREINIT_$name"]
        if ($previous) { $inputEnvironment[$name] = $previous }
    }
    foreach ($name in $Environment.Keys) {
        if ($name -match '^(?:__VSCMD|VSCMD_|VSINSTALLDIR$|VCINSTALLDIR$|VCTools|VS\d+COMNTOOLS$|VisualStudioVersion$|DevEnvDir$|WindowsSdk|UniversalCRTSdkDir$|UCRTVersion$|Platform$)') {
            $inputEnvironment.Remove($name)
        }
    }
    if ($Environment.ContainsKey('VSCMD_SKIP_SENDTELEMETRY')) {
        $inputEnvironment.VSCMD_SKIP_SENDTELEMETRY = $Environment['VSCMD_SKIP_SENDTELEMETRY']
    }

    # A typed snapshot preserves exact strings (including multiline values). Only
    # fixed arguments reach cmd.exe; the installation path is its working directory.
    $export = '[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); [Console]::Write([Management.Automation.PSSerializer]::Serialize([Environment]::GetEnvironmentVariables()))'
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($export))
    $command = '/d /v:off /s /c "call .\VsDevCmd.bat -no_logo -arch=amd64 -host_arch=amd64 >nul && "%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -EncodedCommand ' + $encoded + '"'
    $cmd = Join-Path $Environment.SystemRoot 'System32/cmd.exe'
    $output = Invoke-WindowsToolchainProbe $cmd $command $inputEnvironment $tools
    try {
        $snapshot = @{} + [Management.Automation.PSSerializer]::Deserialize($output)
    } catch {
        throw 'VsDevCmd.bat did not return a readable environment.'
    }
    # Windows PowerShell can rewrite its own module paths on startup (notably when
    # the caller is pwsh). That is a property of our exporter, not of the VC setup.
    $snapshot.Remove('PSModulePath')
    if ($Environment.ContainsKey('PSModulePath')) { $snapshot.PSModulePath = $Environment.PSModulePath }
    return $snapshot
}

function Resolve-WindowsToolchain([hashtable]$Environment) {
    $problem = Get-WindowsToolchainProblem $Environment
    if (!$problem) { return $Environment }
    $problems = @("Current environment: $problem")
    $roots = @($Environment.VSINSTALLDIR)
    $vswhere = $null
    foreach ($programFiles in $Environment['ProgramFiles(x86)'], $Environment.ProgramFiles) {
        if (!$programFiles) { continue }
        $path = Join-Path $programFiles 'Microsoft Visual Studio/Installer/vswhere.exe'
        if ([IO.File]::Exists($path)) { $vswhere = $path; break }
    }
    if (!$vswhere) { $vswhere = Find-WindowsBuildFile $Environment.PATH 'vswhere.exe' }
    if ($vswhere) {
        try {
            $query = '-sort -prerelease -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath -utf8'
            $output = Invoke-WindowsToolchainProbe $vswhere $query $Environment
            $roots += $output -split '\r?\n'
        } catch {
            $problems += "vswhere: $($_.Exception.Message)"
        }
    } else {
        $problems += 'vswhere.exe was not found in the Visual Studio Installer directory or on PATH.'
    }
    foreach ($root in ($roots | Where-Object { $_ } | Select-Object -Unique)) {
        try {
            $candidate = Get-VsDeveloperEnvironment $root $Environment
            $problem = Get-WindowsToolchainProblem $candidate
            if (!$problem) { return $candidate }
        } catch {
            $problem = $_.Exception.Message
        }
        $problems += "${root}: $problem"
    }
    throw ("No usable x64 MSVC toolchain. Install the Visual Studio C++ x64 build tools and a Windows 10/11 SDK.`n" + ($problems -join "`n"))
}

# Both the real Cargo entry and the evidence collector resolve the same linker
# and CMake search path after Visual Studio initializes its environment.
function Resolve-WindowsCargoEnvironment([hashtable]$Environment) {
    $build = Resolve-WindowsToolchain $Environment
    if (!$build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER) {
        $build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = Find-WindowsBuildFile $build.PATH 'link.exe'
    }
    if ($build.VSINSTALLDIR -and !(Find-WindowsBuildFile $build.PATH 'cmake.exe')) {
        $cmake = Join-Path $build.VSINSTALLDIR 'Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin'
        if ([IO.File]::Exists((Join-Path $cmake 'cmake.exe'))) { $build.PATH = "$cmake;$($build.PATH)" }
    }
    $build.Remove('WHISPER_DONT_GENERATE_BINDINGS')
    return $build
}

function Resolve-WindowsProgramFile([string]$SearchPath, [string]$Name) {
    $forms = @($Name)
    if (![IO.Path]::GetExtension($Name)) { $forms += $Name + '.exe' }
    foreach ($form in $forms) {
        if ([IO.Path]::IsPathRooted($form)) {
            if ([IO.File]::Exists($form)) { return [IO.Path]::GetFullPath($form) }
        } else {
            $hit = Find-WindowsBuildFile $SearchPath $form
            if ($hit) { return $hit }
        }
    }
}

function Get-WindowsNativeBuildTools([hashtable]$Environment) {
    $build = Resolve-WindowsCargoEnvironment ($Environment.Clone())
    $compiler = Find-WindowsBuildFile $build.PATH 'cl.exe'
    $linker = Resolve-WindowsProgramFile $build.PATH $build.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER
    $sdk = Find-WindowsBuildFile $build.LIB 'kernel32.lib'
    if ($sdk -notmatch '[\\/]Lib[\\/](\d+\.\d+\.\d+\.\d+)[\\/]um[\\/]x64[\\/]kernel32\.lib$') {
        throw 'Cannot identify the Windows SDK version from the selected kernel32.lib.'
    }
    $sdkVersion = $Matches[1]
    # Match the locked cmake crate's getenv_target_os order for a native Windows target.
    $cmakeName = 'cmake.exe'
    foreach ($key in 'CMAKE_x86_64-pc-windows-msvc','CMAKE_x86_64_pc_windows_msvc','HOST_CMAKE','CMAKE') {
        if ($build[$key]) { $cmakeName = $build[$key]; break }
    }
    $cmake = Resolve-WindowsProgramFile $build.PATH $cmakeName
    foreach ($item in @(@('MSVC compiler',$compiler),@('target linker',$linker),@('CMake',$cmake))) {
        if (!$item[1] -or ![IO.File]::Exists($item[1])) { throw ('Cannot find the selected '+$item[0]+' for candidate evidence.') }
    }
    $tools = [ordered]@{windows_sdk=@{path=$sdk;version=$sdkVersion};cmake=@{path=$cmake}}
    foreach ($pair in @(@('msvc_cl',$compiler),@('msvc_link',$linker))) {
        $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($pair[1])
        if (!$version.FileVersion) { throw "Cannot read the version of $($pair[0])." }
        $number = @($version.FileMajorPart,$version.FileMinorPart,$version.FileBuildPart,$version.FilePrivatePart) -join '.'
        $tools[$pair[0]] = @{path=$pair[1];version=$number}
    }
    return $tools
}

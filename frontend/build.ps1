param([string]$OutputDirectory, [string]$PythonExecutable, [switch]$Release, [switch]$NativeDevelopment)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2
# Windows PowerShell launched through Python can inherit another edition's
# PSModulePath. Load both in-box modules from this engine before using their
# JSON, filesystem, or assembly commands. The calling process is unchanged.
foreach ($module in @('Microsoft.PowerShell.Management','Microsoft.PowerShell.Utility')) {
    $manifest = [IO.Path]::Combine($PSHOME, 'Modules', $module, ($module + '.psd1'))
    Import-Module -Name $manifest -Scope Local -ErrorAction Stop
}
# The same Python implementation emits version 2 on both platforms. Existing
# installations without Python retain the PowerShell-only development packager.
if ($Release -and $NativeDevelopment) { throw 'Release builds require the version 2 builder.' }
if (-not $NativeDevelopment) {
    $taskPythonNames = if ($PythonExecutable) { @($PythonExecutable) } else { @('python','python3') }
    foreach ($name in $taskPythonNames) {
        $python = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $python) { continue }
        # An uninstalled Windows Store alias is a reparse point and starts an
        # interactive installer when invoked. Allow a real configured interpreter.
        if ($python.Source -match '[\\/]Microsoft[\\/]WindowsApps[\\/]python3?\.exe$' -and
            ([IO.File]::GetAttributes($python.Source) -band [IO.FileAttributes]::ReparsePoint)) { continue }
        $out = if ($OutputDirectory) { $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory) } else { Join-Path $PSScriptRoot 'dist' }
        $arguments = @((Join-Path $PSScriptRoot 'build.py'), '--output', $out)
        if ($Release) { $arguments += '--release' }
        & $python.Source @arguments
        exit $LASTEXITCODE
    }
    if ($Release -or $PythonExecutable) { throw 'The requested Python interpreter is required for a version 2 build.' }
}
Write-Warning 'PowerShell-only development build uses the version 1 byte inventory.'
Add-Type -AssemblyName System.Runtime.Serialization

function Assert-AssetName([string]$Name) {
    foreach ($part in $Name.Split('/')) {
        if ($part -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]*$' -or $part.EndsWith('.') -or
            $part.Contains('..') -or $part.Split('.')[0] -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$') {
            throw "Unsafe asset path: '$Name'"
        }
    }
}

function Assert-PlainPath([string]$Path, [switch]$Directory, [switch]$AllowEmpty) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -ne [bool]$Directory) { throw "Unexpected file type: $Path" }
    if (-not $Directory -and -not $AllowEmpty -and $item.Length -eq 0) { throw "Empty file: $Path" }
    $current = $item.FullName
    while ($current) {
        if ([IO.File]::GetAttributes($current) -band [IO.FileAttributes]::ReparsePoint) {
            throw "Symlink or reparse point: $current"
        }
        $current = [IO.Path]::GetDirectoryName($current)
    }
}

function Read-Inventory([string]$Path) {
    Assert-PlainPath $Path
    $json = [IO.File]::ReadAllText($Path)
    # Windows PowerShell can otherwise keep only the last member of a duplicate JSON key.
    $reader = [Runtime.Serialization.Json.JsonReaderWriterFactory]::CreateJsonReader(
        [Text.Encoding]::UTF8.GetBytes($json), [Xml.XmlDictionaryReaderQuotas]::Max)
    try {
        $xml = New-Object Xml.XmlDocument
        $xml.Load($reader)
        foreach ($obj in $xml.SelectNodes('//*[@type="object"]')) {
            $keys = @{}
            foreach ($child in $obj.ChildNodes) {
                $key = if ($child.HasAttribute('item')) { $child.GetAttribute('item') } else { $child.LocalName }
                if ($keys.ContainsKey($key)) { throw "Duplicate JSON key '$key' in $Path" }
                $keys.Add($key, $true)
            }
        }
    } finally { $reader.Close() }
    $data = ConvertFrom-Json -InputObject $json
    if (($data.schema_version -isnot [int] -and $data.schema_version -isnot [long]) -or
        $data.schema_version -ne 1) { throw "Expected schema_version 1 in $Path" }
    return $data
}

function Get-Sha([string]$Path, [switch]$AllowEmpty) {
    Assert-PlainPath $Path -AllowEmpty:$AllowEmpty
    $stream = [IO.File]::OpenRead($Path)
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','').ToLowerInvariant() }
        finally { $sha.Dispose() }
    } finally { $stream.Dispose() }
}

function Assert-Hash([string]$Name, [string]$Expected, [string]$Actual) {
    if ($Expected -cnotmatch '^[0-9a-f]{64}$' -or $Expected -cne $Actual) {
        throw "SHA-256 mismatch for $Name (expected $Expected, observed $Actual)"
    }
}

function Add-Asset($Inventory, [string]$Name, [string]$Source, [string]$Pin) {
    Assert-AssetName $Name
    if ($Inventory.Contains($Name)) { throw "Duplicate asset path: $Name" }
    if ($Source) {
        Assert-AssetName $Source
        $hash = Get-Sha (Join-Path $taskRoot $Source)
        if ($Pin) { Assert-Hash $Source $Pin $hash }
    } else { $hash = $null }
    $Inventory.Add($Name, [pscustomobject]@{Source=$Source; Hash=$hash})
}

function Get-RendererModules($Policy, [string]$Directory) {
    if ($null -eq $Policy.PSObject.Properties['renderer_modules']) { return }
    $group = $Policy.renderer_modules
    if ($null -eq $group -or @($group.PSObject.Properties.Name).Count -ne 2 -or
        $null -eq $group.PSObject.Properties['entry'] -or $null -eq $group.PSObject.Properties['files']) {
        throw 'Invalid renderer_modules inventory.'
    }
    $entry = $group.entry
    if ($entry -isnot [string] -or $Policy.static -cnotcontains $entry -or
        -not $entry.EndsWith('.js', [StringComparison]::Ordinal) -or $entry.Contains('/') -or
        $group.files -isnot [array] -or -not $group.files.Count) { throw 'Invalid renderer_modules entry or file list.' }
    Assert-AssetName $entry
    $declared = @{}
    foreach ($name in (@($Policy.static) + @($Policy.generated) + @($Policy.companion))) { $declared[$name] = $true }
    foreach ($name in $group.files) {
        if ($name -isnot [string] -or -not $name.EndsWith('.js', [StringComparison]::Ordinal) -or
            $name.Contains('/') -or $declared.ContainsKey($name)) { throw "Invalid or duplicate renderer module: $name" }
        Assert-AssetName $name
        $declared[$name] = $true
    }
    $entryPath = Join-Path $Directory $entry
    Assert-PlainPath $entryPath
    $active = $false
    # Materialize names before the early break. Windows PowerShell can keep a
    # partially consumed .NET directory enumerator open across the stage rename.
    foreach ($item in [IO.Directory]::GetFileSystemEntries($Directory)) {
        if ($group.files -ccontains [IO.Path]::GetFileName($item)) { $active = $true; break }
    }
    if (-not $active) {
        # Skip comments while preserving direct module strings in imports,
        # re-exports and dynamic imports. No JS interpreter is required.
        $tokens = '//[^\r\n]*|/\*[\s\S]*?\*/|\x22(?:\\[\s\S]|[^\x22\\])*\x22|\x27(?:\\[\s\S]|[^\x27\\])*\x27|\x60(?:\\[\s\S]|[^\x60\\])*\x60'
        $source = [IO.File]::ReadAllText($entryPath, [Text.UTF8Encoding]::new($false, $true))
        foreach ($match in [regex]::Matches($source, $tokens)) {
            if ($match.Value.StartsWith('/')) { continue }
            $specifier = $match.Value.Substring(1, $match.Length - 2).Split([char[]]'?#')[0]
            if ($group.files -ccontains $specifier.Split('/')[-1]) { $active = $true; break }
        }
    }
    if ($active) {
        foreach ($name in $group.files) {
            Assert-PlainPath (Join-Path $Directory $name)
            $name
        }
    }
}

function Get-StageHashes([string]$Stage, [string[]]$Names) {
    $files = [ordered]@{}
    $directories = New-Object 'Collections.Generic.Stack[string]'
    $directories.Push($Stage)
    while ($directories.Count) {
        $dir = $directories.Pop()
        foreach ($item in Get-ChildItem -LiteralPath $dir -Force) {
            $relative = $item.FullName.Substring($Stage.Length + 1).Replace('\','/')
            Assert-AssetName $relative
            if ($item.PSIsContainer) {
                Assert-PlainPath $item.FullName -Directory
                $prefix = $relative + '/'
                if (-not @($Names | Where-Object { $_.StartsWith($prefix, [StringComparison]::Ordinal) }).Count) {
                    throw "Extra UI directory: $relative"
                }
                $directories.Push($item.FullName)
            } else {
                if ($Names -cnotcontains $relative -or $files.Contains($relative)) { throw "Unexpected UI file: $relative" }
                $files.Add($relative, (Get-Sha $item.FullName))
            }
        }
    }
    foreach ($name in $Names) {
        if (-not $files.Contains($name)) { throw "Missing UI file: $name" }
    }
    $stream = [IO.File]::OpenRead((Join-Path $Stage 'assets/tutor_ui_bg.wasm'))
    try {
        $header = New-Object byte[] 8
        if ($stream.Read($header, 0, 8) -ne 8 -or [BitConverter]::ToString($header) -cne '00-61-73-6D-01-00-00-00') {
            throw 'Invalid WebAssembly v1 header: assets/tutor_ui_bg.wasm'
        }
    } finally { $stream.Dispose() }
    return $files
}

function Get-CheckoutGit([string]$Root, [string]$Staging) {
    if (-not (Test-Path -LiteralPath (Join-Path $Root '.git')) -or -not (Get-Command git -ErrorAction SilentlyContinue)) {
        return $null
    }
    # Only the repository root has an empty prefix. This also avoids converting
    # non-ASCII Windows paths through Windows PowerShell's console code page.
    $gitPrefix = & git -C $Root rev-parse --show-prefix
    if ($LASTEXITCODE -ne 0 -or $gitPrefix) { throw "Cannot identify Git checkout at $Root" }
    $sha = & git -C $Root rev-parse --verify HEAD
    if ($LASTEXITCODE -ne 0 -or $sha -cnotmatch '^[0-9a-f]{40}$') { throw "Cannot identify Git HEAD at $Root" }
    $gitArguments = @('status','--porcelain=v1','--untracked-files=normal')
    $prefix = $Root + [IO.Path]::DirectorySeparatorChar
    if ($Staging -and $Staging.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        $relative = $Staging.Substring($prefix.Length).Replace('\','/')
        $gitArguments += @('--','.',(':(top,exclude,literal)' + $relative))
    }
    $status = @(& git -C $Root @gitArguments)
    if ($LASTEXITCODE -ne 0) { throw "Cannot determine Git status at $Root" }
    return [ordered]@{sha=$sha; dirty=($status.Count -ne 0)}
}

function Get-DevelopmentInputs([string]$Root, $Assets) {
    # Fallback evidence never claims a compiler provenance version. Still catch
    # changed compiled source, ignored declared models, or config while dirty.
    $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($name in 'Cargo.toml','Cargo.lock','frontend/release_assets.json','models/companion/whale-child.json') {
        [void]$names.Add($name)
    }
    foreach ($asset in $Assets.Values) { if ($asset.Source) { [void]$names.Add($asset.Source) } }
    if ((Test-Path -LiteralPath (Join-Path $Root '.git')) -and (Get-Command git -ErrorAction SilentlyContinue)) {
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = (Get-Command git -CommandType Application | Select-Object -First 1).Source
        $start.Arguments = 'ls-files -z --cached'
        $start.WorkingDirectory = $Root
        $start.UseShellExecute = $false
        $start.RedirectStandardOutput = $true
        $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false,$true)
        $process = [Diagnostics.Process]::Start($start)
        try {
            $list = $process.StandardOutput.ReadToEnd()
            $process.WaitForExit()
            if ($process.ExitCode -ne 0) { throw 'Cannot enumerate tracked build inputs.' }
            foreach ($name in $list.Split([char]0)) { if ($name) { [void]$names.Add($name) } }
        } finally { $process.Dispose() }
    }
    $dirs = [Collections.Generic.Stack[string]]::new()
    foreach ($relative in 'rust','vendor','.cargo','frontend','scripts','configs','prompts','implementation-package/AI_Tutor_Codex_Implementation_Package/schemas') {
        $path = Join-Path $Root $relative
        if ([IO.Directory]::Exists($path)) { $dirs.Push($path) }
    }
    while ($dirs.Count) {
        $dir = $dirs.Pop()
        Assert-PlainPath $dir -Directory
        foreach ($entry in [IO.DirectoryInfo]::new($dir).GetFileSystemInfos()) {
            $name = $entry.FullName.Substring($Root.Length + 1).Replace('\','/')
            if ($entry.Name -in '.git','__pycache__','.pytest_cache','node_modules','.venv','target','dist' -or $name -ceq 'prompts/private') { continue }
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Redirected build input: $name" }
            if ($entry.Attributes -band [IO.FileAttributes]::Directory) { $dirs.Push($entry.FullName) }
            elseif ($entry.Extension -in '.rs','.toml','.lock','.js','.mjs','.html','.css','.svg','.webmanifest','.json','.jinja','.md','.txt','.ps1','.py','.sh','.yaml','.yml','.h','.c','.hpp','.cpp','.cmake','.in','.rc','.s','.inc' -or $entry.Name -in 'config','Makefile') {
                [void]$names.Add($name)
            }
        }
    }
    foreach ($name in 'rust-toolchain','rust-toolchain.toml') {
        if ([IO.File]::Exists((Join-Path $Root $name))) { [void]$names.Add($name) }
    }
    $hashes = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($name in $names) {
        if ($hashes.ContainsKey($name)) { throw "Duplicate build source path: $name" }
        $hashes.Add($name, (Get-Sha (Join-Path $Root $name) -AllowEmpty))
    }
    return $hashes
}

function Publish-Ui([string]$Stage, [string]$OutputPath) {
    $parent = [IO.Path]::GetDirectoryName($OutputPath)
    $name = [IO.Path]::GetFileName($OutputPath)
    $lockPath = Join-Path $parent ('.' + $name + '.publish.lock')
    $backup = Join-Path $parent ('.' + $name + '.previous-' + [guid]::NewGuid().ToString('N'))
    $lock = [IO.File]::Open($lockPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        if (Test-Path -LiteralPath $OutputPath) {
            Assert-PlainPath $OutputPath -Directory
            if (@(Get-ChildItem -LiteralPath $OutputPath -Force).Count -and
                (-not [IO.File]::Exists((Join-Path $OutputPath 'index.html')) -or
                 -not [IO.File]::Exists((Join-Path $OutputPath 'assets/tutor_ui_bg.wasm')))) {
                throw "Refusing to replace an unrelated non-empty directory: $OutputPath"
            }
            [IO.Directory]::Move($OutputPath, $backup)
        }
        try { [IO.Directory]::Move($Stage, $OutputPath) }
        catch {
            if ([IO.Directory]::Exists($backup)) { [IO.Directory]::Move($backup, $OutputPath) }
            throw
        }
        if ([IO.Directory]::Exists($backup)) {
            try { [IO.Directory]::Delete($backup, $true) }
            catch { Write-Warning "Published UI; previous output retained at $backup" }
        }
    } finally {
        $lock.Dispose()
        [IO.File]::Delete($lockPath)
    }
}

$taskRoot = Split-Path -Parent $PSScriptRoot
$taskOutput = if ($OutputDirectory) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
} else { Join-Path $PSScriptRoot 'dist' }
$taskOutput = [IO.Path]::GetFullPath($taskOutput).TrimEnd([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar)
if (-not $taskOutput -or $taskOutput -eq $taskRoot -or
    $taskRoot.StartsWith($taskOutput + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Output contains the source checkout: $taskOutput"
}
$taskParent = [IO.Path]::GetDirectoryName($taskOutput)
$taskMissingDirs = New-Object 'Collections.Generic.Stack[string]'
$taskExistingParent = $taskParent
while ($taskExistingParent -and -not [IO.Directory]::Exists($taskExistingParent)) {
    $taskMissingDirs.Push($taskExistingParent)
    $taskExistingParent = [IO.Path]::GetDirectoryName($taskExistingParent)
}
if (-not $taskExistingParent) { throw "Cannot locate output volume: $taskParent" }
Assert-PlainPath $taskExistingParent -Directory
while ($taskMissingDirs.Count) {
    $nextDir = $taskMissingDirs.Pop()
    [void][IO.Directory]::CreateDirectory($nextDir)
    Assert-PlainPath $nextDir -Directory
}
$taskPolicyPath = Join-Path $PSScriptRoot 'release_assets.json'
$taskPolicyHash = Get-Sha $taskPolicyPath
$taskPolicy = Read-Inventory $taskPolicyPath
$taskCompanion = Read-Inventory (Join-Path $taskRoot 'models/companion/whale-child.json')
$taskAssets = [ordered]@{}
$taskPins = @{}
foreach ($property in $taskPolicy.vendor_sha256.PSObject.Properties) {
    if ($taskPolicy.static -cnotcontains $property.Name -or $property.Value -cnotmatch '^[0-9a-f]{64}$') {
        throw "Invalid vendor SHA-256 inventory entry: $($property.Name)"
    }
    $taskPins.Add($property.Name, $property.Value)
}
foreach ($name in $taskPolicy.static) {
    $dest = if ($name -ceq 'index.html') { $name } else { 'assets/' + $name }
    Add-Asset $taskAssets $dest ('frontend/' + $name) $taskPins[$name]
}
$taskRenderer = @(Get-RendererModules $taskPolicy $PSScriptRoot)
foreach ($name in $taskRenderer) { Add-Asset $taskAssets ('assets/' + $name) ('frontend/' + $name) '' }
$taskGenerated = @(foreach ($name in $taskPolicy.generated) {
    $dest = 'assets/' + $name
    Add-Asset $taskAssets $dest '' ''
    $dest
})
$taskFiles = @([pscustomobject]@{file=$taskCompanion.file; sha256=$taskCompanion.file_sha256}) + @($taskCompanion.textures)
$taskRequired = @($taskPolicy.companion | ForEach-Object { 'models/companion/' + $_ })
foreach ($entry in $taskFiles) {
    if ($taskRequired -cnotcontains $entry.file -or $entry.sha256 -cnotmatch '^[0-9a-f]{64}$') {
        throw "Invalid companion file or SHA-256: $($entry.file)"
    }
    Add-Asset $taskAssets ('assets/' + [IO.Path]::GetFileName($entry.file)) $entry.file $entry.sha256
}
foreach ($name in $taskRequired) {
    if ($taskFiles.file -cnotcontains $name) { throw "Missing companion pin: $name" }
}
$taskSourceDirs = @('rust','scripts','vendor','.cargo','.git','models','runtime/tools')
$taskInputs = @('frontend/build.py','frontend/build.ps1','frontend/release_assets.json','Cargo.toml','Cargo.lock','target') +
    $taskSourceDirs + @($taskAssets.Values | Where-Object Source | ForEach-Object { $_.Source })
$sep = [IO.Path]::DirectorySeparatorChar
foreach ($inputName in $taskInputs) {
    $inputPath = [IO.Path]::GetFullPath((Join-Path $taskRoot $inputName))
    if ($inputPath -eq $taskOutput -or $inputPath.StartsWith($taskOutput + $sep, [StringComparison]::OrdinalIgnoreCase) -or
        ($taskSourceDirs -contains $inputName -and $taskOutput.StartsWith($inputPath + $sep, [StringComparison]::OrdinalIgnoreCase))) {
        throw "Output overlaps build inputs: $taskOutput"
    }
}
$taskGit = Get-CheckoutGit $taskRoot
$taskInputsBefore = Get-DevelopmentInputs $taskRoot $taskAssets
$taskVersion = '0.2.100'
$taskBindgen = Join-Path $taskRoot "runtime/tools/wasm-bindgen/wasm-bindgen-$taskVersion-x86_64-pc-windows-msvc/wasm-bindgen.exe"
if (-not (Test-Path -LiteralPath $taskBindgen) -and [Environment]::OSVersion.Platform -ne 'Win32NT') {
    $found = Get-Command wasm-bindgen -CommandType Application -ErrorAction SilentlyContinue
    if ($found) { $taskBindgen = $found.Source }
}
Assert-PlainPath $taskBindgen
$taskReported = & $taskBindgen --version
if ($LASTEXITCODE -ne 0 -or $taskReported -cne "wasm-bindgen $taskVersion") {
    throw "Expected wasm-bindgen $taskVersion, observed '$taskReported'"
}
$taskWorkParent = $taskParent
if ($taskOutput.StartsWith($taskRoot + $sep, [StringComparison]::OrdinalIgnoreCase)) {
    $taskWorkParent = Join-Path $taskRoot 'target'
    [void][IO.Directory]::CreateDirectory($taskWorkParent)
    Assert-PlainPath $taskWorkParent -Directory
}
$taskTemp = Join-Path $taskWorkParent ('.' + [IO.Path]::GetFileName($taskOutput) + '.build-' + [guid]::NewGuid().ToString('N'))
$taskStage = Join-Path $taskTemp 'dist'
try {
    [void][IO.Directory]::CreateDirectory((Join-Path $taskStage 'assets'))
    $taskCargoTarget = Join-Path $taskTemp 'cargo'
    $taskCargoArgs = @('build','--locked','-p','tutor-ui','--target-dir',$taskCargoTarget,'--target','wasm32-unknown-unknown','--release')
    Push-Location -LiteralPath $taskRoot
    try {
        if ([Environment]::OSVersion.Platform -eq 'Win32NT') {
            & (Join-Path $taskRoot 'scripts/build-rust.ps1') @taskCargoArgs
        } else {
            & cargo @taskCargoArgs
        }
        if ($LASTEXITCODE -ne 0) { throw 'Rust WebAssembly UI compilation failed.' }
    } finally { Pop-Location }
    $taskWasm = Join-Path $taskCargoTarget 'wasm32-unknown-unknown/release/tutor-ui.wasm'
    Assert-PlainPath $taskWasm
    & $taskBindgen --target web --no-typescript --out-dir (Join-Path $taskStage 'assets') --out-name tutor_ui $taskWasm
    if ($LASTEXITCODE -ne 0) { throw 'WebAssembly binding generation failed.' }
    [void](Get-StageHashes $taskStage $taskGenerated)
    foreach ($name in $taskAssets.Keys) {
        $asset = $taskAssets[$name]
        if ($asset.Source) {
            $dest = Join-Path $taskStage $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
            [IO.File]::Copy((Join-Path $taskRoot $asset.Source), $dest)
        }
    }
    $taskHashes = Get-StageHashes $taskStage @($taskAssets.Keys)
    Assert-Hash $taskPolicyPath $taskPolicyHash (Get-Sha $taskPolicyPath)
    $sourceRenderer = @(Get-RendererModules $taskPolicy $PSScriptRoot)
    $servedRenderer = @(Get-RendererModules $taskPolicy (Join-Path $taskStage 'assets'))
    if ($sourceRenderer.Count -ne $taskRenderer.Count -or $servedRenderer.Count -ne $taskRenderer.Count) {
        throw 'Renderer module group differs between checkout and UI.'
    }
    foreach ($name in $taskAssets.Keys) {
        if ($taskAssets[$name].Source) { Assert-Hash $name $taskAssets[$name].Hash $taskHashes[$name] }
    }
    $taskInputsAfter = Get-DevelopmentInputs $taskRoot $taskAssets
    if ($taskInputsAfter.Count -ne $taskInputsBefore.Count) { throw 'Source checkout changed during the UI build.' }
    foreach ($name in $taskInputsBefore.Keys) {
        if (!$taskInputsAfter.ContainsKey($name) -or $taskInputsAfter[$name] -cne $taskInputsBefore[$name]) {
            throw "Source checkout changed during the UI build: $name"
        }
    }
    $taskAfter = Get-CheckoutGit $taskRoot $taskTemp
    if ((ConvertTo-Json -InputObject $taskAfter -Compress) -cne (ConvertTo-Json -InputObject $taskGit -Compress)) {
        throw 'Source checkout changed during the UI build.'
    }
    $taskSorted = [ordered]@{}
    $taskNames = [string[]]@($taskHashes.Keys)
    [Array]::Sort($taskNames, [StringComparer]::Ordinal)
    foreach ($name in $taskNames) { $taskSorted.Add($name, $taskHashes[$name]) }
    $taskManifest = [ordered]@{schema_version=1; git=$taskGit; wasm_bindgen_version=$taskVersion; files=$taskSorted}
    $taskJson = ($taskManifest | ConvertTo-Json -Depth 5 -Compress) + "`n"
    [IO.File]::WriteAllText((Join-Path $taskStage 'build-manifest.json'), $taskJson, [Text.UTF8Encoding]::new($false))
    Publish-Ui $taskStage $taskOutput
} finally {
    if ([IO.Directory]::Exists($taskTemp)) { [IO.Directory]::Delete($taskTemp, $true) }
}

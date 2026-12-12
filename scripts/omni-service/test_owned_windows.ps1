[CmdletBinding()]
param([string]$RuntimePython)

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'This check needs the candidate Windows venv redirector.' }
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if (-not $RuntimePython) { $RuntimePython = Join-Path $repo 'runtime\omni-runtime\Scripts\python.exe' }
if (-not (Test-Path -LiteralPath $RuntimePython -PathType Leaf)) { throw 'Candidate Omni Python is unavailable.' }
$pythonPath = (Resolve-Path -LiteralPath $RuntimePython).Path
$previous = $env:AI_TUTOR_C5_WINDOWS_PYTHON
Push-Location $repo
try {
    $env:AI_TUTOR_C5_WINDOWS_PYTHON = $pythonPath
    & cargo test --locked -p ai-tutor --lib windows_omni_redirector_precreated_interpreter_and_tree_exit -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Windows Job Object acceptance failed.' }
    & $pythonPath -m unittest discover -s scripts/omni-service -p test_managed_owner.py -v
    if ($LASTEXITCODE -ne 0) { throw 'Managed startup and shutdown protocol acceptance failed.' }
} finally {
    $env:AI_TUTOR_C5_WINDOWS_PYTHON = $previous
    Pop-Location
}

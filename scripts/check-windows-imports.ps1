# Check the QA directory directly, or include the final packed installer on release builds.
param(
    [Parameter(Mandatory)][string]$Directory,
    [string]$PackedInstaller
)
$ErrorActionPreference = 'Stop'

$dumpbin = (Get-Command dumpbin.exe -ErrorAction SilentlyContinue).Source
if (!$dumpbin) {
    $locator = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
    $pattern = "VC\Tools\MSVC\*\bin\Host$hostArch\$hostArch\dumpbin.exe"
    $dumpbin = & $locator -latest -products '*' -find $pattern |
        Select-Object -First 1
    if (!$dumpbin) { throw 'Cannot find dumpbin.exe. Run from a Visual Studio developer shell.' }
}

$files = 'evolite.exe', 'evolite-renderer.exe', 'evolite-setup.exe' |
    ForEach-Object { Join-Path $Directory $_ }
if ($PackedInstaller) { $files += $PackedInstaller }

foreach ($file in $files) {
    $imports = & $dumpbin /nologo /dependents $file
    if ($LASTEXITCODE -ne 0 -or !($imports -match '(?i)^\s*\S+\.dll\s*$')) {
        throw "Cannot read DLL dependencies of $file"
    }
    $forbidden = $imports -match '(?i)^\s*(vcruntime|msvcp)\S*\.dll\s*$'
    if ($forbidden) { throw "$file requires $forbidden" }
    Write-Output "$file passed the Visual C++ runtime check"
}

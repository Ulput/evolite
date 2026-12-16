# Build and inspect only. Keep staging and installation separate.
param(
    [Parameter(Mandatory)][string]$TargetDir,
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
if ($TargetDir -notmatch '^[A-Za-z]:[\\/]') { throw 'Use an absolute target directory.' }
if ($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS) {
    throw 'Environment rustflags override the Windows distribution configuration.'
}

Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo build --config .cargo/windows-dist.toml --target $Target --target-dir $TargetDir `
        --profile qa --locked -j 2 --features evolite-ui/dev-tools -p evolite-ui -p evolite-setup `
        --bin evolite --bin evolite-renderer --bin evolite-setup
    if ($LASTEXITCODE -ne 0) { throw 'Windows QA build failed.' }

    $outputDir = Join-Path $TargetDir "$Target\qa"
    & "$PSScriptRoot/check-windows-imports.ps1" -Directory $outputDir
}
finally {
    Pop-Location
}

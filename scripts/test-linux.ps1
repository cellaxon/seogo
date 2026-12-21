# Run cargo test in a Linux container (rust:1) from Windows, macOS or Linux.
# Uses wslc when present, otherwise docker; pick one with -Engine.
# The work folder is mounted at /src; the build output and the cargo registry
# live in named volumes inside the container engine, never in the work folder.
# -Engine, -Image and -Fresh are taken by name only; every other argument goes
# to cargo test, e.g. ./scripts/test-linux.ps1 --no-fail-fast --test server
# PowerShell itself takes a bare -- and short flags such as -v: put -- before
# them, e.g. ./scripts/test-linux.ps1 -- -v --test server -- --nocapture
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateSet("auto", "wslc", "docker")][string]$Engine = "auto",
    [string]$Image = "rust:1",
    [switch]$Fresh,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$CargoArgs
)
$ErrorActionPreference = "Stop"
if ($Engine -eq "auto") {
    $Engine = if (Get-Command wslc -ErrorAction SilentlyContinue) { "wslc" } elseif (Get-Command docker -ErrorAction SilentlyContinue) { "docker" } else { throw "neither wslc nor docker found" }
}
$src = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$target = "seogo-linux-target"
$registry = "seogo-linux-cargo-registry"
if ($Fresh) {
    & $Engine volume rm $target $registry 2>$null | Out-Null
}
$cmd = 'git --version && cargo test --locked "$@"'
$run = @(
    "run", "--rm",
    "-v", "${src}:/src",
    "-v", "${target}:/target",
    "-v", "${registry}:/usr/local/cargo/registry",
    "-w", "/src",
    "-e", "CARGO_TARGET_DIR=/target",
    $Image, "sh", "-c", $cmd, "sh"
) + $CargoArgs
Write-Host "$Engine $($run -join ' ')"
& $Engine @run
if ($LASTEXITCODE -ne 0) { throw "cargo test failed in the $Engine container (exit $LASTEXITCODE)" }
Write-Host "linux container tests ok"

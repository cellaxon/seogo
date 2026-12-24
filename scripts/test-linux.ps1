# Run cargo test in a Linux container (rust:1) from Windows, macOS or Linux.
# Uses wslc when present, otherwise docker; pick one with -Engine.
# The work folder is mounted at /src; the build output and the cargo registry
# live in named volumes inside the container engine, never in the work folder.
# /tmp, where the tests make their workspaces, is in memory: on a hard disk every
# flushed write takes so long that tests with a time limit fail. "exec" because
# the tests run git hooks there.
# The build volume is for all work folders. cargo looks only at the times of files,
# so with a folder whose files are older it would test the build of another one.
# The volume says which folder it was used for last; for another one seogo itself
# is built again (its dependencies are not).
# Two runs at the same time need a volume each: -Volume <name>.
# -Engine, -Image, -Volume and -Fresh are taken by name only; every other argument goes
# to cargo test, e.g. ./scripts/test-linux.ps1 --no-fail-fast --test server
# PowerShell itself takes a bare -- and short flags such as -v: put -- before
# them, e.g. ./scripts/test-linux.ps1 -- -v --test server -- --nocapture
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateSet("auto", "wslc", "docker")][string]$Engine = "auto",
    [string]$Image = "rust:1",
    [string]$Volume = "seogo-linux-target",
    [switch]$Fresh,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$CargoArgs
)
$ErrorActionPreference = "Stop"
if ($Engine -eq "auto") {
    $Engine = if (Get-Command wslc -ErrorAction SilentlyContinue) { "wslc" } elseif (Get-Command docker -ErrorAction SilentlyContinue) { "docker" } else { throw "neither wslc nor docker found" }
}
$src = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$target = $Volume
$registry = "seogo-linux-cargo-registry"
if ($Fresh) {
    & $Engine volume rm $target $registry 2>$null | Out-Null
}
# (without double quotes where it can be: Windows PowerShell 5 loses them)
$cmd = @'
last=/target/last-folder
if [ -d /target/debug -o -d /target/release ] && ! printf %s $WORK_FOLDER | cmp -s - $last; then
    echo the build volume was last used for another folder: building seogo again
    cargo clean --locked -p seogo || exit 1
fi
printf %s $WORK_FOLDER > $last
git --version && cargo test --locked "$@"
'@ -replace "`r", ""
$run = @(
    "run", "--rm",
    "--tmpfs", "/tmp:exec",
    "-v", "${src}:/src",
    "-v", "${target}:/target",
    "-v", "${registry}:/usr/local/cargo/registry",
    "-w", "/src",
    "-e", "CARGO_TARGET_DIR=/target",
    "-e", "WORK_FOLDER=$src",
    $Image, "sh", "-c", $cmd, "sh"
) + $CargoArgs
Write-Host "$Engine $($run -join ' ')"
& $Engine @run
if ($LASTEXITCODE -ne 0) { throw "cargo test failed in the $Engine container (exit $LASTEXITCODE)" }
Write-Host "linux container tests ok"

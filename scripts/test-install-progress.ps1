# Part of test-install.ps1, run by it in Windows PowerShell and in PowerShell 7: the
# installer downloads without the progress bar, which makes Windows PowerShell many
# times slower, and the window that ran `irm ... | iex` keeps its own setting.
# -Package: a folder with the archive and SHA256SUMS. Neither the network nor the PATH
# of the user is used.
param([Parameter(Mandatory)][string]$Package)
$ErrorActionPreference = "Stop"
$installer = [scriptblock]::Create((Get-Content -Raw (Join-Path $PSScriptRoot "../install.ps1")))
$seen = [System.Collections.ArrayList]::new()
# stands for the download
function Invoke-WebRequest([string]$Uri, [string]$OutFile, [switch]$UseBasicParsing) {
    $null = $seen.Add("$ProgressPreference")
    if ($Uri -match "/v0\.0\.2/") { throw "no such file" }
    Copy-Item -LiteralPath (Join-Path $Package ($Uri -split "/")[-1]) -Destination $OutFile
}
$env:SEOGO_STATE_DIR = Join-Path $Package "state"
$into = Join-Path $Package ("into-" + [guid]::NewGuid())
foreach ($mine in "Continue", "Ignore") {
    foreach ($version in "v0.0.1", "v0.0.2") {
        $failed = & {
            $ProgressPreference = $mine
            # `.` runs it in this scope, as iex does, and can say -NoPath
            $failed = $false
            try { . $installer -BaseUrl "http://127.0.0.1:9" -Version $version -InstallDir $into -NoPath -ProgramOnly 6>$null } catch { $failed = "$_" }
            if ($ProgressPreference -ne $mine) { throw "the window had ProgressPreference $mine and has $ProgressPreference now ($version)" }
            $failed
        }
        if ([bool]$failed -ne ($version -eq "v0.0.2")) { throw "${version}: $failed" }
    }
}
if ($seen.Count -ne 6 -or ($seen | Where-Object { $_ -ne "SilentlyContinue" })) { throw "downloaded with a progress bar: $seen" }
if (-not (Test-Path (Join-Path $into "seogo.exe"))) { throw "seogo.exe not installed" }
Write-Host "progress test ok (PowerShell $($PSVersionTable.PSVersion))"

# Local installer test for Windows: package the release build, install it into
# a temp folder through install.ps1 (checksum verified), refuse a bad checksum.
$ErrorActionPreference = "Stop"
$t = "x86_64-pc-windows-msvc"
$pkg = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-pkg-" + [guid]::NewGuid())
$dest = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-dest-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $pkg, $dest | Out-Null
$stage = Join-Path $pkg "seogo-$t"
New-Item -ItemType Directory -Path $stage | Out-Null
$dir = if (Test-Path "target/$t/release/seogo.exe") { "target/$t/release" } else { "target/release" }
Copy-Item "$dir/seogo.exe", "$dir/seogow.exe", README.md, LICENSE-MIT, LICENSE-APACHE -Destination $stage
Compress-Archive -Path $stage -DestinationPath (Join-Path $pkg "seogo-$t.zip")
Remove-Item -Recurse -Force $stage
$hash = (Get-FileHash -Algorithm SHA256 (Join-Path $pkg "seogo-$t.zip")).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $pkg "SHA256SUMS") -Value "$hash  seogo-$t.zip"
$before = $env:Path
& ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath
if ($env:Path -ne $before) { throw "-NoPath changed the PATH of this window" }
# without -NoPath this window finds seogo at once, also as `irm | iex` runs it.
# (The PATH of the user is put back.)
$user = [Environment]::GetEnvironmentVariable("Path", "User")
try {
    $env:SEOGO_BASE_URL = $pkg; $env:SEOGO_INSTALL_DIR = $dest
    if ($env:CI) {
        # in a scope of its own: the script uses names this test uses too ($dest)
        & { Get-Content -Raw ./install.ps1 | Invoke-Expression }
        if ((Get-Command seogo).Source -ne (Join-Path $dest "seogo.exe")) { throw "this window does not find seogo" }
    } else { Write-Host "skipped (only with CI=1): the PATH of this window; it changes the PATH of the user for a moment" }
}
finally {
    $env:Path = $before; $env:SEOGO_BASE_URL = $null; $env:SEOGO_INSTALL_DIR = $null
    if ($env:CI) { [Environment]::SetEnvironmentVariable("Path", $user, "User") }
}
& (Join-Path $dest "seogo.exe") --version
if ($LASTEXITCODE -ne 0) { throw "installed binary does not run" }
if (-not (Test-Path (Join-Path $dest "seogow.exe"))) { throw "seogow.exe not installed" }
Add-Content -Path (Join-Path $pkg "seogo-$t.zip") -Value "x"
$failed = $false
try { & ./install.ps1 -BaseUrl $pkg -InstallDir (Join-Path $dest "bad") -NoPath } catch { $failed = $true }
if (-not $failed) { throw "bad checksum accepted" }
if (Test-Path (Join-Path $dest "bad\seogo.exe")) { throw "installed despite bad checksum" }
Remove-Item -Recurse -Force $pkg, $dest
Write-Host "installer test ok"

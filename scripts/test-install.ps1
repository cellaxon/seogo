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
& ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath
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

# Local installer test for Windows: package the release build, install it into
# a temp folder through install.ps1 (checksum verified), refuse a bad checksum.
$ErrorActionPreference = "Stop"
$t = "x86_64-pc-windows-msvc"
$pkg = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-pkg-" + [guid]::NewGuid())
$dest = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-dest-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $pkg, $dest | Out-Null
$stage = Join-Path $pkg "seogo-$t"
New-Item -ItemType Directory -Path $stage | Out-Null
# where cargo puts it: a program that an earlier build left in ./target is not the one to test
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$dir = if (Test-Path "$target/$t/release/seogo.exe") { "$target/$t/release" } else { "$target/release" }
Copy-Item "$dir/seogo.exe", "$dir/seogow.exe", README.md, LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-LICENSES.txt -Destination $stage
Compress-Archive -Path $stage -DestinationPath (Join-Path $pkg "seogo-$t.zip")
Remove-Item -Recurse -Force $stage
$hash = (Get-FileHash -Algorithm SHA256 (Join-Path $pkg "seogo-$t.zip")).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $pkg "SHA256SUMS") -Value "$hash  seogo-$t.zip"
# the download, in both PowerShells (each finds its own modules)
$modules = $env:PSModulePath
$env:PSModulePath = $null
foreach ($shell in "powershell", "pwsh") {
    & $shell -NoProfile -ExecutionPolicy Bypass -File ./scripts/test-install-progress.ps1 -Package $pkg | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "test-install-progress.ps1 failed in $shell" }
}
$env:PSModulePath = $modules
$before = $env:Path
$env:SEOGO_STATE_DIR = Join-Path $pkg "state"
& ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath
if ($env:Path -ne $before) { throw "-NoPath changed the PATH of this window" }
# without -NoPath this window finds seogo at once, also as `irm | iex` runs it.
# (The PATH of the user is put back.)
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
$user = $key.GetValue("Path", $null, "DoNotExpandEnvironmentNames")
try {
    $env:SEOGO_BASE_URL = $pkg; $env:SEOGO_INSTALL_DIR = $dest
    if ($env:CI) {
        # in a scope of its own: the script uses names this test uses too ($dest)
        & { Get-Content -Raw ./install.ps1 | Invoke-Expression }
        # what others wrote into the PATH stays as they wrote it
        $key.SetValue("Path", "%USERPROFILE%\some-tool", "ExpandString")
        & { Get-Content -Raw ./install.ps1 | Invoke-Expression }
        $now = $key.GetValue("Path", "", "DoNotExpandEnvironmentNames")
        if ($now -ne "%USERPROFILE%\some-tool;$dest" -or $key.GetValueKind("Path") -ne "ExpandString") { throw "the PATH of the user was written as $now" }
        if ((Get-Command seogo).Source -ne (Join-Path $dest "seogo.exe")) { throw "this window does not find seogo" }
    } else { Write-Host "skipped (only with CI=1): the PATH of this window; it changes the PATH of the user for a moment" }
}
finally {
    $env:Path = $before; $env:SEOGO_BASE_URL = $null; $env:SEOGO_INSTALL_DIR = $null
    if ($env:CI) { if ($null -eq $user) { $key.DeleteValue("Path", $false) } else { $key.SetValue("Path", $user, "ExpandString") } }
    $key.Close()
}
$is = & (Join-Path $dest "seogo.exe") --version
if ($LASTEXITCODE -ne 0) { throw "installed binary does not run" }
$wanted = "seogo " + [regex]::Match((Get-Content -Raw Cargo.toml), '(?m)^version = "(.*?)"').Groups[1].Value
if ($is -ne $wanted) { throw "$dir has $is and not ${wanted}: build it first (cargo build --release)" }
if (-not (Test-Path (Join-Path $dest "seogow.exe"))) { throw "seogow.exe not installed" }
# another seogo is there: without a terminal the new one shows what it would do, and its command does it
$exe = Join-Path $dest "seogo.exe"
function Get-Sum { (Get-FileHash -LiteralPath $exe).Hash }
$good = Get-Sum
Add-Content -Path $exe -Value "x"
$was = Get-Sum
$ps = (Get-Process -Id $PID).Path
# (Windows PowerShell takes what a program writes to stderr for an error)
$ErrorActionPreference = "Continue"
$said = "" | & $ps -NoProfile -ExecutionPolicy Bypass -File ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath 2>&1 | Out-String
$code = $LASTEXITCODE
$ErrorActionPreference = "Stop"
if ($code -eq 0 -or (Get-Sum) -ne $was) { throw "installed without a yes: $said" }
if ($said -notmatch '"origin": "not checked: it is from ') { throw "the plan does not say who built it: $said" }
if ($said -notmatch '"next": ".*After a yes: (.*)"') { throw "no command to go on with: $said" }
$line = ConvertFrom-Json ('"' + $Matches[1] + '"')
$ErrorActionPreference = "Continue"
"" | & $ps -NoProfile -Command $line | Out-Host
$ErrorActionPreference = "Stop"
if ((Get-Sum) -ne $good) { throw "the command of the plan does not install: $line" }
Add-Content -Path $exe -Value "x"
& ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath -ProgramOnly
if ((Get-Sum) -ne $good) { throw "-ProgramOnly does not install" }
# an older one than the installed: refused, unless that is asked for
Remove-Item -LiteralPath $exe
Set-Content -Path (Join-Path $pkg "newer.rs") -Value 'fn main() { println!("seogo 99.0.0") }'
& rustc (Join-Path $pkg "newer.rs") -o $exe
if ($LASTEXITCODE -ne 0) { throw "no program that stands for a newer seogo" }
$why = ""
try { & ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath -ProgramOnly } catch { $why = "$_" }
if ($why -notmatch "99.0.0 is installed.*-Older") { throw "an older version was not refused: $why" }
if ((& $exe --version) -ne "seogo 99.0.0") { throw "the newer one is gone" }
& ./install.ps1 -BaseUrl $pkg -InstallDir $dest -NoPath -ProgramOnly -Older
if ((Get-Sum) -ne $good) { throw "-Older does not install" }
Add-Content -Path (Join-Path $pkg "seogo-$t.zip") -Value "x"
$failed = $false
try { & ./install.ps1 -BaseUrl $pkg -InstallDir (Join-Path $dest "bad") -NoPath } catch { $failed = $true }
if (-not $failed) { throw "bad checksum accepted" }
if (Test-Path (Join-Path $dest "bad\seogo.exe")) { throw "installed despite bad checksum" }
Remove-Item -Recurse -Force $pkg, $dest
Write-Host "installer test ok"

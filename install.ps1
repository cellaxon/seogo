# seogo installer for Windows. No administrator rights needed.
#
#   irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
#   .\install.ps1 [-Version v0.1.0] [-InstallDir DIR] [-BaseUrl URL_OR_DIR] [-NoPath]
#
# Downloads seogo-x86_64-pc-windows-msvc.zip and SHA256SUMS from GitHub Releases
# (or from -BaseUrl, which may be a local folder), verifies the checksum, installs
# seogo.exe (and seogow.exe, which runs it without a console window for the
# autostart and commit tasks) into -InstallDir (default
# %LOCALAPPDATA%\Programs\seogo\bin) and adds it to the user PATH and to the PATH
# of this window (-NoPath: to neither).
param(
    [string]$Version = $(if ($env:SEOGO_VERSION) { $env:SEOGO_VERSION } else { "latest" }),
    [string]$InstallDir = $(if ($env:SEOGO_INSTALL_DIR) { $env:SEOGO_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\seogo\bin" }),
    [string]$BaseUrl = $(if ($env:SEOGO_BASE_URL) { $env:SEOGO_BASE_URL } else { "https://github.com/cellaxon/seogo/releases" }),
    [switch]$NoPath
)
$ErrorActionPreference = "Stop"
$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne "AMD64") { Write-Warning "seogo publishes x86_64 Windows builds; $arch runs them through emulation." }
$target = "x86_64-pc-windows-msvc"
$asset = "seogo-$target.zip"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    function Get-Asset([string]$Name, [string]$Dest) {
        if (Test-Path -LiteralPath $BaseUrl -PathType Container) {
            Copy-Item -LiteralPath (Join-Path $BaseUrl $Name) -Destination $Dest
            return
        }
        $url = if ($Version -eq "latest") { "$BaseUrl/latest/download/$Name" } else { "$BaseUrl/download/$Version/$Name" }
        Invoke-WebRequest -Uri $url -OutFile $Dest -UseBasicParsing
    }
    Write-Host "seogo: downloading $asset ($Version)"
    Get-Asset $asset (Join-Path $tmp $asset)
    Get-Asset "SHA256SUMS" (Join-Path $tmp "SHA256SUMS")
    $line = Get-Content (Join-Path $tmp "SHA256SUMS") | Where-Object { $_ -match "\s\*?$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $line) { throw "no checksum for $asset in SHA256SUMS" }
    $expected = ($line -split "\s+")[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $tmp $asset)).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "checksum mismatch for ${asset}: expected $expected, got $actual" }
    Write-Host "seogo: checksum ok"
    Expand-Archive -LiteralPath (Join-Path $tmp $asset) -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    # A running program cannot be overwritten, but it can be renamed: move it
    # aside first; old copies are removed on a later install. An old copy that
    # is itself still running (two upgrades while the server runs) cannot be
    # removed or replaced, so the next one goes aside under its own name.
    foreach ($exe in @("seogo.exe", "seogow.exe")) {
        $src = Join-Path $tmp "seogo-$target\$exe"
        if (-not (Test-Path -LiteralPath $src)) { continue }
        $to = Join-Path $InstallDir $exe
        Copy-Item -LiteralPath $src -Destination "$to.new" -Force
        Get-ChildItem -LiteralPath $InstallDir -Filter "$exe.old*" -File -ErrorAction SilentlyContinue |
            ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
        if (Test-Path -LiteralPath $to) {
            $aside = "$to.old"
            if (Test-Path -LiteralPath $aside) { $aside = "$to.old-" + [guid]::NewGuid().ToString("N").Substring(0, 8) }
            Move-Item -LiteralPath $to -Destination $aside
        }
        Move-Item -LiteralPath "$to.new" -Destination $to -Force
    }
    $dest = Join-Path $InstallDir "seogo.exe"
    $v = & $dest --version
    Write-Host "seogo: installed $v to $dest"
    if (-not $NoPath) {
        $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
        if (-not (($userPath -split ";") -contains $InstallDir)) {
            [Environment]::SetEnvironmentVariable("Path", ($(if ($userPath) { "$userPath;" } else { "" }) + $InstallDir), "User")
            Write-Host "seogo: added $InstallDir to your user PATH"
        }
        # this window read the PATH when it was opened
        if (-not (($env:Path -split ";") -contains $InstallDir)) { $env:Path = "$InstallDir;$env:Path" }
        Write-Host "seogo: go on in this window. Programs that were open before, like Orca, know seogo after a restart."
    }
    Write-Host "next: seogo init my-team      makes a folder for your team and sets this PC up for it"
}
finally {
    Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
}

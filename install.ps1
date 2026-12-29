# seogo installer for Windows. No administrator rights needed.
#
#   irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
#   .\install.ps1 [-Version v0.1.0] [-InstallDir DIR] [-BaseUrl URL_OR_DIR] [-NoPath] [-ProgramOnly] [-Older]
#
# Downloads seogo-x86_64-pc-windows-msvc.zip and SHA256SUMS from GitHub Releases
# (or from -BaseUrl, which may be a local folder), verifies the checksum and, when
# `gh` is there and logged in, who built it, installs seogo.exe (and seogow.exe,
# which runs it without a console window for the autostart and commit tasks) into
# -InstallDir (default %LOCALAPPDATA%\Programs\seogo\bin) and adds it to the user
# PATH and to the PATH of this window (-NoPath: to neither).
#
# When a seogo is installed there already, the new one takes over (`seogo update`):
# it shows what it does, asks, and restarts the servers of this computer. Without a
# terminal it installs nothing, prints the plan and the command that carries it out,
# and this script ends with an error. -ProgramOnly replaces the files and nothing else.
# An older version than the installed one is refused where the servers would not be
# asked (-ProgramOnly, and versions before 0.5.0), unless -Older is given.
param(
    [string]$Version = $(if ($env:SEOGO_VERSION) { $env:SEOGO_VERSION } else { "latest" }),
    [string]$InstallDir = $(if ($env:SEOGO_INSTALL_DIR) { $env:SEOGO_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\seogo\bin" }),
    [string]$BaseUrl = $(if ($env:SEOGO_BASE_URL) { $env:SEOGO_BASE_URL } else { "https://github.com/cellaxon/seogo/releases" }),
    [switch]$NoPath,
    [switch]$ProgramOnly,
    [switch]$Older
)
$ErrorActionPreference = "Stop"
$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne "AMD64") { Write-Warning "seogo publishes x86_64 Windows builds; $arch runs them through emulation." }
$target = "x86_64-pc-windows-msvc"
$asset = "seogo-$target.zip"
$releases = "https://github.com/cellaxon/seogo/releases"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("seogo-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    function Get-Asset([string]$Name, [string]$Dest) {
        if (Test-Path -LiteralPath $BaseUrl -PathType Container) {
            Copy-Item -LiteralPath (Join-Path $BaseUrl $Name) -Destination $Dest
            return
        }
        $url = if ($Version -eq "latest") { "$BaseUrl/latest/download/$Name" } else { "$BaseUrl/download/$Version/$Name" }
        # (its progress bar makes Windows PowerShell many times slower; said in this function,
        # the window that runs `irm ... | iex` keeps its own setting)
        $ProgressPreference = "SilentlyContinue"
        Invoke-WebRequest -Uri $url -OutFile $Dest -UseBasicParsing
    }
    # An error when the archive is not what the release workflow built for this version.
    function Test-Origin([string]$File) {
        if ($BaseUrl -ne $releases -or $Version -eq "latest") { return "not checked: it is from $BaseUrl" }
        if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { return "not checked: that needs gh, the GitHub command line" }
        # (Windows PowerShell takes every line gh writes to stderr for an error)
        $ErrorActionPreference = "Continue"
        $null = & gh auth status --hostname github.com 2>&1
        if ($LASTEXITCODE -ne 0) { return "not checked: gh is not logged in" }
        $repo = $releases -replace "^https://github.com/|/releases$"
        foreach ($try in 1, 2) {
            $said = & gh attestation verify $File --repo $repo --signer-workflow "$repo/.github/workflows/release.yml" --source-ref "refs/tags/$Version" 2>&1 | Out-String
            if ($LASTEXITCODE -eq 0) { return "checked: built by the release workflow of GitHub for this version" }
        }
        throw "gh attestation verify did not accept the downloaded file, so nothing was installed: $said"
    }
    if ($Version -eq "latest" -and $BaseUrl -eq $releases) {
        # by its name, so that both files are of the same release
        $ask = [System.Net.WebRequest]::Create("$releases/latest")
        $ask.AllowAutoRedirect = $false
        $answer = $ask.GetResponse()
        $Version = ([string]$answer.Headers["Location"] -split "/")[-1]
        $answer.Close()
        if ($Version -notmatch "^v\d") { throw "$releases/latest names no version" }
    }
    Write-Host "seogo: downloading $asset ($Version)"
    Get-Asset $asset (Join-Path $tmp $asset)
    Get-Asset "SHA256SUMS" (Join-Path $tmp "SHA256SUMS")
    $line = Get-Content (Join-Path $tmp "SHA256SUMS") | Where-Object { $_ -match "\s\*?$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $line) { throw "no checksum for $asset in SHA256SUMS" }
    $expected = ($line -split "\s+")[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $tmp $asset)).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "checksum mismatch for ${asset}: expected $expected, got $actual" }
    $who = Test-Origin (Join-Path $tmp $asset)
    Write-Host "seogo: checksum ok; who built it: $who"
    Expand-Archive -LiteralPath (Join-Path $tmp $asset) -DestinationPath $tmp -Force
    $fresh = Join-Path $tmp "seogo-$target\seogo.exe"
    $here = (Test-Path -LiteralPath (Join-Path $InstallDir "seogo.exe")) -or (Test-Path -LiteralPath (Join-Path $InstallDir ".seogo-update\run.json"))
    $can = ((& $fresh --version) -match "^seogo (\d+\.\d+\.\d+)") -and ([version]$Matches[1] -ge [version]"0.5.0")
    if ($here -and $can -and -not $ProgramOnly) {
        # (the plan shows it)
        $env:SEOGO_UPDATE_ORIGIN = $who
        try { & $fresh update --from $tmp --into $InstallDir } finally { $env:SEOGO_UPDATE_ORIGIN = $null }
        if ($LASTEXITCODE -eq 3) { throw "seogo: nothing was installed yet, see above" }
        if ($LASTEXITCODE -ne 0) { throw "seogo: the update did not succeed, see above" }
    } else {
        # The version as text that sorts: a pre-release comes before its release.
        function Get-Rank([string]$Exe) {
            try { $said = [string](& $Exe --version) } catch { return $null }
            if ($said -notmatch "^seogo (\d+)\.(\d+)\.(\d+)(-)?") { return $null }
            "{0:D6}.{1:D6}.{2:D6}.{3}" -f [int]$Matches[1], [int]$Matches[2], [int]$Matches[3], $(if ($Matches[4]) { 0 } else { 1 })
        }
        $there = Join-Path $InstallDir "seogo.exe"
        $has = if (Test-Path -LiteralPath $there) { Get-Rank $there }
        if ($has -and -not $Older -and [string]::CompareOrdinal((Get-Rank $fresh), $has) -lt 0) {
            throw ("$(& $there --version) is installed, and this is the older $(& $fresh --version): nothing was installed. The servers of this computer would get it " +
                "at their next start, whether or not it can read their folders. To go back: & `"$there`" update --back, or see " +
                "https://github.com/cellaxon/seogo/blob/main/docs/release-checklist.md#3-go-back. To install it all the same: -Older")
        }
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
    }
    $dest = Join-Path $InstallDir "seogo.exe"
    $v = & $dest --version
    Write-Host "seogo: installed $v to $dest"
    if (-not $NoPath) {
        # as it is written there: an entry such as %USERPROFILE%\bin stays one
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
        try {
            $userPath = [string]$key.GetValue("Path", "", "DoNotExpandEnvironmentNames")
            $kind = if ($key.GetValueNames() -contains "Path") { $key.GetValueKind("Path") } else { "ExpandString" }
            if (-not (([Environment]::ExpandEnvironmentVariables($userPath) -split ";") -contains $InstallDir)) {
                $key.SetValue("Path", ($(if ($userPath) { "$userPath;" } else { "" }) + $InstallDir), $kind)
                # removes nothing, and tells the other programs that the settings changed
                [Environment]::SetEnvironmentVariable("SEOGO_PATH_CHANGED", $null, "User")
                Write-Host "seogo: added $InstallDir to your user PATH"
            }
        }
        finally { $key.Close() }
        # this window read the PATH when it was opened
        if (-not (($env:Path -split ";") -contains $InstallDir)) { $env:Path = "$InstallDir;$env:Path" }
        Write-Host "seogo: go on in this window. Programs that were open before, like Orca, know seogo after a restart; until then its full path works there: & `"$dest`""
    }
    if (-not $here) { Write-Host "next: seogo init my-team      makes a folder for your team and sets this computer up for it" }
}
finally {
    Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
}

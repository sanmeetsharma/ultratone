param(
    [switch]$RequireInstaller
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$version = [regex]::Match((Get-Content -Raw -LiteralPath "$root/Cargo.toml"), '(?m)^version = "([^"]+)"').Groups[1].Value
$target = Join-Path $root 'target/release/ultratone.exe'
if (!$version -or !(Test-Path -LiteralPath $target -PathType Leaf)) {
    throw 'Build the native Rust release before packaging.'
}
$build = if ($env:ULTRATONE_BUILD -match '^\d+$') { $env:ULTRATONE_BUILD } else { '0' }
$output = Join-Path $root 'release'
$stage = Join-Path $output "portable-$version"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -LiteralPath $target -Destination (Join-Path $stage 'Ultratone.exe') -Force
Copy-Item -LiteralPath (Join-Path $root 'README.md') -Destination $stage -Force
Copy-Item -LiteralPath (Join-Path $root 'ultratone-spicetify.js') -Destination $stage -Force
$archive = Join-Path $output "Ultratone Rust $version.zip"
& tar.exe -a -cf $archive -C $stage 'Ultratone.exe' 'README.md' 'ultratone-spicetify.js'
if ($LASTEXITCODE) { throw 'Could not create the portable archive.' }
Write-Output $archive

$iscc = Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
if (!$iscc) {
    foreach ($candidate in @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
            $iscc = $candidate
            break
        }
    }
}
if ($iscc) {
    & $iscc "/DAppVersion=$version" "/DAppBuild=$build" "/DStageDir=$stage" (Join-Path $root 'installer.iss')
    if ($LASTEXITCODE) { throw 'Could not build the Windows installer.' }
    $installer = Join-Path $output "Ultratone-Setup-$version.exe"
    Write-Output $installer
} elseif ($RequireInstaller) {
    throw 'Inno Setup 6 (ISCC.exe) is required to build the Windows installer.'
} else {
    Write-Warning 'Inno Setup 6 (ISCC.exe) was not found; skipped Ultratone-Setup installer creation.'
}

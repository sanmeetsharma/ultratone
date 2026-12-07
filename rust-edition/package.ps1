$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$version = [regex]::Match((Get-Content -Raw -LiteralPath "$root/Cargo.toml"), '(?m)^version = "([^"]+)"').Groups[1].Value
$target = Join-Path $root 'target/release/ultratone.exe'
if (!$version -or !(Test-Path -LiteralPath $target -PathType Leaf)) {
    throw 'Build the native Rust release before packaging.'
}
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

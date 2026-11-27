# Packages the portable VoxVulgi app from the governed build output (product/desktop/build_target/Current/release):
# desktop.exe with the resources the setup installs beside it (runtime/surrealdb/surreal.exe, watcher, voice_backends_seed).
# It builds, downloads and changes nothing else; the version and changelog stay as they are.
# Output: Current/portable/VoxVulgi_<version>_x64_portable.zip, its .sha256 and a file manifest.
param([Parameter(Mandatory)][string]$ExpectedVersion)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$desktop = Join-Path $repo 'product\desktop'
$release = Join-Path $desktop 'build_target\Current\release'
$version = (Get-Content -LiteralPath (Join-Path $desktop 'src-tauri\tauri.conf.json') -Raw | ConvertFrom-Json).version
if ($version -cne $ExpectedVersion) { throw "tauri.conf.json version $version does not equal -ExpectedVersion $ExpectedVersion" }
$pinLine = Select-String -LiteralPath (Join-Path $repo 'product\engine\src\surreal_desktop_runtime.rs') -Pattern '^const PIN_SHA256: &str = "([0-9a-f]{64})";' | Select-Object -First 1
if (-not $pinLine) { throw 'SurrealDB hash pin not found' }
$pin = $pinLine.Matches[0].Groups[1].Value
$items = 'desktop.exe', 'runtime\surrealdb\surreal.exe', 'watcher', 'voice_backends_seed'
foreach ($item in $items) { if (-not (Test-Path -LiteralPath (Join-Path $release $item))) { throw "Build output is missing $item in $release" } }
$surrealHash = (Get-FileHash -LiteralPath (Join-Path $release 'runtime\surrealdb\surreal.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
if ($surrealHash -ne $pin) { throw "surreal.exe hash $surrealHash does not equal the pin $pin" }

$name = "VoxVulgi_${version}_x64_portable"
$out = Join-Path $desktop 'build_target\Current\portable'
$stage = Join-Path $out $name
if (Test-Path -LiteralPath $out) { throw "Portable output already exists: $out" }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
foreach ($item in $items) {
  $target = Join-Path $stage $item
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $target) | Out-Null
  Copy-Item -LiteralPath (Join-Path $release $item) -Destination $target -Recurse
}
@"
VoxVulgi $version portable

Run desktop.exe from this folder; nothing is installed. Keep the folder together: desktop.exe starts
runtime\surrealdb\surreal.exe beside it.

It uses the same data and tools as the installed app:
- data, settings and database: %APPDATA%\com.voxvulgi.voxvulgi
- tool runtime (yt-dlp, FFmpeg, Python, models): %LOCALAPPDATA%\com.voxvulgi.voxvulgi\runtime
Close the installed app before starting the portable one; both open the same database.
Microsoft Edge WebView2 Runtime must be installed (it is on Windows 11).
"@ | Set-Content -LiteralPath (Join-Path $stage 'README.txt') -Encoding utf8

$files = Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName | ForEach-Object {
  [ordered]@{ path = $_.FullName.Substring($stage.Length + 1).Replace('\', '/'); bytes = $_.Length; sha256 = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
}
$zip = Join-Path $out "$name.zip"
Compress-Archive -LiteralPath $stage -DestinationPath $zip -CompressionLevel Optimal
$zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$zipHash  $name.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
[ordered]@{ version = $version; zip = "$name.zip"; zip_bytes = (Get-Item -LiteralPath $zip).Length; zip_sha256 = $zipHash; surreal_pin = $pin; files = @($files) } |
  ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $out "$name.manifest.json") -Encoding utf8
Remove-Item -LiteralPath $stage -Recurse -Force
Write-Host "Portable: $zip ($zipHash)"

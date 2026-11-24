param(
  # Existing SurrealDB server executable. Falls back to $env:VOXVULGI_SURREALDB_EXE.
  [string]$SourcePath,
  # Report what would be staged without copying.
  [switch]$VerifyOnly
)

# WP-0353: stages the pinned SurrealDB server beside the desktop sources so
# `tauri.surreal.conf.json` can bundle it as `runtime/surrealdb/surreal.exe`.
# The script never downloads: the operator supplies an existing executable, and it is
# accepted only when its SHA-256 equals the pin compiled into the engine.

$ErrorActionPreference = "Stop"

function Step([string]$Message) { Write-Host "[stage_surrealdb_runtime] $Message" }

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$pinSource = Join-Path $repoRoot "product\engine\src\surreal_desktop_runtime.rs"
$target = Join-Path $repoRoot "product\desktop\src-tauri\runtime\surrealdb\surreal.exe"

$pinLine = Select-String -LiteralPath $pinSource -Pattern '^const PIN_SHA256: &str = "([0-9a-f]{64})";' | Select-Object -First 1
if (-not $pinLine) { throw "SurrealDB hash pin not found in $pinSource" }
$pin = $pinLine.Matches[0].Groups[1].Value

function Get-Sha256([string]$Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

if ((Test-Path -LiteralPath $target -PathType Leaf) -and ((Get-Sha256 $target) -eq $pin)) {
  Step "Already staged and matches the pin: $target"
  exit 0
}

if ([string]::IsNullOrWhiteSpace($SourcePath)) { $SourcePath = $env:VOXVULGI_SURREALDB_EXE }
if ([string]::IsNullOrWhiteSpace($SourcePath)) {
  throw "No staged server matches the pin. Pass -SourcePath <surreal.exe> or set VOXVULGI_SURREALDB_EXE."
}
if (-not (Test-Path -LiteralPath $SourcePath -PathType Leaf)) { throw "SurrealDB server not found: $SourcePath" }

$actual = Get-Sha256 $SourcePath
if ($actual -ne $pin) { throw "SurrealDB server hash mismatch. expected=$pin actual=$actual source=$SourcePath" }

if ($VerifyOnly) {
  Step "Source matches the pin; nothing copied (-VerifyOnly): $SourcePath"
  exit 0
}

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $target) | Out-Null
Copy-Item -LiteralPath $SourcePath -Destination $target -Force
if ((Get-Sha256 $target) -ne $pin) { throw "Staged SurrealDB server failed its hash re-read: $target" }
Step "Staged $target (sha256 $pin)"

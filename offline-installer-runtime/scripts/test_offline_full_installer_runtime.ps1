#Requires -Version 7.0
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [string]$CandidateReceipt,
  [Parameter(Mandatory = $true)]
  [string]$EvidenceDir,
  [Parameter(Mandatory = $true)]
  [string]$ReferenceMedia,
  [Parameter(Mandatory = $true)]
  [string]$ExpectedStandardUserSid,
  [Parameter(Mandatory = $true)]
  [string]$SevenZipPath,
  [Parameter(Mandatory = $true)]
  [string]$MtPath,
  [Parameter(Mandatory = $true)]
  [string]$ProofAsrLang,
  [int]$InstallTimeoutSeconds = 1800,
  [int]$WorkflowTimeoutSeconds = 7200,
  [int]$AppStartTimeoutSeconds = 900,
  [string]$ProofProfileParent,
  [switch]$SentinelCleanupSelfTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$script:RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$script:ProducerPath = [IO.Path]::GetFullPath($MyInvocation.MyCommand.Path)
$script:EvidenceRoot = [IO.Path]::GetFullPath($EvidenceDir)
$script:UserDataRoot = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.voxvulgi.voxvulgi'
$script:RuntimeRoot = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'com.voxvulgi.voxvulgi\runtime'
$script:DataRoot = $script:UserDataRoot
$script:MountedImage = $null
$script:OwnedAppProcess = $null
$script:OwnedBridge = $null
$script:OwnedProofProfiles = [Collections.Generic.List[string]]::new()
$script:ProofProfileParent = if ([string]::IsNullOrWhiteSpace($ProofProfileParent)) { Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'voxvulgi_offline_acceptance' } else { [IO.Path]::GetFullPath($ProofProfileParent) }
$script:OwnedUpdateProcesses = [Collections.Generic.List[Diagnostics.Process]]::new()
$script:OwnedManagedSentinels = [Collections.Generic.List[object]]::new()
$script:ProofPassed = $false
$script:TranscriptStarted = $false

if (-not ('VoxVulgi.OfflineProofNative' -as [type])) {
  Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
namespace VoxVulgi {
  [StructLayout(LayoutKind.Sequential)]
  public struct FILE_ID_128 {
    [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
    public byte[] Identifier;
  }
  [StructLayout(LayoutKind.Sequential)]
  public struct FILE_ID_INFO {
    public ulong VolumeSerialNumber;
    public FILE_ID_128 FileId;
  }
  public static class OfflineProofNative {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern SafeFileHandle CreateFileW(
      string fileName, uint desiredAccess, uint shareMode, IntPtr securityAttributes,
      uint creationDisposition, uint flagsAndAttributes, IntPtr templateFile);
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool GetFileInformationByHandleEx(
      SafeFileHandle file, int fileInformationClass, out FILE_ID_INFO fileInformation, uint bufferSize);
    public delegate bool EnumWindowsCallback(IntPtr window, IntPtr parameter);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr parameter);
    [DllImport("user32.dll", SetLastError = true)]
    public static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern int GetWindowTextW(IntPtr window, System.Text.StringBuilder text, int capacity);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    public static IntPtr[] FindProcessWindows(uint processId, string title) {
      var found = new System.Collections.Generic.List<IntPtr>();
      EnumWindows((window, parameter) => {
        uint owner;
        GetWindowThreadProcessId(window, out owner);
        if (owner == processId) {
          var text = new System.Text.StringBuilder(256);
          GetWindowTextW(window, text, text.Capacity);
          if (text.ToString() == title) { found.Add(window); }
        }
        return true;
      }, IntPtr.Zero);
      return found.ToArray();
    }
  }
}
'@
}

function Step([string]$Message) { Write-Host ("[{0}] {1}" -f [DateTime]::UtcNow.ToString('o'), $Message) }

function Assert-Leaf([string]$Path, [string]$Label) {
  $item = Get-Item -LiteralPath ([IO.Path]::GetFullPath($Path)) -Force -ErrorAction SilentlyContinue
  if (-not $item -or $item.PSIsContainer -or $item.Length -le 0 -or (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) { throw "$Label is missing, empty, or linked: $Path" }
  return $item
}

function Sha256([string]$Path) {
  $stream = [IO.File]::OpenRead($Path)
  try {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '').ToUpperInvariant() }
    finally { $sha.Dispose() }
  } finally { $stream.Dispose() }
}

function Hash-Text([string]$Text) {
  $sha = [Security.Cryptography.SHA256]::Create()
  try { return ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text))) -replace '-', '').ToUpperInvariant() }
  finally { $sha.Dispose() }
}

function Write-Utf8([string]$Path, [string]$Text) {
  [IO.Directory]::CreateDirectory((Split-Path -Parent $Path)) | Out-Null
  [IO.File]::WriteAllText($Path, $Text, [Text.UTF8Encoding]::new($false))
}

function Write-Json([string]$Path, [object]$Value) { Write-Utf8 $Path (($Value | ConvertTo-Json -Depth 30) + "`n") }

function Invoke-Checked([string]$Exe, [string[]]$Arguments, [string]$Label, [string]$WorkingDirectory) {
  Step $Label
  $startInfo = [Diagnostics.ProcessStartInfo]::new($Exe)
  $startInfo.UseShellExecute = $false
  $startInfo.CreateNoWindow = $true
  $startInfo.WorkingDirectory = $WorkingDirectory
  $startInfo.RedirectStandardInput = $true
  $startInfo.RedirectStandardOutput = $true
  $startInfo.RedirectStandardError = $true
  foreach ($argument in $Arguments) { $startInfo.ArgumentList.Add($argument) }
  $process = [Diagnostics.Process]::Start($startInfo)
  $process.StandardInput.Close()
  $stdout = $process.StandardOutput.ReadToEndAsync()
  $stderr = $process.StandardError.ReadToEndAsync()
  if (-not $process.WaitForExit(1800 * 1000)) {
    try { $process.Kill($true); $process.WaitForExit() } catch { }
    throw "$Label exceeded its bounded 1800-second timeout."
  }
  $output = @($stdout.Result, $stderr.Result) -join "`n"
  if ($process.ExitCode -ne 0) { throw "$Label failed with exit code $($process.ExitCode): $output" }
  return $output.TrimEnd()
}

function Invoke-BoundedProcess([string]$Exe, [string[]]$Arguments, [int]$TimeoutSeconds, [string]$Label, [hashtable]$Environment = @{}) {
  $startInfo = [Diagnostics.ProcessStartInfo]::new($Exe)
  $startInfo.UseShellExecute = $false
  $startInfo.CreateNoWindow = $true
  foreach ($argument in $Arguments) { $startInfo.ArgumentList.Add($argument) }
  foreach ($name in $Environment.Keys) { $startInfo.Environment[$name] = [string]$Environment[$name] }
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $process = [Diagnostics.Process]::Start($startInfo)
  if (-not $process.WaitForExit($TimeoutSeconds * 1000)) {
    try { $process.Kill($true) } catch { }
    throw "$Label exceeded its bounded $TimeoutSeconds-second timeout."
  }
  $watch.Stop()
  return [ordered]@{ exit_code = $process.ExitCode; elapsed_seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 3); pid = $process.Id }
}

function Assert-CleanStandardUserSession {
  $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
  $principal = [Security.Principal.WindowsPrincipal]::new($identity)
  $isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
  if ($isAdmin) { throw 'Runtime proof must run in a non-elevated standard-user session; the current token is administrative.' }
  if (-not $identity.User.Value.Equals($ExpectedStandardUserSid, [StringComparison]::OrdinalIgnoreCase)) { throw "Current SID $($identity.User.Value) does not equal explicit clean-session SID $ExpectedStandardUserSid." }
  if ((Test-Path -LiteralPath $script:UserDataRoot) -or (Test-Path -LiteralPath $script:RuntimeRoot)) {
    throw "Clean-profile predecessor failed: VoxVulgi user-data or managed runtime already exists for this account."
  }
  return [ordered]@{ user = $identity.Name; sid = $identity.User.Value; administrative = $false; profile = [Environment]::GetFolderPath('UserProfile'); appdata = [Environment]::GetFolderPath('ApplicationData') }
}

function Get-SelectedRuntimeGenerationRoot {
  $pointerPath = Join-Path $script:RuntimeRoot 'current.json'
  Assert-Leaf $pointerPath 'Selected runtime pointer' | Out-Null
  $pointer = Get-Content -Raw -LiteralPath $pointerPath | ConvertFrom-Json
  if ([int]$pointer.schema_version -ne 1 -or [string]$pointer.runtime_id -notmatch '^runtime_[a-z0-9]{24}$' -or [string]$pointer.manifest_sha256 -notmatch '^[a-f0-9]{64}$') {
    throw 'Selected runtime pointer contract is invalid.'
  }
  $generation = [IO.Path]::GetFullPath((Join-Path $script:RuntimeRoot ("generations\" + [string]$pointer.runtime_id)))
  $manifest = Join-Path $generation 'runtime_manifest.json'
  Assert-Leaf $manifest 'Selected runtime manifest' | Out-Null
  if (-not (Sha256 $manifest).Equals([string]$pointer.manifest_sha256, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Selected runtime manifest hash differs from current.json.'
  }
  return $generation
}

function Get-NetworkIsolationSample([string]$Phase) {
  $adapterCommand = Get-Command Get-NetAdapter -ErrorAction SilentlyContinue
  $routeCommand = Get-Command Get-NetRoute -ErrorAction SilentlyContinue
  if (-not $adapterCommand -or -not $routeCommand) { throw 'OS network-isolation proof requires Get-NetAdapter and Get-NetRoute.' }
  $adapters = @(Get-NetAdapter -IncludeHidden -ErrorAction Stop | Select-Object Name,InterfaceDescription,Status,MacAddress,ifIndex)
  $up = @($adapters | Where-Object { $_.Status -eq 'Up' -and $_.InterfaceDescription -notmatch '(?i)loopback' })
  $defaultRoutes = @(Get-NetRoute -ErrorAction Stop | Where-Object { ($_.DestinationPrefix -eq '0.0.0.0/0' -or $_.DestinationPrefix -eq '::/0') -and $_.State -eq 'Alive' })
  if ($up.Count -ne 0 -or $defaultRoutes.Count -ne 0) { throw "OS network isolation is not active during ${Phase}: up_adapters=$($up.Count) live_default_routes=$($defaultRoutes.Count)." }
  return [ordered]@{ phase = $Phase; sampled_at_utc = [DateTime]::UtcNow.ToString('o'); up_non_loopback_adapters = 0; live_default_routes = 0; adapters = $adapters }
}

function Get-CanonicalFirewallAttestation {
  foreach ($commandName in @('Get-NetFirewallRule', 'Get-NetFirewallAddressFilter', 'Get-NetFirewallPortFilter', 'Get-NetFirewallApplicationFilter', 'Get-NetFirewallSecurityFilter')) {
    if (-not (Get-Command $commandName -ErrorAction SilentlyContinue)) { throw "Canonical offline firewall attestation requires $commandName." }
  }
  $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  $expectedSid = 'S-1-5-21-2370410842-3027139146-3066324494-1005'
  if (-not $sid.Equals($expectedSid, [StringComparison]::OrdinalIgnoreCase) -or -not $sid.Equals($ExpectedStandardUserSid, [StringComparison]::OrdinalIgnoreCase)) { throw "Firewall attestation SID mismatch: current=$sid canonical=$expectedSid explicit=$ExpectedStandardUserSid" }
  $sddl = "O:LSD:(A;;CC;;;$expectedSid)"
  $specs = @(
    [ordered]@{ display = 'codex_sandbox_offline_block_outbound'; name = '{D37A1446-27F8-4C29-88B3-08279B45F521}'; remote = @('0.0.0.0-126.255.255.255','128.0.0.0-255.255.255.255','::','::2-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff'); protocol = 'Any'; remote_port = 'Any' },
    [ordered]@{ display = 'codex_sandbox_offline_block_loopback_tcp'; name = '{354E02C4-0023-4EAC-B8FD-40964970035D}'; remote = @('127.0.0.0/255.0.0.0','::/127'); protocol = 'TCP'; remote_port = '1-65535' },
    [ordered]@{ display = 'codex_sandbox_offline_block_loopback_udp'; name = '{EAEA5A30-F955-412B-AC59-1C81BAAEBD68}'; remote = @('127.0.0.0/255.0.0.0','::/127'); protocol = 'UDP'; remote_port = 'Any' }
  )
  $rows = [Collections.Generic.List[object]]::new()
  foreach ($spec in $specs) {
    $rule = Get-NetFirewallRule -Name $spec.name -ErrorAction Stop
    if (@($rule).Count -ne 1 -or [string]$rule.DisplayName -cne $spec.display -or [string]$rule.Enabled -ne 'True' -or [string]$rule.Direction -ne 'Outbound' -or [string]$rule.Action -ne 'Block' -or [string]$rule.Profile -ne 'Any') { throw "Canonical offline firewall rule mismatch: $($spec.name)" }
    $address = Get-NetFirewallAddressFilter -AssociatedNetFirewallRule $rule -ErrorAction Stop
    $actualRemote = @($address.RemoteAddress | ForEach-Object { [string]$_ } | Sort-Object)
    $expectedRemote = @($spec.remote | Sort-Object)
    if (($actualRemote -join "`n") -cne ($expectedRemote -join "`n")) { throw "Canonical offline firewall address filter mismatch: $($spec.name)" }
    $port = Get-NetFirewallPortFilter -AssociatedNetFirewallRule $rule -ErrorAction Stop
    if ([string]$port.Protocol -cne [string]$spec.protocol -or [string]$port.RemotePort -cne [string]$spec.remote_port) { throw "Canonical offline firewall protocol/port filter mismatch: $($spec.name)" }
    $application = Get-NetFirewallApplicationFilter -AssociatedNetFirewallRule $rule -ErrorAction Stop
    if ([string]$application.Program -cne 'Any') { throw "Canonical offline firewall application filter mismatch: $($spec.name)" }
    $security = Get-NetFirewallSecurityFilter -AssociatedNetFirewallRule $rule -ErrorAction Stop
    if ([string]$security.LocalUser -cne $sddl) { throw "Canonical offline firewall SID security filter mismatch: $($spec.name)" }
    $rows.Add([ordered]@{ name = [string]$rule.Name; display_name = [string]$rule.DisplayName; enabled = $true; direction = 'Outbound'; action = 'Block'; profile = 'Any'; program = 'Any'; local_user_sddl = [string]$security.LocalUser; remote_address = $actualRemote; protocol = [string]$port.Protocol; remote_port = [string]$port.RemotePort })
  }
  return [ordered]@{ schema = 'voxvulgi.offline_firewall_attestation.v1'; user = 'CodexSandboxOffline'; sid = $sid; rules = $rows; verdict = 'passed' }
}

function Assert-AsInvokerManifest([string]$Binary, [string]$Label) {
  $manifest = Join-Path $script:EvidenceRoot ("manifest_{0}.xml" -f ([IO.Path]::GetFileNameWithoutExtension($Binary)))
  if (Test-Path -LiteralPath $manifest) { throw "Fresh manifest target already exists: $manifest" }
  Invoke-Checked $MtPath @('-nologo', '-inputresource:' + $Binary + ';#1', '-out:' + $manifest) "Extract $Label PE manifest" $script:EvidenceRoot | Out-Null
  $text = [IO.File]::ReadAllText($manifest)
  if ($text -notmatch 'requestedExecutionLevel\s+level\s*=\s*["'']asInvoker["'']' -or $text -match '(?i)requireAdministrator|highestAvailable') { throw "$Label PE manifest is not independently asInvoker." }
  return [ordered]@{ path = $manifest; sha256 = Sha256 $manifest; execution_level = 'asInvoker' }
}

function Get-TreeIdentity([string[]]$Roots, [string[]]$Prefixes) {
  $lines = [Collections.Generic.List[string]]::new()
  [int]$files = 0
  [int]$directories = 0
  [int64]$bytes = 0
  for ($i = 0; $i -lt $Roots.Count; $i++) {
    $root = [IO.Path]::GetFullPath($Roots[$i]).TrimEnd('\')
    $prefix = $Prefixes[$i].TrimEnd('/')
    if (-not (Test-Path -LiteralPath $root -PathType Container)) { $lines.Add("M`t$prefix/"); continue }
    $lines.Add("D`t$prefix/"); $directories++
    foreach ($directory in @(Get-ChildItem -LiteralPath $root -Recurse -Directory -Force | Sort-Object FullName)) {
      if (($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Protected tree contains linked directory: $($directory.FullName)" }
      $relative = $directory.FullName.Substring($root.Length).TrimStart('\').Replace('\', '/')
      $lines.Add("D`t$prefix/$relative/"); $directories++
    }
    foreach ($file in @(Get-ChildItem -LiteralPath $root -Recurse -File -Force | Sort-Object FullName)) {
      if (($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Protected tree contains linked file: $($file.FullName)" }
      $relative = $file.FullName.Substring($root.Length).TrimStart('\').Replace('\', '/')
      $lines.Add("F`t$prefix/$relative`t$($file.Length)`t$(Sha256 $file.FullName)")
      $files++; $bytes += [int64]$file.Length
    }
  }
  return [ordered]@{ sha256 = Hash-Text (($lines | Sort-Object) -join "`n"); file_count = $files; directory_count = $directories; bytes = $bytes }
}

function Get-RetainedTreeIdentity([string]$Root, [string[]]$ExcludedRelativeRoots = @()) {
  # Relative path, size and SHA-256 of every file, plus every directory, below $Root. The
  # SurrealDB store is a folder of files: it is hashed here only while no VoxVulgi process owns
  # it, and it is never opened as a database by this script.
  $rootFull = [IO.Path]::GetFullPath($Root).TrimEnd('\')
  $rootItem = Get-Item -LiteralPath $rootFull -Force -ErrorAction SilentlyContinue
  if (-not $rootItem -or -not $rootItem.PSIsContainer -or (($rootItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) { throw "Retained-data tree root is missing or linked: $rootFull" }
  $excluded = @($ExcludedRelativeRoots | ForEach-Object { $_.Replace('\', '/').Trim('/').ToLowerInvariant() } | Sort-Object -Unique)
  $records = [Collections.Generic.List[string]]::new()
  [int64]$bytes = 0
  [int]$files = 0
  [int]$directories = 0
  $pending = [Collections.Generic.Stack[string]]::new()
  $pending.Push($rootFull)
  while ($pending.Count -gt 0) {
    $directory = $pending.Pop()
    foreach ($item in @(Get-ChildItem -LiteralPath $directory -Force)) {
      $relative = $item.FullName.Substring($rootFull.Length).TrimStart('\').Replace('\', '/')
      if ($excluded -ccontains $relative.ToLowerInvariant()) { continue }
      if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Retained-data tree contains a linked/reparse entry: $($item.FullName)" }
      if ($item.PSIsContainer) {
        $records.Add("D`t$relative`n"); $directories++
        $pending.Push($item.FullName)
      } else {
        $records.Add("F`t$relative`t$($item.Length)`t$((Sha256 $item.FullName).ToLowerInvariant())`n")
        $files++; $bytes += [int64]$item.Length
      }
    }
  }
  $array = $records.ToArray()
  [Array]::Sort($array, [StringComparer]::Ordinal)
  return [ordered]@{ excluded_relative_roots = $excluded; file_count = $files; directory_count = $directories; byte_count = $bytes; tree_sha256 = (Hash-Text ($array -join '')).ToLowerInvariant(); identity_contract = 'sha256_records_v1' }
}

function Get-ManagedPayloadRoots {
  $generation = Get-SelectedRuntimeGenerationRoot
  return [ordered]@{
    tools = Join-Path $generation 'tools'
    models = Join-Path $generation 'models'
    huggingface = Join-Path $generation 'cache\huggingface'
    voice_backends = Join-Path $generation 'voice_backends'
  }
}

function Get-ManagedPayloadTreeIdentity([string]$Root) {
  $rootFull = [IO.Path]::GetFullPath($Root).TrimEnd('\')
  $rootItem = Get-Item -LiteralPath $rootFull -Force -ErrorAction SilentlyContinue
  if (-not $rootItem -or -not $rootItem.PSIsContainer -or (($rootItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) { throw "Managed payload identity root is missing or linked: $rootFull" }
  $records = [Collections.Generic.List[string]]::new()
  [int64]$bytes = 0
  [int]$files = 0
  [int]$directories = 0
  [int]$emptyFiles = 0
  foreach ($item in @(Get-ChildItem -LiteralPath $rootFull -Recurse -Force)) {
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Managed payload tree contains a linked/reparse entry: $($item.FullName)" }
    $relative = $item.FullName.Substring($rootFull.Length).TrimStart('\').Replace('\', '/')
    if ($relative.Contains(':') -or $relative.StartsWith('/') -or $relative -match '(^|/)\.\.(/|$)') { throw "Unsafe managed payload relative path: $relative" }
    if ($item.PSIsContainer) {
      $records.Add("D`t$relative`n"); $directories++
    } else {
      $hash = (Sha256 $item.FullName).ToLowerInvariant()
      $records.Add("F`t$relative`t$($item.Length)`t$hash`n")
      $files++; $bytes += [int64]$item.Length; if ($item.Length -eq 0) { $emptyFiles++ }
    }
  }
  $array = $records.ToArray()
  [Array]::Sort($array, [StringComparer]::Ordinal)
  $sha = [Security.Cryptography.SHA256]::Create()
  try { $treeHash = ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($array -join '')))) -replace '-', '').ToLowerInvariant() }
  finally { $sha.Dispose() }
  return [ordered]@{ path = $rootFull; file_count = $files; directory_count = $directories; byte_count = $bytes; empty_file_count = $emptyFiles; tree_sha256 = $treeHash; identity_contract = 'sha256_records_v1' }
}

function Get-ManagedPayloadSnapshot([string]$Label) {
  $snapshot = [ordered]@{}
  foreach ($entry in (Get-ManagedPayloadRoots).GetEnumerator()) {
    $name = [string]$entry.Key
    $path = [IO.Path]::GetFullPath([string]$entry.Value)
    $snapshot[$name] = [ordered]@{
      path = $path
      directory_identity = Get-ProofDirectoryIdentity $path "$Label managed root $name"
      tree_identity = Get-ManagedPayloadTreeIdentity $path
    }
  }
  return $snapshot
}

function Assert-ManagedTreeIdentityEqual([object]$Expected, [object]$Actual, [string]$Label) {
  foreach ($field in @('path', 'file_count', 'directory_count', 'byte_count', 'empty_file_count', 'tree_sha256', 'identity_contract')) {
    if ([string]$Expected.$field -cne [string]$Actual.$field) { throw "$Label differs at $field." }
  }
}

function Add-ManagedPayloadRefreshSentinels {
  $rows = [ordered]@{}
  $nonce = [Guid]::NewGuid().ToString('N')
  foreach ($entry in (Get-ManagedPayloadRoots).GetEnumerator()) {
    $name = [string]$entry.Key
    $root = [IO.Path]::GetFullPath([string]$entry.Value)
    $path = Join-Path $root ".voxvulgi_stale_update_probe_${nonce}.txt"
    if (Test-Path -LiteralPath $path) { throw "Fresh update sentinel already exists: $path" }
    $script:OwnedManagedSentinels.Add([ordered]@{
      path = [IO.Path]::GetFullPath($path)
      root_path = $root
      root_identity = Get-ProofDirectoryIdentity $root "Managed-root sentinel owner $name"
    })
    Write-Utf8 $path "stale managed-root update probe $name $nonce`n"
    Assert-Leaf $path "Managed-root update sentinel $name" | Out-Null
    $rows[$name] = [ordered]@{ path = $path; sha256 = Sha256 $path; bytes = [int64](Get-Item -LiteralPath $path).Length }
  }
  return $rows
}

function Assert-ManagedPayloadRefresh([object]$CleanBaseline, [object]$BeforeUpdate, [object]$Sentinels, [object]$AfterUpdate) {
  $names = @('tools', 'models', 'huggingface', 'voice_backends')
  foreach ($name in $names) {
    foreach ($collection in @($CleanBaseline, $BeforeUpdate, $Sentinels, $AfterUpdate)) {
      if ($null -eq $collection.$name) { throw "Managed-root refresh proof is missing $name." }
    }
    $beforeId = $BeforeUpdate.$name.directory_identity
    $afterId = $AfterUpdate.$name.directory_identity
    if (-not (Normalize-CanonicalPath ([string]$beforeId.canonical_path)).Equals((Normalize-CanonicalPath ([string]$afterId.canonical_path)), [StringComparison]::OrdinalIgnoreCase) -or
        [string]$beforeId.volume_serial -cne [string]$afterId.volume_serial -or
        [string]$beforeId.file_id -ceq [string]$afterId.file_id) { throw "Update did not replace the managed-root directory identity for $name." }
    $sentinelPath = [IO.Path]::GetFullPath([string]$Sentinels.$name.path)
    if (Test-Path -LiteralPath $sentinelPath) { throw "Update retained the stale managed-root sentinel for $name." }
    Assert-ManagedTreeIdentityEqual $CleanBaseline.$name.tree_identity $AfterUpdate.$name.tree_identity "Updated $name tree versus exact clean candidate install"
  }
  return [ordered]@{
    contract = 'voxvulgi.managed_payload_update_refresh.v1'
    root_names = $names
    clean_candidate_baseline = $CleanBaseline
    before_update_with_sentinels = $BeforeUpdate
    sentinels = $Sentinels
    after_update = $AfterUpdate
    every_root_directory_replaced = $true
    every_stale_sentinel_removed = $true
    every_final_tree_matches_clean_candidate = $true
  }
}

function Start-ManagedUpdateProcessProbes([string]$InstalledBinary) {
  $managed = Get-ManagedPayloadRoots
  $definitions = @(
    [ordered]@{
      name = 'portable_python_helper'
      path = Join-Path $managed.tools 'python\runtime_main\python.exe'
      arguments = @('-c', 'import time; time.sleep(7200)')
      keep_stdin_open = $false
    },
    [ordered]@{
      name = 'yt_dlp_downloader'
      path = Join-Path $managed.tools 'yt-dlp\yt-dlp.exe'
      arguments = @('--ignore-config', '--batch-file', '-')
      keep_stdin_open = $true
    },
    [ordered]@{
      # The app's own database server, started the way no profile is touched: an in-memory
      # store on an ephemeral loopback port. The installer must close it at its exact
      # installed path before the core setup replaces that file.
      name = 'installed_surreal_server'
      path = Join-Path (Split-Path -Parent $InstalledBinary) 'runtime\surrealdb\surreal.exe'
      arguments = @('start', 'memory', '--bind=127.0.0.1:0', '--unauthenticated', '--deny-net', '--log=error')
      keep_stdin_open = $false
    }
  )
  $rows = [Collections.Generic.List[object]]::new()
  foreach ($definition in $definitions) {
    $path = (Assert-Leaf ([string]$definition.path) "Managed update process $($definition.name)").FullName
    $startInfo = [Diagnostics.ProcessStartInfo]::new($path)
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    if ($definition.keep_stdin_open -eq $true) { $startInfo.RedirectStandardInput = $true }
    foreach ($argument in @($definition.arguments)) { $startInfo.ArgumentList.Add([string]$argument) }
    $process = [Diagnostics.Process]::Start($startInfo)
    $script:OwnedUpdateProcesses.Add($process)
    if ($process.WaitForExit(1000)) { throw "Managed update process exited before the update gate: $($definition.name), exit=$($process.ExitCode)" }
    $observed = Get-CimInstance Win32_Process -Filter "ProcessId=$($process.Id)" -ErrorAction Stop
    if ($null -eq $observed -or [string]::IsNullOrWhiteSpace([string]$observed.ExecutablePath) -or
        -not (Normalize-CanonicalPath ([string]$observed.ExecutablePath)).Equals((Normalize-CanonicalPath $path), [StringComparison]::OrdinalIgnoreCase)) { throw "Managed update process executable identity mismatch: $($definition.name)" }
    $rows.Add([ordered]@{ name = [string]$definition.name; pid = $process.Id; executable_path = Normalize-CanonicalPath $path; probe_started_at_utc = $process.StartTime.ToUniversalTime().ToString('o'); probe_started_stopwatch_ticks = [Diagnostics.Stopwatch]::GetTimestamp(); active_after_start = $true; bounded_probe_lifetime_seconds = 7200 })
  }
  return $rows.ToArray()
}

function Assert-ManagedUpdateProcessProbesActiveAtLaunch([object[]]$Rows) {
  $checkedAtUtc = [DateTime]::UtcNow
  $checkedAtTicks = [Diagnostics.Stopwatch]::GetTimestamp()
  $observedRows = [Collections.Generic.List[object]]::new()
  foreach ($row in $Rows) {
    $process = @($script:OwnedUpdateProcesses | Where-Object { $_.Id -eq [int]$row.pid })
    if ($process.Count -ne 1 -or $process[0].HasExited) { throw "Managed update process is not alive at the installer launch boundary: $($row.name)" }
    $observed = Get-CimInstance Win32_Process -Filter "ProcessId=$($row.pid)" -ErrorAction Stop
    if ($null -eq $observed -or [string]::IsNullOrWhiteSpace([string]$observed.ExecutablePath) -or
        -not (Normalize-CanonicalPath ([string]$observed.ExecutablePath)).Equals((Normalize-CanonicalPath ([string]$row.executable_path)), [StringComparison]::OrdinalIgnoreCase)) { throw "Managed update process executable changed at the installer launch boundary: $($row.name)" }
    $observedRows.Add([ordered]@{ name = [string]$row.name; pid = [int]$row.pid; executable_path = [string]$row.executable_path; active = $true })
  }
  return [ordered]@{ checked_at_utc = $checkedAtUtc.ToString('o'); checked_at_stopwatch_ticks = $checkedAtTicks; processes = $observedRows.ToArray(); all_active = $true }
}

function Complete-ManagedUpdateProcessProbes([object[]]$Rows, [object]$LaunchBoundary, [DateTime]$InstallerStartedAtUtc, [int64]$InstallerStartedTicks, [DateTime]$InstallerFinishedAtUtc, [int64]$InstallerFinishedTicks) {
  if ($LaunchBoundary.all_active -ne $true -or [int64]$LaunchBoundary.checked_at_stopwatch_ticks -gt $InstallerStartedTicks) { throw 'Managed update process launch-boundary timing is invalid.' }
  $completed = [Collections.Generic.List[object]]::new()
  foreach ($row in $Rows) {
    $process = @($script:OwnedUpdateProcesses | Where-Object { $_.Id -eq [int]$row.pid })
    if ($process.Count -ne 1) { throw "Managed update process ownership is ambiguous: $($row.name)" }
    if (-not $process[0].WaitForExit(10000)) { throw "Installer did not close the managed update process: $($row.name) pid=$($row.pid)" }
    $exitTime = $process[0].ExitTime.ToUniversalTime()
    if ($exitTime -lt $InstallerStartedAtUtc -or $exitTime -gt $InstallerFinishedAtUtc) { throw "Managed update process exit was outside the successful installer execution window: $($row.name)" }
    $completed.Add([ordered]@{
      name = [string]$row.name
      pid = [int]$row.pid
      executable_path = [string]$row.executable_path
      probe_started_at_utc = [string]$row.probe_started_at_utc
      probe_started_stopwatch_ticks = [int64]$row.probe_started_stopwatch_ticks
      active_at_installer_launch = $true
      exited_after_update = $true
      exit_time_utc = $exitTime.ToString('o')
      exit_within_installer_window = $true
      exit_code = [int]$process[0].ExitCode
      bounded_probe_lifetime_seconds = [int]$row.bounded_probe_lifetime_seconds
    })
  }
  return [ordered]@{
    contract = 'voxvulgi.managed_runtime_update_shutdown.v1'
    launch_boundary = $LaunchBoundary
    installer_window = [ordered]@{ started_at_utc = $InstallerStartedAtUtc.ToString('o'); finished_at_utc = $InstallerFinishedAtUtc.ToString('o'); started_stopwatch_ticks = $InstallerStartedTicks; finished_stopwatch_ticks = $InstallerFinishedTicks }
    processes = $completed.ToArray()
    all_active_at_installer_launch = $true
    all_exited_within_installer_window = $true
  }
}

function Assert-ManagedRuntimeDurableClosure([string]$LogPath, [object[]]$ProcessRows) {
  $text = [IO.File]::ReadAllText($LogPath)
  $lines = @($text -split '\r?\n')
  $bindings = [Collections.Generic.List[object]]::new()
  foreach ($row in $ProcessRows) {
    $eventPattern = 'event=owned_runtime_match\s+pid={0}\s+path="(?<path>[^"]+)"\s+close_requested=true(?:\s|$)' -f [int]$row.pid
    $matches = @($lines | Where-Object { $_ -match $eventPattern })
    if ($matches.Count -ne 1) { throw "Update durable log lacks one exact close-request event for managed process $($row.name)." }
    $match = [regex]::Match($matches[0], 'path="(?<path>[^"]+)"')
    if (-not (Normalize-CanonicalPath $match.Groups['path'].Value).Equals((Normalize-CanonicalPath ([string]$row.executable_path)), [StringComparison]::OrdinalIgnoreCase)) { throw "Update durable log managed-process path differs for $($row.name)." }
    $bindings.Add([ordered]@{ name = [string]$row.name; pid = [int]$row.pid; executable_path = [string]$row.executable_path; event_line_sha256 = Hash-Text $matches[0] })
  }
  $returned = @($lines | Where-Object { $_ -match 'event=close_owned_runtimes_returned\s+initial_matches=(?<initial>\d+)\s+remaining_matches=0\s+exit_code=0(?:\s|$)' })
  if ($returned.Count -ne 1 -or [int]([regex]::Match($returned[0], 'initial_matches=(?<value>\d+)').Groups['value'].Value) -lt $ProcessRows.Count) { throw 'Update durable log does not prove every exact-path managed runtime was closed.' }
  return [ordered]@{ contract = 'voxvulgi.managed_runtime_durable_log_closure.v1'; log_path = [IO.Path]::GetFullPath($LogPath); log_sha256 = Sha256 $LogPath; process_bindings = $bindings.ToArray(); close_returned_event_sha256 = Hash-Text $returned[0]; verified = $true }
}

function Assert-InstallerDurability([string]$Version, [string]$Label) {
  $diagnostics = Join-Path $script:DataRoot 'diagnostics\installer'
  $latest = Join-Path $diagnostics "installer_${Version}_latest.log"
  Assert-Leaf $latest "$Label latest installer log" | Out-Null
  $pattern = '(?im)event=terminal\s+outcome=success\s+transaction_active=false(?:\s|$)'
  if ([IO.File]::ReadAllText($latest) -notmatch $pattern) { throw "$Label latest installer log lacks a success terminal." }
  $finals = @(Get-ChildItem -LiteralPath $diagnostics -File -Filter "installer_${Version}_*.log" | Where-Object { $_.Name -ne "installer_${Version}_latest.log" -and [IO.File]::ReadAllText($_.FullName) -match $pattern } | Sort-Object LastWriteTimeUtc -Descending)
  if ($finals.Count -eq 0) { throw "$Label timestamped final installer log is missing." }
  if ((Sha256 $latest) -ne (Sha256 $finals[0].FullName)) { throw "$Label latest and timestamped final logs are not byte-identical." }
  $terminalText = [IO.File]::ReadAllText($finals[0].FullName)
  if ($Label -eq 'clean install') {
    if ($terminalText -notmatch '(?m)event=core_installer_launch\b[^\r\n]*\bmode=clean\s+passive=false\s+no_shortcuts=false\s+normal_shortcut_creation=true(?:\s|$)') { throw 'Clean install durable log does not prove clean core parameters and normal shortcut creation.' }
  } elseif ($Label -eq 'update install') {
    if ($terminalText -notmatch '(?m)event=core_installer_launch\b[^\r\n]*\bmode=update\s+passive=true\s+no_shortcuts=true\s+normal_shortcut_creation=false(?:\s|$)') { throw 'Update durable log does not prove passive update/no-shortcuts parameters.' }
  }
  $journal = Join-Path $script:RuntimeRoot 'installer_transactions\offline_install_journal.ini'
  if (Test-Path -LiteralPath $journal) { throw "$Label left the canonical transaction journal." }
  $transactionRoot = Join-Path $script:RuntimeRoot 'installer_transactions'
  if ((Test-Path -LiteralPath $transactionRoot) -and @(Get-ChildItem -LiteralPath $transactionRoot -Force | Where-Object Name -like 'generation_*').Count) { throw "$Label leaked a live transaction generation." }
  $safeLabel = $Label.Replace(' ', '_')
  $latestSnapshot = Join-Path $script:EvidenceRoot ("durable_{0}_latest_snapshot.log" -f $safeLabel)
  $finalSnapshot = Join-Path $script:EvidenceRoot ("durable_{0}_final_snapshot.log" -f $safeLabel)
  if ((Test-Path -LiteralPath $latestSnapshot) -or (Test-Path -LiteralPath $finalSnapshot)) { throw "$Label durable snapshot targets are not fresh." }
  [IO.File]::Copy($latest, $latestSnapshot, $false)
  [IO.File]::Copy($finals[0].FullName, $finalSnapshot, $false)
  return [ordered]@{
    canonical_latest = $latest; canonical_final = $finals[0].FullName
    latest_snapshot = [ordered]@{ path = $latestSnapshot; sha256 = Sha256 $latestSnapshot }
    final_snapshot = [ordered]@{ path = $finalSnapshot; sha256 = Sha256 $finalSnapshot }
    journal_cleared = $true; generation_cleared = $true
  }
}

function Get-InstalledPostcondition([string]$Version) {
  $registryPath = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\VoxVulgi'
  if (-not (Test-Path -LiteralPath $registryPath)) { throw 'Canonical HKCU uninstall registration is missing.' }
  $registry = Get-ItemProperty -LiteralPath $registryPath
  $binary = Join-Path ([string]$registry.InstallLocation) ([string]$registry.MainBinaryName)
  Assert-Leaf $binary 'Installed VoxVulgi binary' | Out-Null
  $fileVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo($binary).FileVersion
  if ([string]$registry.DisplayVersion -cne $Version -or ($fileVersion -cne $Version -and $fileVersion -cne "$Version.0")) { throw "Installed registry/binary version does not match $Version." }
  return [ordered]@{ registry_path = $registryPath; display_version = [string]$registry.DisplayVersion; install_location = [string]$registry.InstallLocation; main_binary_name = [string]$registry.MainBinaryName; generation = [string]$registry.OfflineInstallGeneration; binary_path = $binary; binary_sha256 = Sha256 $binary; binary_version = $fileVersion }
}

function Normalize-CanonicalPath([string]$Path) {
  $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
  if ($full.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) { return '\\' + $full.Substring(8) }
  if ($full.StartsWith('\\?\', [StringComparison]::OrdinalIgnoreCase)) { return $full.Substring(4) }
  return $full
}

function Assert-NoReparsePathChain([string]$Path, [string]$Label) {
  $cursor = Get-Item -LiteralPath ([IO.Path]::GetFullPath($Path)) -Force -ErrorAction Stop
  while ($null -ne $cursor) {
    if (($cursor.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "$Label contains a reparse component: $($cursor.FullName)" }
    if ($cursor -is [IO.DirectoryInfo]) { $cursor = $cursor.Parent }
    elseif ($cursor -is [IO.FileInfo]) { $cursor = $cursor.Directory }
    else { throw "$Label path-chain item has an unsupported filesystem type: $($cursor.GetType().FullName)" }
  }
}

function Get-ProofDirectoryIdentity([string]$Path, [string]$Label) {
  $item = Get-Item -LiteralPath ([IO.Path]::GetFullPath($Path)) -Force -ErrorAction SilentlyContinue
  if (-not $item -or -not $item.PSIsContainer) { throw "$Label is not an existing directory: $Path" }
  Assert-NoReparsePathChain $item.FullName $Label
  $handle = [VoxVulgi.OfflineProofNative]::CreateFileW(
    $item.FullName, 0x80, 0x3, [IntPtr]::Zero, 3, 0x02200000, [IntPtr]::Zero)
  if ($handle.IsInvalid) { throw "$Label could not be opened for FILE_ID_INFO: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
  try {
    $info = [VoxVulgi.FILE_ID_INFO]::new()
    $size = [uint32][Runtime.InteropServices.Marshal]::SizeOf([type][VoxVulgi.FILE_ID_INFO])
    if (-not [VoxVulgi.OfflineProofNative]::GetFileInformationByHandleEx($handle, 18, [ref]$info, $size)) {
      throw "$Label FILE_ID_INFO query failed: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
    }
    $fileId = -join @($info.FileId.Identifier | ForEach-Object { ([byte]$_).ToString('X2') })
    $volumeHex = ([uint64]$info.VolumeSerialNumber).ToString('X16')
    return [ordered]@{
      canonical_path = Normalize-CanonicalPath $item.FullName
      volume_serial = $volumeHex.Substring($volumeHex.Length - 8)
      file_id = $fileId
    }
  } finally { $handle.Dispose() }
}

function Assert-ProofIdentity([object]$Expected, [object]$Actual, [string]$Label) {
  if (-not (Normalize-CanonicalPath ([string]$Expected.canonical_path)).Equals((Normalize-CanonicalPath ([string]$Actual.canonical_path)), [StringComparison]::OrdinalIgnoreCase) -or
      [string]$Expected.volume_serial -cne [string]$Actual.volume_serial -or
      [string]$Expected.file_id -cne [string]$Actual.file_id) { throw "$Label FILE_ID_INFO identity changed." }
}

function Assert-ExactProofOutput([string]$ProofDir) {
  $expected = @('localization_export.zip','localized_dub.mkv','localized_dub.wav','proof_summary.json','voice_report.json') | Sort-Object
  $items = @(Get-ChildItem -LiteralPath $ProofDir -Force)
  $names = @($items | ForEach-Object { $_.Name } | Sort-Object)
  if (($names -join "`n") -cne ($expected -join "`n")) { throw "Offline proof output membership is not the exact canonical five files: $($names -join ', ')" }
  foreach ($item in $items) {
    if ($item.PSIsContainer -or $item.Length -le 0 -or (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) { throw "Offline proof output is not a nonempty regular non-reparse file: $($item.FullName)" }
    if (-not (Normalize-CanonicalPath $item.DirectoryName).Equals((Normalize-CanonicalPath $ProofDir), [StringComparison]::OrdinalIgnoreCase)) { throw "Offline proof output is not a direct child of the bound output directory: $($item.FullName)" }
  }
  return $names
}

function Assert-ProofArtifactSemantics([object]$Summary, [string]$ProofDir, [object]$ManagedRoots) {
  $jobsByType = @{}; foreach ($row in @($Summary.jobs)) { $jobsByType[[string]$row.job_type] = $row }
  $bindings = [ordered]@{ mix = 'mix_dub_preview_v1'; mux = 'mux_dub_preview_v1'; export_pack = 'export_pack_v1'; voice_report = 'dub_voice_preserving_v1' }
  $fileNames = [ordered]@{ mix = 'localized_dub.wav'; mux = 'localized_dub.mkv'; export_pack = 'localization_export.zip'; voice_report = 'voice_report.json' }
  foreach ($name in $bindings.Keys) {
    $artifact = $Summary.$name
    $job = $jobsByType[[string]$bindings[$name]]
    if ($null -eq $job -or [string]$artifact.producer_job_id -cne [string]$job.id) { throw "Offline proof $name producer_job_id is not bound to its exact succeeded proof job." }
    $artifactPath = Normalize-CanonicalPath ([string]$artifact.path)
    if (-not (Normalize-CanonicalPath (Split-Path -Parent $artifactPath)).Equals((Normalize-CanonicalPath $ProofDir), [StringComparison]::OrdinalIgnoreCase)) { throw "Offline proof $name artifact is not a direct child of the bound proof output." }
    if ([IO.Path]::GetFileName($artifactPath) -cne [string]$fileNames[$name]) { throw "Offline proof $name artifact filename is not canonical." }
  }

  $ffprobeCandidates = @(
    (Join-Path $ManagedRoots.tools 'ffmpeg\ffprobe.exe'),
    (Join-Path $ManagedRoots.tools 'ffmpeg\bin\ffprobe.exe')
  )
  $ffprobe = @($ffprobeCandidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf }) | Select-Object -First 1
  if (-not $ffprobe) { throw 'Independent offline proof MKV semantic validation requires installed ffprobe.exe.' }
  Assert-Leaf $ffprobe 'Installed ffprobe for offline proof validation' | Out-Null
  $probeText = Invoke-Checked $ffprobe @('-v','error','-show_entries','stream=index,codec_type,codec_name:stream_tags=language,title','-show_entries','format=format_name','-of','json',[string]$Summary.mux.path) 'Independently ffprobe offline proof MKV' $script:EvidenceRoot
  $probe = $probeText | ConvertFrom-Json
  if (-not @(([string]$probe.format.format_name).Split(',') | Where-Object { $_ -ceq 'matroska' }).Count) { throw 'Offline proof mux is not independently recognized as Matroska.' }
  foreach ($type in @('video','audio','subtitle')) { if (@($probe.streams | Where-Object { [string]$_.codec_type -ceq $type }).Count -eq 0) { throw "Offline proof mux lacks required $type stream." } }
  foreach ($stream in @($probe.streams | Where-Object { [string]$_.codec_type -in @('audio','subtitle') })) {
    if ([string]::IsNullOrWhiteSpace([string]$stream.tags.language) -or [string]::IsNullOrWhiteSpace([string]$stream.tags.title)) { throw "Offline proof mux $($stream.codec_type) stream lacks truthful language/title metadata." }
  }

  Invoke-Checked $SevenZipPath @('t','-y',[string]$Summary.export_pack.path) 'Integrity-test offline proof export ZIP' $script:EvidenceRoot | Out-Null
  $zipListing = Invoke-Checked $SevenZipPath @('l','-slt',[string]$Summary.export_pack.path) 'List offline proof export ZIP' $script:EvidenceRoot
  $zipMembers = @([regex]::Matches($zipListing, '(?im)^Path = (?<path>.+)$') | ForEach-Object { $_.Groups['path'].Value.Trim().Replace('\','/') })
  foreach ($required in @('dub_preview/mix_dub_preview_v1.wav','dub_preview/mux_dub_preview_v1.mkv','provenance/manifest.json')) { if ($zipMembers -cnotcontains $required) { throw "Offline proof export ZIP lacks required member $required" } }
  if (-not @($zipMembers | Where-Object { $_.StartsWith('subtitles/source.', [StringComparison]::Ordinal) }).Count -or -not @($zipMembers | Where-Object { $_.StartsWith('subtitles/translated.', [StringComparison]::Ordinal) }).Count) { throw 'Offline proof export ZIP lacks source or translated captions.' }
  foreach ($member in $zipMembers) { if ($member.StartsWith('/') -or $member.Contains(':') -or $member.Split('/') -contains '..') { throw "Offline proof export ZIP contains unsafe member $member" } }

  $voice = Get-Content -Raw -LiteralPath ([string]$Summary.voice_report.path) | ConvertFrom-Json
  if ([int]$voice.schema_version -ne 2 -or [string]$voice.outcome -cne 'succeeded' -or [string]$voice.proof_run_id -cne [string]$Summary.proof_run_id -or [string]$voice.producer_job_id -cne [string]$Summary.voice_report.producer_job_id) { throw 'Offline proof voice report run/outcome/producer contract is invalid.' }
  foreach ($field in @('backend_id','voice_clone_outcome','source_report_sha256')) { if ([string]::IsNullOrWhiteSpace([string]$voice.$field)) { throw "Offline proof voice report field is empty: $field" } }
  foreach ($field in @('kokoro_version','openvoice_version','cosyvoice_version','openvoice_models_dir')) { if ([string]::IsNullOrWhiteSpace([string]$voice.model_identity.$field)) { throw "Offline proof governed voice model identity is incomplete: $field" } }
  if ($voice.model_identity.openvoice_models_installed -ne $true -or [string]$voice.cache_identity.expected_lockfile_sha256 -notmatch '^[0-9a-fA-F]{64}$' -or [string]$voice.cache_identity.installed_lockfile_sha256 -notmatch '^[0-9a-fA-F]{64}$') { throw 'Offline proof governed voice model/cache identity is incomplete.' }
  if (-not (Normalize-CanonicalPath ([string]$voice.cache_identity.huggingface_cache_dir)).Equals((Normalize-CanonicalPath $ManagedRoots.huggingface), [StringComparison]::OrdinalIgnoreCase)) { throw 'Offline proof voice report Hugging Face cache identity escaped the installed payload copy.' }
  return [ordered]@{ mkv = $probe; zip_members = @($zipMembers | Sort-Object -Unique); voice = $voice; producer_bindings = $bindings }
}

function Update-OwnedProcessObservation([int]$RootPid, [hashtable]$Observed) {
  $rows = @(Get-CimInstance Win32_Process -ErrorAction Stop | Select-Object ProcessId,ParentProcessId,ExecutablePath,CreationDate)
  $owned = [Collections.Generic.HashSet[int]]::new(); $owned.Add($RootPid) | Out-Null
  do {
    $changed = $false
    foreach ($row in $rows) {
      if ($owned.Contains([int]$row.ParentProcessId) -and -not $owned.Contains([int]$row.ProcessId)) { $owned.Add([int]$row.ProcessId) | Out-Null; $changed = $true }
    }
  } while ($changed)
  foreach ($row in @($rows | Where-Object { $owned.Contains([int]$_.ProcessId) })) {
    if (-not [string]::IsNullOrWhiteSpace([string]$row.ExecutablePath)) {
      $Observed[[string]$row.ProcessId] = [ordered]@{ pid = [int]$row.ProcessId; parent_pid = [int]$row.ParentProcessId; executable_path = Normalize-CanonicalPath ([string]$row.ExecutablePath); creation_date = [string]$row.CreationDate }
    }
  }
}

function Assert-OwnedProcessObservationTerminal([hashtable]$Observed, [string]$InstalledBinary, [string]$ProofRoot) {
  $installedRoot = Normalize-CanonicalPath (Split-Path -Parent $InstalledBinary)
  $proofRootFull = Normalize-CanonicalPath $ProofRoot
  $consoleHost = Normalize-CanonicalPath (Join-Path ([Environment]::GetFolderPath('System')) 'conhost.exe')
  foreach ($row in $Observed.Values) {
    $path = Normalize-CanonicalPath ([string]$row.executable_path)
    # The hidden app owns a WebView2 host and the console host of its database server; both
    # are Windows components outside the installed product.
    $isWebViewHost = [IO.Path]::GetFileName($path) -ieq 'msedgewebview2.exe' -and $path -match '(?i)\\Microsoft\\EdgeWebView\\Application\\'
    $allowed = $path.Equals((Normalize-CanonicalPath $InstalledBinary), [StringComparison]::OrdinalIgnoreCase) -or
      $path.StartsWith($installedRoot + '\', [StringComparison]::OrdinalIgnoreCase) -or
      $path.StartsWith($proofRootFull + '\', [StringComparison]::OrdinalIgnoreCase) -or
      $path.Equals($consoleHost, [StringComparison]::OrdinalIgnoreCase) -or
      $isWebViewHost
    if (-not $allowed) { throw "Offline workflow spawned an executable outside the installed binary, the proof profile and the Windows console/WebView2 hosts: $path" }
    $live = Get-Process -Id ([int]$row.pid) -ErrorAction SilentlyContinue
    if ($live) {
      $livePath = try { Normalize-CanonicalPath $live.Path } catch { '' }
      if ($livePath.Equals($path, [StringComparison]::OrdinalIgnoreCase)) { throw "Offline workflow left a live owned process after terminal exit: pid=$($row.pid) path=$path" }
    }
  }
  return @($Observed.Values | Sort-Object pid)
}

function New-ProofProfile([string]$Label) {
  # A hidden launch refuses the standard app-data folder, so every proof launch gets its own
  # folder beside it. Nothing here is ever the operator's data.
  $parent = [IO.Path]::GetFullPath($script:ProofProfileParent).TrimEnd('\')
  foreach ($standard in @($script:UserDataRoot, (Split-Path -Parent $script:RuntimeRoot))) {
    $standardFull = [IO.Path]::GetFullPath($standard).TrimEnd('\')
    if ($parent.Equals($standardFull, [StringComparison]::OrdinalIgnoreCase) -or
        $parent.StartsWith($standardFull + '\', [StringComparison]::OrdinalIgnoreCase) -or
        $standardFull.StartsWith($parent + '\', [StringComparison]::OrdinalIgnoreCase)) { throw "Proof profile parent overlaps a standard VoxVulgi data folder: $standardFull" }
  }
  $proofRoot = Join-Path $parent ("{0}_{1}" -f $Label, [Guid]::NewGuid().ToString('N'))
  if (Test-Path -LiteralPath $proofRoot) { throw "Proof profile already exists: $proofRoot" }
  [IO.Directory]::CreateDirectory($proofRoot) | Out-Null
  Assert-NoReparsePathChain $proofRoot 'Proof profile'
  $script:OwnedProofProfiles.Add($proofRoot)
  return $proofRoot
}

function Remove-OwnedProofProfiles {
  $parent = [IO.Path]::GetFullPath($script:ProofProfileParent).TrimEnd('\')
  foreach ($proofRoot in @($script:OwnedProofProfiles)) {
    $full = [IO.Path]::GetFullPath([string]$proofRoot).TrimEnd('\')
    if (-not (Test-Path -LiteralPath $full)) { continue }
    if (-not $script:ProofPassed) { Step "Proof profile kept for diagnosis: $full"; continue }
    if (-not (Split-Path -Parent $full).Equals($parent, [StringComparison]::OrdinalIgnoreCase) -or (Split-Path -Leaf $full) -notmatch '^[a-z_]+_[0-9a-f]{32}$') { throw "Refusing to remove an unowned proof profile path: $full" }
    Assert-NoReparsePathChain $full 'Proof profile cleanup'
    [IO.Directory]::Delete($full, $true)
  }
  $script:OwnedProofProfiles.Clear()
}

function Get-ProofManagedPayloadRoots([string]$ProofRoot) {
  $runtime = Join-Path $ProofRoot 'installed_local_app_data\runtime'
  $pointer = Get-Content -Raw -LiteralPath (Assert-Leaf (Join-Path $runtime 'current.json') 'Proof-profile runtime pointer').FullName | ConvertFrom-Json
  $generation = Join-Path $runtime ("generations\" + [string]$pointer.runtime_id)
  return [ordered]@{
    tools = Join-Path $generation 'tools'
    models = Join-Path $generation 'models'
    huggingface = Join-Path $generation 'cache\huggingface'
    voice_backends = Join-Path $generation 'voice_backends'
  }
}

function Copy-InstalledRuntimeIntoProofProfile([string]$ProofRoot, [object]$InstalledPayload) {
  # The installed-profile proof launch accepts a managed runtime only inside its own profile,
  # so the selected installed generation is copied there and proven byte-identical.
  $generation = Get-SelectedRuntimeGenerationRoot
  $target = Join-Path $ProofRoot 'installed_local_app_data\runtime'
  if (Test-Path -LiteralPath $target) { throw 'Proof-profile runtime copy target is not fresh.' }
  $targetGeneration = Join-Path $target ("generations\" + (Split-Path -Leaf $generation))
  [IO.Directory]::CreateDirectory($targetGeneration) | Out-Null
  & robocopy.exe $generation $targetGeneration /E /COPY:DAT /A-:R /DCOPY:DAT /R:1 /W:1 /XJ /NFL /NDL /NJH /NJS /NP | Out-Null
  if ($LASTEXITCODE -ge 8) { throw "Copying the installed runtime generation into the proof profile failed with robocopy exit $LASTEXITCODE." }
  [IO.File]::Copy((Join-Path $script:RuntimeRoot 'current.json'), (Join-Path $target 'current.json'), $false)
  if ((Sha256 (Join-Path $targetGeneration 'runtime_manifest.json')) -cne (Sha256 (Join-Path $generation 'runtime_manifest.json'))) { throw 'Proof-profile runtime manifest differs from the installed generation.' }
  $copied = Get-ProofManagedPayloadRoots $ProofRoot
  $trees = [ordered]@{}
  foreach ($name in @('tools', 'models', 'huggingface', 'voice_backends')) {
    $identity = Get-ManagedPayloadTreeIdentity ([string]$copied.$name)
    foreach ($field in @('file_count', 'directory_count', 'byte_count', 'empty_file_count', 'tree_sha256', 'identity_contract')) {
      if ([string]$identity.$field -cne [string]$InstalledPayload.$name.tree_identity.$field) { throw "Proof-profile runtime copy differs from the installed $name tree at $field." }
    }
    $trees[$name] = $identity
  }
  return [ordered]@{ contract = 'voxvulgi.proof_profile_runtime_copy.v1'; source_generation = $generation; copy_generation = $targetGeneration; trees = $trees; byte_identical_to_installed_generation = $true }
}

function Invoke-Bridge([object]$Bridge, [string]$Method, [string]$Path, [object]$Body = $null, [int]$TimeoutSeconds = 30) {
  # The app serves its agent bridge on a loopback port of its own; the port and token come
  # from the sidecar the owned process wrote into its proof profile.
  $request = @{ Uri = ('http://127.0.0.1:{0}{1}' -f [int]$Bridge.port, $Path); Method = $Method; TimeoutSec = $TimeoutSeconds; NoProxy = $true; SkipHttpErrorCheck = $true; ErrorAction = 'Stop' }
  if ($null -ne $Body) {
    $request['Body'] = [Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Depth 30 -Compress))
    $request['ContentType'] = 'application/json'
  }
  $response = Invoke-WebRequest @request
  $text = if ($response.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($response.Content) } else { [string]$response.Content }
  if (-not [string]::IsNullOrEmpty([string]$Bridge.token) -and $text.Contains([string]$Bridge.token)) { throw "Bridge reply to $Path contains the bridge token." }
  $value = if ([string]::IsNullOrWhiteSpace($text)) { $null } else { $text | ConvertFrom-Json }
  return [pscustomobject]@{ status = [int]$response.StatusCode; body = $value; text = $text }
}

function Invoke-BridgeCommand([object]$Bridge, [string]$Command, [hashtable]$CommandInput = @{}, [int]$TimeoutSeconds = 180) {
  $body = [ordered]@{ bridge_token = [string]$Bridge.token; actor_id = 'voxvulgi.offline-acceptance'; operation_id = [Guid]::NewGuid().ToString(); command = $Command; input = $CommandInput }
  $reply = Invoke-Bridge $Bridge 'POST' '/agent/command' $body $TimeoutSeconds
  if ($reply.status -ne 200 -or $null -eq $reply.body) { throw "Bridge command $Command failed with HTTP $($reply.status): $($reply.text)" }
  if ($null -ne $reply.body.PSObject.Properties['status'] -and [string]$reply.body.status -cne 'completed') { throw "Bridge command $Command did not complete: $($reply.text)" }
  if ($null -eq $reply.body.PSObject.Properties['result']) { throw "Bridge command $Command returned no result: $($reply.text)" }
  return $reply.body.result
}

function Get-BridgeRows([object]$Bridge, [string]$Command, [hashtable]$CommandInput = @{}) {
  # Every page of a paged listing; 500 rows is the largest page the bridge serves.
  $rows = [Collections.Generic.List[object]]::new()
  for ($offset = 0; $offset -le 1000000; $offset += 500) {
    $page = @(Invoke-BridgeCommand $Bridge $Command (@{ limit = 500; offset = $offset } + $CommandInput))
    foreach ($row in $page) { $rows.Add($row) }
    if ($page.Count -lt 500) { return $rows.ToArray() }
  }
  throw "Bridge listing $Command did not end within its bounded page count."
}

function Start-InstalledHiddenApp([string]$Binary, [string]$ProofRoot, [string]$ExpectedVersion) {
  if ($null -ne $script:OwnedAppProcess) { throw 'An owned hidden VoxVulgi process is already tracked.' }
  $sidecarPath = Join-Path $ProofRoot 'agent_bridge.json'
  foreach ($stale in @($sidecarPath, (Join-Path $ProofRoot 'agent_bridge_port.txt'))) { if (Test-Path -LiteralPath $stale) { throw "Proof profile holds a stale bridge sidecar before launch: $stale" } }
  $startInfo = [Diagnostics.ProcessStartInfo]::new($Binary)
  $startInfo.UseShellExecute = $false
  $startInfo.CreateNoWindow = $true
  $startInfo.WorkingDirectory = Split-Path -Parent $Binary
  # The only hidden launch of the installed layout: its sole argument, on a profile that is
  # not the standard app-data folder. The app refuses anything else.
  $startInfo.ArgumentList.Add('--surreal-installed-profile-proof')
  $startInfo.Environment['VOXVULGI_AGENT_HEADLESS_BASE_DIR'] = $ProofRoot
  $startInfo.Environment.Remove('WEBVIEW2_USER_DATA_FOLDER') | Out-Null
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $script:OwnedAppProcess = [Diagnostics.Process]::Start($startInfo)
  $script:OwnedAppProfile = $ProofRoot
  $process = $script:OwnedAppProcess
  $deadline = [DateTime]::UtcNow.AddSeconds($AppStartTimeoutSeconds)
  $bridge = $null
  while ($null -eq $bridge -and [DateTime]::UtcNow -lt $deadline) {
    if ($process.HasExited) { throw "Installed hidden VoxVulgi exited with code $($process.ExitCode) before publishing its bridge; see diagnostics\traces in $ProofRoot." }
    if (Test-Path -LiteralPath $sidecarPath -PathType Leaf) {
      $sidecar = try { Get-Content -Raw -LiteralPath $sidecarPath | ConvertFrom-Json } catch { $null }
      if ($null -ne $sidecar -and [int]$sidecar.pid -eq $process.Id -and [int]$sidecar.port -gt 0 -and -not [string]::IsNullOrWhiteSpace([string]$sidecar.bridge_token)) {
        $candidate = [pscustomobject]@{ port = [int]$sidecar.port; pid = [int]$sidecar.pid; token = [string]$sidecar.bridge_token }
        $health = try { Invoke-Bridge $candidate 'GET' '/agent/health' $null 3 } catch { $null }
        if ($null -ne $health -and $health.status -eq 200 -and [string]$health.body.status -ceq 'ok') { $bridge = $candidate }
      }
    }
    if ($null -eq $bridge) { Start-Sleep -Milliseconds 500 }
  }
  if ($null -eq $bridge) { throw "Installed hidden VoxVulgi did not publish a live bridge within $AppStartTimeoutSeconds seconds." }
  $watch.Stop()
  $state = (Invoke-Bridge $bridge 'GET' '/agent/state' $null 30).body
  if ($state.agent_headless -ne $true -or [string]$state.app_version -cne $ExpectedVersion) { throw "Installed hidden VoxVulgi state is not the expected hidden $ExpectedVersion app: $($state | ConvertTo-Json -Compress)" }
  $capabilities = (Invoke-Bridge $bridge 'GET' '/agent/capabilities' $null 60).body
  if ([string]$capabilities.profile -cne 'surrealdb_installed_profile_proof' -or $capabilities.actions_enabled -ne $true) { throw 'Installed hidden VoxVulgi is not the SurrealDB installed-profile proof with live actions.' }
  if (-not (Normalize-CanonicalPath ([string]$capabilities.profile_root)).Equals((Normalize-CanonicalPath $ProofRoot), [StringComparison]::OrdinalIgnoreCase)) { throw 'Installed hidden VoxVulgi runs on a different profile than the proof profile.' }
  if (@($capabilities.queue_commands).Count -eq 0) { throw 'Installed hidden VoxVulgi started without queue workers (Safe Mode); the acceptance flow needs them.' }
  $script:OwnedBridge = $bridge
  return [ordered]@{
    pid = $process.Id; bridge_live_seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 1)
    profile = [string]$capabilities.profile; profile_root = [string]$capabilities.profile_root
    app_version = [string]$state.app_version; agent_headless = $true
    runtime = $capabilities.runtime; migration = $capabilities.migration; queue_paused_at_start = $capabilities.queue_paused
    served = [ordered]@{ commands = @($capabilities.commands).Count; queue_commands = @($capabilities.queue_commands).Count; endpoints = @($capabilities.endpoints).Count }
  }
}

function Assert-HiddenAppUsesProofRuntime([object]$Launch, [string]$ProofRoot) {
  # The hidden app must run on the managed generation copied into its proof profile, with no
  # developer fallback, exactly as an installed app runs on its selected generation.
  $runtime = Join-Path $ProofRoot 'installed_local_app_data\runtime'
  $pointer = Get-Content -Raw -LiteralPath (Join-Path $runtime 'current.json') | ConvertFrom-Json
  $generation = Normalize-CanonicalPath (Join-Path $runtime ("generations\" + [string]$pointer.runtime_id))
  if ([string]$Launch.runtime.fallback_policy -cne 'managed_generation_only' -or [string]$Launch.runtime.runtime_id -cne [string]$pointer.runtime_id -or
      -not ([string]$Launch.runtime.manifest_sha256).Equals([string]$pointer.manifest_sha256, [StringComparison]::OrdinalIgnoreCase) -or
      -not (Normalize-CanonicalPath ([string]$Launch.runtime.generation_root)).Equals($generation, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Installed hidden VoxVulgi does not run on the managed runtime generation of its proof profile: $($Launch.runtime | ConvertTo-Json -Compress)"
  }
}

function Stop-InstalledHiddenApp([int]$TimeoutSeconds = 240) {
  # The normal close: WM_CLOSE to the owned process's own hidden main window, so the app
  # stops its queue workers and then its database server, as a user's window close does.
  $process = $script:OwnedAppProcess
  if ($null -eq $process -or $process.HasExited) { throw 'No live owned hidden VoxVulgi process to close.' }
  $observed = @{}
  Update-OwnedProcessObservation $process.Id $observed
  $windows = @([VoxVulgi.OfflineProofNative]::FindProcessWindows([uint32]$process.Id, 'VoxVulgi'))
  if ($windows.Count -ne 1) { throw "Expected exactly one main window of the owned hidden VoxVulgi process, found $($windows.Count)." }
  $watch = [Diagnostics.Stopwatch]::StartNew()
  if (-not [VoxVulgi.OfflineProofNative]::PostMessageW($windows[0], 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)) { throw 'The close request to the owned hidden VoxVulgi window was not accepted.' }
  if (-not $process.WaitForExit($TimeoutSeconds * 1000)) { throw "Installed hidden VoxVulgi did not exit within $TimeoutSeconds seconds of its normal close." }
  $exitCode = $process.ExitCode
  $descendantDeadline = [DateTime]::UtcNow.AddSeconds(60)
  do {
    $live = [Collections.Generic.List[object]]::new()
    foreach ($row in $observed.Values) {
      $candidate = Get-Process -Id ([int]$row.pid) -ErrorAction SilentlyContinue
      if ($null -eq $candidate) { continue }
      $candidatePath = try { Normalize-CanonicalPath $candidate.Path } catch { '' }
      if ($candidatePath.Equals([string]$row.executable_path, [StringComparison]::OrdinalIgnoreCase)) { $live.Add($row) }
    }
    if ($live.Count -gt 0) { Start-Sleep -Milliseconds 250 }
  } while ($live.Count -gt 0 -and [DateTime]::UtcNow -lt $descendantDeadline)
  $watch.Stop()
  $profileRoot = [string]$script:OwnedAppProfile
  $script:OwnedAppProcess = $null
  $script:OwnedBridge = $null
  if ($exitCode -ne 0) { throw "Installed hidden VoxVulgi exited with code $exitCode after its normal close." }
  if ($live.Count -gt 0) { throw "Installed hidden VoxVulgi left $($live.Count) live child process(es) after its normal close." }
  foreach ($sidecar in @('agent_bridge.json', 'agent_bridge_port.txt')) { if (Test-Path -LiteralPath (Join-Path $profileRoot $sidecar)) { throw "Installed hidden VoxVulgi left its bridge sidecar after a normal close: $sidecar" } }
  return [ordered]@{ exit_code = $exitCode; close_seconds = [Math]::Round($watch.Elapsed.TotalSeconds, 1); observed_executables = @($observed.Values | Sort-Object pid); live_children_after_close = 0; bridge_sidecars_removed = $true }
}

function Wait-BridgeJob([object]$Bridge, [string]$JobId, [int]$TimeoutSeconds) {
  $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
  while ([DateTime]::UtcNow -lt $deadline) {
    $row = @(Get-BridgeRows $Bridge 'jobs_list' | Where-Object { [string]$_.id -ceq $JobId })
    if ($row.Count -eq 1 -and [string]$row[0].status -in @('succeeded', 'failed', 'canceled')) {
      if ([string]$row[0].status -cne 'succeeded') { throw "Job $JobId ended as $($row[0].status): $($row[0].error)" }
      return $row[0]
    }
    Start-Sleep -Milliseconds 500
  }
  throw "Job $JobId did not finish within $TimeoutSeconds seconds."
}

function Get-OfflineWorkflowCanonicalState([object]$Bridge, [object]$Summary, [string]$MediaPath, [string]$ProofRoot) {
  $required = @('import_local','asr_local','translate_local','diarize_local_v1','separate_audio_demucs_v1','dub_voice_preserving_v1','mix_dub_preview_v1','mux_dub_preview_v1','export_pack_v1')
  foreach ($field in @('item_id','first_stage','final_stage','source_track_id','translated_track_id')) {
    if ([string]::IsNullOrWhiteSpace([string]$Summary.$field)) { throw "Offline workflow summary field is empty: $field" }
  }
  $declaredRequired = @($Summary.required_job_types | ForEach-Object { [string]$_ })
  if ($declaredRequired.Count -ne $required.Count -or (@($declaredRequired | Sort-Object -Unique) -join "`n") -cne (@($required | Sort-Object) -join "`n")) { throw 'Offline workflow required job-type set is not exact.' }
  $speakerKeys = @($Summary.speaker_keys | ForEach-Object { [string]$_ })
  if ($speakerKeys.Count -eq 0 -or @($speakerKeys | Where-Object { [string]::IsNullOrWhiteSpace($_) }).Count -ne 0 -or @($speakerKeys | Sort-Object -Unique).Count -ne $speakerKeys.Count) { throw 'Offline workflow speaker-key set is empty, duplicated, or invalid.' }
  $summaryJobs = @($Summary.jobs)
  $jobIds = @($summaryJobs | ForEach-Object { [string]$_.id })
  if ($summaryJobs.Count -ne $required.Count -or @($jobIds | Where-Object { [string]::IsNullOrWhiteSpace($_) }).Count -ne 0 -or @($jobIds | Sort-Object -Unique).Count -ne $jobIds.Count) { throw 'Offline workflow summary must contain exactly one valid row for each required job.' }
  $summaryRequiredJobs = @($summaryJobs | Where-Object { $required -ccontains [string]$_.job_type })
  $summaryRequiredTypes = @($summaryRequiredJobs | ForEach-Object { [string]$_.job_type } | Sort-Object -Unique)
  if (($summaryRequiredTypes -join "`n") -cne (@($required | Sort-Object) -join "`n")) { throw 'Offline workflow summary job rows do not contain the exact required job-type set.' }
  foreach ($row in $summaryRequiredJobs) {
    if ([string]$row.status -cne 'succeeded' -or $null -eq $row.created_at_ms -or $null -eq $row.started_at_ms -or $null -eq $row.finished_at_ms -or [int64]$row.created_at_ms -lt [int64]$Summary.proof_started_at_ms -or [int64]$row.started_at_ms -lt [int64]$row.created_at_ms -or [int64]$row.finished_at_ms -lt [int64]$row.started_at_ms) { throw "Offline workflow required summary job is not a current-flight durably succeeded row: $($row.id)" }
  }
  $importJob = @($summaryJobs | Where-Object { [string]$_.job_type -ceq 'import_local' })
  if ($importJob.Count -ne 1 -or -not (Normalize-CanonicalPath ([string]$importJob[0].input_media_path)).Equals((Normalize-CanonicalPath $MediaPath), [StringComparison]::OrdinalIgnoreCase) -or -not ([string]$importJob[0].input_media_sha256).Equals((Sha256 $MediaPath), [StringComparison]::OrdinalIgnoreCase)) { throw 'Import job does not bind the explicit proof media path and hash.' }
  $proofBatchIds = @($Summary.proof_batch_ids | ForEach-Object { [string]$_ })
  if ($proofBatchIds.Count -eq 0 -or @($proofBatchIds | Sort-Object -Unique).Count -ne $proofBatchIds.Count) { throw 'Proof-owned batch ID set is empty or duplicated.' }
  foreach ($row in @($summaryJobs | Where-Object { [string]$_.job_type -cne 'import_local' })) { if ($proofBatchIds -cnotcontains [string]$row.batch_id) { throw "Summary job is outside proof-owned batches: $($row.id)" } }
  foreach ($jobType in $required) {
    $successful = @($summaryJobs | Where-Object { [string]$_.job_type -ceq $jobType -and [string]$_.status -ceq 'succeeded' })
    if ($successful.Count -eq 0) { throw "Offline workflow summary lacks a succeeded required job row: $jobType" }
  }

  # Independent re-read of the canonical SurrealDB records through the running app's own read
  # commands. The app owns the store while it runs, so this script never opens it.
  $items = @(Invoke-BridgeCommand $Bridge 'library_get_many' @{ item_ids = @([string]$Summary.item_id) })
  if ($items.Count -ne 1 -or [string]$items[0].id -cne [string]$Summary.item_id -or [string]$items[0].source_type -cne 'local_file' -or [string]::IsNullOrWhiteSpace([string]$items[0].source_uri) -or [string]::IsNullOrWhiteSpace([string]$items[0].media_path)) { throw 'Canonical proof library item is missing or invalid.' }
  if (-not (Normalize-CanonicalPath ([string]$items[0].source_uri)).Equals((Normalize-CanonicalPath $MediaPath), [StringComparison]::OrdinalIgnoreCase)) { throw 'Canonical proof library item does not bind the explicit source media.' }
  $item = [ordered]@{ id = [string]$items[0].id; source_type = [string]$items[0].source_type; source_uri = [string]$items[0].source_uri; media_path = [string]$items[0].media_path }
  $outputs = Invoke-BridgeCommand $Bridge 'item_outputs' @{ item_id = [string]$Summary.item_id }
  $tracks = [ordered]@{}
  foreach ($trackName in @('latest_source_track_path', 'latest_translated_en_track_path')) {
    $trackPath = [IO.Path]::GetFullPath((Normalize-CanonicalPath ([string]$outputs.$trackName)))
    if (-not $trackPath.StartsWith((Normalize-CanonicalPath $ProofRoot) + '\', [StringComparison]::OrdinalIgnoreCase)) { throw "Canonical $trackName escaped the proof profile." }
    Assert-Leaf $trackPath "Canonical $trackName artifact" | Out-Null
    $tracks[$trackName] = [ordered]@{ path = $trackPath; sha256 = Sha256 $trackPath; bytes = [int64](Get-Item -LiteralPath $trackPath).Length }
  }
  $translatedDocument = Get-Content -Raw -LiteralPath ([string]$tracks.latest_translated_en_track_path.path) | ConvertFrom-Json
  $documentSpeakers = @($translatedDocument.segments | ForEach-Object { ([string]$_.speaker).Trim() } | Where-Object { $_ } | Sort-Object -Unique)
  if (($documentSpeakers -join "`n") -cne (@($speakerKeys | Sort-Object) -join "`n")) { throw 'Canonical translated subtitle document does not contain the summary speaker keys.' }
  $canonicalJobs = @(Get-BridgeRows $Bridge 'jobs_list' | Where-Object { $jobIds -ccontains [string]$_.id } | ForEach-Object {
    [ordered]@{ id = [string]$_.id; item_id = [string]$_.item_id; batch_id = $_.batch_id; job_type = [string]$_.job_type; status = [string]$_.status; created_at_ms = $_.created_at_ms; started_at_ms = $_.started_at_ms; finished_at_ms = $_.finished_at_ms }
  } | Sort-Object { [string]$_.job_type }, { [string]$_.id })
  $canonicalJobIds = @($canonicalJobs | ForEach-Object { [string]$_.id })
  if ($canonicalJobs.Count -ne $summaryJobs.Count -or @($canonicalJobIds | Sort-Object -Unique).Count -ne $canonicalJobs.Count) { throw 'Canonical SurrealDB job set is omitted, duplicated, or differs in count from the proof summary.' }
  $canonicalRequiredTypes = @($canonicalJobs | Where-Object { $required -ccontains [string]$_.job_type } | ForEach-Object { [string]$_.job_type } | Sort-Object -Unique)
  if (($canonicalRequiredTypes -join "`n") -cne (@($required | Sort-Object) -join "`n")) { throw 'Canonical SurrealDB job records do not contain the exact required job-type set.' }
  $canonicalById = @{}; foreach ($row in $canonicalJobs) { $canonicalById[[string]$row.id] = $row }
  foreach ($row in $summaryJobs) {
    $id = [string]$row.id
    $record = $canonicalById[$id]
    if ([string]$record.status -cne 'succeeded' -or $null -eq $record.created_at_ms -or $null -eq $record.started_at_ms -or $null -eq $record.finished_at_ms -or [int64]$record.created_at_ms -lt [int64]$Summary.proof_started_at_ms -or [int64]$record.started_at_ms -lt [int64]$record.created_at_ms -or [int64]$record.finished_at_ms -lt [int64]$record.started_at_ms) { throw "Canonical required job is not a current-flight durably succeeded record: $id" }
    if ([string]$record.item_id -cne [string]$Summary.item_id) { throw "Canonical job belongs to another library item: $id" }
    foreach ($field in @('job_type','status','batch_id','created_at_ms','started_at_ms','finished_at_ms')) {
      if ([string]$record.$field -cne [string]$row.$field) { throw "Summary/canonical job mismatch for $id at $field" }
    }
  }
  return [ordered]@{ contract = 'independent_canonical_offline_workflow_v2'; source = 'installed app read commands over its SurrealDB store'; required_job_types = $required; item = $item; tracks = $tracks; translated_document = [ordered]@{ speaker_keys = $documentSpeakers }; jobs = @($canonicalJobs); verified = $true }
}

function Invoke-InstalledOfflineWorkflow([object]$Bridge, [string]$Binary, [string]$ProofRoot, [string]$MediaPath, [string]$ExpectedVersion) {
  # The proof media must live inside the profile the hidden app runs on.
  $mediaDir = Join-Path $ProofRoot 'proof_media'
  if (Test-Path -LiteralPath $mediaDir) { throw 'Proof media folder is not fresh.' }
  [IO.Directory]::CreateDirectory($mediaDir) | Out-Null
  $mediaFull = Join-Path $mediaDir ([IO.Path]::GetFileName($MediaPath))
  [IO.File]::Copy($MediaPath, $mediaFull, $false)
  $mediaHash = Sha256 $mediaFull
  if ($mediaHash -cne (Sha256 $MediaPath)) { throw 'Proof media copy differs from the explicit reference media.' }
  $proofParent = Join-Path $ProofRoot 'diagnostics\offline_localization_proof'
  if ((Test-Path -LiteralPath $proofParent) -and @(Get-ChildItem -LiteralPath $proofParent -Force).Count -ne 0) { throw 'Offline localization proof output must be absent or empty before the flight; stale outputs are forbidden.' }
  $rootIdentityBefore = Get-ProofDirectoryIdentity $ProofRoot 'Proof profile before the offline workflow'
  # A new data folder starts with its queue paused; the flight needs running queue workers.
  Invoke-BridgeCommand $Bridge 'jobs_queue_control_set' @{ paused = $false } | Out-Null
  if ((Invoke-BridgeCommand $Bridge 'jobs_queue_control_get').paused -ne $false) { throw 'The installed app job queue did not resume for the offline workflow.' }

  $proofRunId = [Guid]::NewGuid().ToString('N')
  $proofStartedAtMs = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  $accepted = Invoke-Bridge $Bridge 'POST' '/agent/localization_offline_proof' ([ordered]@{ media_path = $mediaFull; asr_lang = $ProofAsrLang; proof_run_id = $proofRunId; proof_started_at_ms = $proofStartedAtMs }) 120
  if ($accepted.status -ne 202 -or [string]$accepted.body.state -cne 'running' -or [string]::IsNullOrWhiteSpace([string]$accepted.body.run_id)) { throw "Installed offline localization proof was not accepted (HTTP $($accepted.status)): $($accepted.text)" }
  $flightId = [string]$accepted.body.run_id
  $appPid = $script:OwnedAppProcess.Id
  $observedProcesses = @{}
  Update-OwnedProcessObservation $appPid $observedProcesses
  $deadline = [DateTime]::UtcNow.AddSeconds($WorkflowTimeoutSeconds)
  $status = $null
  while ([DateTime]::UtcNow -lt $deadline) {
    if ($script:OwnedAppProcess.HasExited) { throw "Installed hidden VoxVulgi exited with code $($script:OwnedAppProcess.ExitCode) during the offline workflow." }
    Update-OwnedProcessObservation $appPid $observedProcesses
    $reply = Invoke-Bridge $Bridge 'GET' '/agent/localization_offline_proof' $null 30
    if ($reply.status -ne 200) { throw "Installed offline localization proof status failed with HTTP $($reply.status): $($reply.text)" }
    if ([string]$reply.body.state -cne 'running') { $status = $reply.body; break }
    Start-Sleep -Milliseconds 1000
  }
  if ($null -eq $status) { throw "Installed offline localization proof exceeded $WorkflowTimeoutSeconds seconds." }
  if ([string]$status.run_id -cne $flightId -or [string]$status.state -cne 'succeeded' -or $null -ne $status.error -or $null -eq $status.summary) { throw "Installed offline localization proof ended as '$($status.state)': $($status.error)" }
  $summary = $status.summary
  if ([int]$summary.schema_version -ne 2 -or [string]$summary.outcome -cne 'succeeded' -or [string]::IsNullOrWhiteSpace([string]$summary.engine_version) -or [string]$summary.proof_run_id -cne $proofRunId -or [int64]$summary.proof_started_at_ms -ne $proofStartedAtMs) { throw 'Offline localization proof summary does not attest this schema-v2 flight.' }
  if (-not (Normalize-CanonicalPath ([string]$summary.app_base_dir)).Equals((Normalize-CanonicalPath $ProofRoot), [StringComparison]::OrdinalIgnoreCase)) { throw 'Offline localization proof ran on a different data folder than the proof profile.' }
  if (-not (Normalize-CanonicalPath ([string]$summary.media_path)).Equals((Normalize-CanonicalPath $mediaFull), [StringComparison]::OrdinalIgnoreCase) -or -not ([string]$summary.media_sha256).Equals($mediaHash, [StringComparison]::OrdinalIgnoreCase)) { throw 'Offline localization proof summary media path/hash mismatch.' }
  $requiredNetworkPolicy = @('HF_HUB_OFFLINE=1', 'TRANSFORMERS_OFFLINE=1', 'HF_DATASETS_OFFLINE=1', 'PIP_NO_INDEX=1', 'remote HTTP/HTTPS/ALL proxy forced to closed loopback port')
  foreach ($policy in $requiredNetworkPolicy) { if (-not @($summary.network_policy | Where-Object { [string]$_ -ceq $policy }).Count) { throw "Installed localization proof summary is missing network policy '$policy'." } }

  $summaryPath = [IO.Path]::GetFullPath([string]$summary.proof_summary_path)
  $proofDir = Split-Path -Parent $summaryPath
  if (-not (Normalize-CanonicalPath (Split-Path -Parent $proofDir)).Equals((Normalize-CanonicalPath $proofParent), [StringComparison]::OrdinalIgnoreCase) -or (Split-Path -Leaf $proofDir) -notmatch '^run_\d+$') { throw 'Offline localization proof output is not one run folder of the proof profile.' }
  if (@(Get-ChildItem -LiteralPath $proofParent -Force).Count -ne 1) { throw 'Offline localization proof left more than its one run folder.' }
  $rootIdentityAfter = Get-ProofDirectoryIdentity $ProofRoot 'Proof profile after the offline workflow'
  Assert-ProofIdentity $rootIdentityBefore $rootIdentityAfter 'Proof profile'
  $outputIdentity = Get-ProofDirectoryIdentity $proofDir 'Offline proof output after the flight'
  $outputMembers = Assert-ExactProofOutput $proofDir
  Assert-Leaf $summaryPath 'Installed offline localization proof summary' | Out-Null
  $onDisk = Get-Content -Raw -LiteralPath $summaryPath | ConvertFrom-Json
  if ([string]$onDisk.proof_run_id -cne $proofRunId -or [string]$onDisk.item_id -cne [string]$summary.item_id -or [string]$onDisk.mux.sha256 -cne [string]$summary.mux.sha256) { throw 'Published proof_summary.json is not the summary of this flight.' }
  $artifacts = [ordered]@{}
  foreach ($name in @('mux', 'mix', 'export_pack', 'voice_report')) {
    $artifact = $summary.$name
    Assert-Leaf ([string]$artifact.path) "Installed workflow $name artifact" | Out-Null
    if ((Sha256 ([string]$artifact.path)) -cne ([string]$artifact.sha256).ToUpperInvariant() -or [int64](Get-Item -LiteralPath ([string]$artifact.path)).Length -ne [int64]$artifact.bytes) { throw "Installed workflow $name artifact hash/size mismatch." }
    $artifacts[$name] = [ordered]@{ file = [IO.Path]::GetFileName([string]$artifact.path); bytes = [int64]$artifact.bytes; sha256 = ([string]$artifact.sha256).ToUpperInvariant() }
  }
  $semanticValidation = Assert-ProofArtifactSemantics $summary $proofDir (Get-ProofManagedPayloadRoots $ProofRoot)
  $canonicalState = Get-OfflineWorkflowCanonicalState $Bridge $summary $mediaFull $ProofRoot
  # The proof profile is removed after a passing run; keep the exact outputs with the evidence.
  $evidenceCopy = Join-Path $script:EvidenceRoot 'offline_localization_proof'
  if (Test-Path -LiteralPath $evidenceCopy) { throw 'Offline localization proof evidence target is not fresh.' }
  [IO.Directory]::CreateDirectory($evidenceCopy) | Out-Null
  $evidenceFiles = [ordered]@{}
  foreach ($name in $outputMembers) {
    [IO.File]::Copy((Join-Path $proofDir $name), (Join-Path $evidenceCopy $name), $false)
    if ((Sha256 (Join-Path $evidenceCopy $name)) -cne (Sha256 (Join-Path $proofDir $name))) { throw "Offline proof evidence copy differs: $name" }
    $evidenceFiles[$name] = [ordered]@{ path = Join-Path $evidenceCopy $name; sha256 = Sha256 (Join-Path $evidenceCopy $name) }
  }
  return [ordered]@{
    mode = 'installed_profile_proof_bridge_flight_v1'
    flight = [ordered]@{ run_id = $flightId; proof_run_id = $proofRunId; proof_started_at_ms = $proofStartedAtMs; started_at_ms = $status.started_at_ms; finished_at_ms = $status.finished_at_ms }
    process = [ordered]@{ pid = $appPid; observed = $observedProcesses }
    root_identity = $rootIdentityAfter
    output_identity = $outputIdentity
    output_members = $outputMembers
    fresh_state = [ordered]@{ new_proof_profile = $true; output_absent_or_empty_before = $true }
    reference_media = [ordered]@{ profile_copy = $mediaFull; sha256 = $mediaHash }
    proof_summary = [ordered]@{ path = $summaryPath; sha256 = Sha256 $summaryPath }
    evidence_copy = $evidenceFiles
    summary = $summary
    artifacts = $artifacts
    semantic_validation = $semanticValidation
    canonical_state = $canonicalState
  }
}

function Invoke-RetainedDataSeed([object]$Bridge, [string]$ProofRoot, [string]$MediaPath) {
  # Representative retained data, written only through the installed product's own commands:
  # a preference, a subscription list, a playlist in that list, and a library item.
  $presets = Invoke-BridgeCommand $Bridge 'downloads.presets'
  $defaultPresetId = [string]$presets.default_preset_id
  if ([string]::IsNullOrWhiteSpace($defaultPresetId)) { throw 'The installed app has no default download preset to seed a preference on.' }
  Invoke-BridgeCommand $Bridge 'downloads.pacing' @{ preset_id = $defaultPresetId; request_sleep_secs = 2; download_sleep_secs = 17 } | Out-Null
  $group = Invoke-BridgeCommand $Bridge 'youtube_subscription_groups_upsert' @{ group = [ordered]@{ id = $null; name = 'Offline update preservation subscriptions' } }
  if ([string]::IsNullOrWhiteSpace([string]$group.id)) { throw 'Seeding the representative subscription list returned no ID.' }
  # Saved inactive, so no refresh is ever queued for this placeholder address.
  $subscription = Invoke-BridgeCommand $Bridge 'youtube_subscriptions_upsert' @{ subscription = [ordered]@{
    id = $null; title = 'Offline update preservation playlist'; source_url = 'https://www.youtube.com/playlist?list=PLVOXVULGIOFFLINEUPDATE'
    folder_map = 'offline_update_playlist'; output_dir_override = $null; library_id = $null; use_browser_cookies = $false
    active = $false; preset_id = $defaultPresetId; group_ids = @([string]$group.id); refresh_interval_minutes = 733
  } }
  if ([string]::IsNullOrWhiteSpace([string]$subscription.id)) { throw 'Seeding the representative playlist returned no ID.' }
  $seedDir = Join-Path $ProofRoot 'retained_seed_media'
  if (Test-Path -LiteralPath $seedDir) { throw 'Retained-data seed media folder is not fresh.' }
  [IO.Directory]::CreateDirectory($seedDir) | Out-Null
  $seedMedia = Join-Path $seedDir ([IO.Path]::GetFileName($MediaPath))
  [IO.File]::Copy($MediaPath, $seedMedia, $false)
  $importJob = Invoke-BridgeCommand $Bridge 'jobs_enqueue_import_local' @{ path = $seedMedia; add_to_localization_workspace = $false; apply_batch_on_import = $false }
  $finished = Wait-BridgeJob $Bridge ([string]$importJob.id) 1200
  if ([string]::IsNullOrWhiteSpace([string]$finished.item_id)) { throw 'The representative import job names no library item.' }
  return [ordered]@{
    contract = 'voxvulgi.retained_data_seed.v1'
    preference = [ordered]@{ default_preset_id = $defaultPresetId; yt_dlp_sleep_requests = 2; yt_dlp_sleep_interval = 17 }
    subscription_list = [ordered]@{ id = [string]$group.id; name = 'Offline update preservation subscriptions' }
    playlist = [ordered]@{ id = [string]$subscription.id; title = 'Offline update preservation playlist'; source_url = 'https://www.youtube.com/playlist?list=PLVOXVULGIOFFLINEUPDATE'; folder_map = 'offline_update_playlist'; refresh_interval_minutes = 733; active = $false }
    library_item = [ordered]@{ id = [string]$finished.item_id; import_job_id = [string]$finished.id; media_path = $seedMedia; media_sha256 = Sha256 $seedMedia }
  }
}

function Get-RetainedDataSnapshot([object]$Bridge, [object]$Seed) {
  # What the running app returns for every retained record class, reduced to the stored
  # fields and put in a fixed order, so two snapshots are equal exactly when the data is.
  $presets = Invoke-BridgeCommand $Bridge 'downloads.presets'
  $defaultPreset = @($presets.presets | Where-Object { [string]$_.id -ceq [string]$presets.default_preset_id })
  if ($defaultPreset.Count -ne 1 -or [string]$presets.default_preset_id -cne [string]$Seed.preference.default_preset_id -or [int]$defaultPreset[0].yt_dlp_sleep_requests -ne [int]$Seed.preference.yt_dlp_sleep_requests -or [int]$defaultPreset[0].yt_dlp_sleep_interval -ne [int]$Seed.preference.yt_dlp_sleep_interval) { throw 'Representative preference is absent or altered.' }
  $groups = @(Invoke-BridgeCommand $Bridge 'youtube_subscription_groups_list' | ForEach-Object { [ordered]@{ id = [string]$_.id; name = [string]$_.name; created_at_ms = $_.created_at_ms; updated_at_ms = $_.updated_at_ms } } | Sort-Object { [string]$_.id })
  $seedGroup = @($groups | Where-Object { [string]$_.id -ceq [string]$Seed.subscription_list.id })
  if ($seedGroup.Count -ne 1 -or [string]$seedGroup[0].name -cne [string]$Seed.subscription_list.name) { throw 'Representative subscription list is absent or altered.' }
  $subscriptions = @(Invoke-BridgeCommand $Bridge 'youtube_subscriptions_list' | ForEach-Object {
    [ordered]@{ id = [string]$_.id; title = [string]$_.title; source_url = [string]$_.source_url; folder_map = [string]$_.folder_map; output_dir_override = $_.output_dir_override; library_id = $_.library_id; active = $_.active; source_status = [string]$_.source_status; preset_id = $_.preset_id; refresh_interval_minutes = $_.refresh_interval_minutes; group_ids = @($_.group_ids | ForEach-Object { [string]$_ } | Sort-Object); created_at_ms = $_.created_at_ms; updated_at_ms = $_.updated_at_ms }
  } | Sort-Object { [string]$_.id })
  $seedPlaylist = @($subscriptions | Where-Object { [string]$_.id -ceq [string]$Seed.playlist.id })
  if ($seedPlaylist.Count -ne 1 -or [string]$seedPlaylist[0].title -cne [string]$Seed.playlist.title -or [string]$seedPlaylist[0].source_url -cne [string]$Seed.playlist.source_url -or [string]$seedPlaylist[0].folder_map -cne [string]$Seed.playlist.folder_map -or [int]$seedPlaylist[0].refresh_interval_minutes -ne 733 -or $seedPlaylist[0].active -ne $false -or [string]$seedPlaylist[0].preset_id -cne [string]$Seed.preference.default_preset_id) { throw 'Representative playlist is absent or altered.' }
  if (@($seedPlaylist[0].group_ids) -cnotcontains [string]$Seed.subscription_list.id) { throw 'Representative playlist/subscription-list membership is absent or altered.' }
  $items = @(Get-BridgeRows $Bridge 'library_list' @{ file_status = 'all' } | ForEach-Object {
    [ordered]@{ id = [string]$_.id; created_at_ms = $_.created_at_ms; source_type = [string]$_.source_type; source_uri = [string]$_.source_uri; title = [string]$_.title; media_path = [string]$_.media_path; duration_ms = $_.duration_ms; container = $_.container; file_status = [string]$_.file_status }
  } | Sort-Object { [string]$_.id })
  $seedItem = @($items | Where-Object { [string]$_.id -ceq [string]$Seed.library_item.id })
  if ($seedItem.Count -ne 1 -or [string]$seedItem[0].source_type -cne 'local_file' -or -not (Normalize-CanonicalPath ([string]$seedItem[0].source_uri)).Equals((Normalize-CanonicalPath ([string]$Seed.library_item.media_path)), [StringComparison]::OrdinalIgnoreCase)) { throw 'Representative library metadata record is absent or altered.' }
  $jobs = @(Get-BridgeRows $Bridge 'jobs_list' | ForEach-Object {
    [ordered]@{ id = [string]$_.id; item_id = $_.item_id; batch_id = $_.batch_id; job_type = [string]$_.job_type; status = [string]$_.status; created_at_ms = $_.created_at_ms; started_at_ms = $_.started_at_ms; finished_at_ms = $_.finished_at_ms; attempt_no = $_.attempt_no }
  } | Sort-Object { [string]$_.id })
  $unfinished = @($jobs | Where-Object { [string]$_.status -notin @('succeeded', 'failed', 'canceled') })
  if ($unfinished.Count -ne 0) { throw "Retained-data snapshot requires every job to be finished; $($unfinished.Count) are not." }
  return [ordered]@{
    contract = 'voxvulgi.retained_data_logical_snapshot.v1'
    source = 'installed app read commands over its SurrealDB store'
    preferences = [ordered]@{ default_preset_id = [string]$presets.default_preset_id; presets = @($presets.presets) }
    subscription_lists = $groups
    playlists = $subscriptions
    library_items = $items
    jobs = $jobs
    counts = [ordered]@{ subscription_lists = $groups.Count; playlists = $subscriptions.Count; library_items = $items.Count; jobs = $jobs.Count }
    required_classes = [ordered]@{ preferences = $true; subscription_lists = $true; playlists = $true; playlist_memberships = $true; library_items = $true }
  }
}

function Copy-RetainedTreeIntoStandardProfile([string]$ProofRoot, [string[]]$ExcludedRelativeRoots) {
  # The hidden app may never run on the standard app-data folder, so the stopped proof
  # profile's data (settings, database store, library metadata) is placed there as the
  # retained data the installer's Update must leave untouched.
  if ($null -ne $script:OwnedAppProcess) { throw 'The retained-data tree may only be copied while no owned VoxVulgi process runs.' }
  $excludedDirectories = @($ExcludedRelativeRoots | ForEach-Object { Join-Path $ProofRoot $_.Replace('/', '\') })
  & robocopy.exe $ProofRoot $script:UserDataRoot /E /COPY:DAT /DCOPY:DAT /R:1 /W:1 /XJ /XD @excludedDirectories /NFL /NDL /NJH /NJS /NP | Out-Null
  if ($LASTEXITCODE -ge 8) { throw "Copying the retained-data tree into the standard app-data folder failed with robocopy exit $LASTEXITCODE." }
}

function Stop-OwnedApp {
  # Cleanup only. A still-running owned app here means the proof stopped before its normal
  # close, so the owned process and the children it started are ended.
  if ($null -ne $script:OwnedAppProcess -and -not $script:OwnedAppProcess.HasExited) {
    try { $script:OwnedAppProcess.Kill($true); $script:OwnedAppProcess.WaitForExit(15000) | Out-Null } catch { }
  }
  $script:OwnedAppProcess = $null
  $script:OwnedBridge = $null
}

function Stop-OwnedUpdateProcesses {
  foreach ($process in @($script:OwnedUpdateProcesses)) {
    if ($null -ne $process -and -not $process.HasExited) {
      try { $process.Kill($true); $process.WaitForExit(5000) | Out-Null } catch { }
    }
    if ($null -ne $process) { try { $process.Dispose() } catch { } }
  }
  $script:OwnedUpdateProcesses.Clear()
}

function Remove-OwnedManagedSentinels {
  $managedRoots = @((Get-ManagedPayloadRoots).Values | ForEach-Object { [IO.Path]::GetFullPath([string]$_).TrimEnd('\') })
  foreach ($candidate in @($script:OwnedManagedSentinels)) {
    $path = [IO.Path]::GetFullPath([string]$candidate.path)
    $root = [IO.Path]::GetFullPath([string]$candidate.root_path).TrimEnd('\')
    $isOwnedPath = @($managedRoots | Where-Object { $root.Equals($_, [StringComparison]::OrdinalIgnoreCase) -and $path.StartsWith($_ + '\', [StringComparison]::OrdinalIgnoreCase) }).Count -eq 1 -and
      [IO.Path]::GetFileName($path) -match '^\.voxvulgi_stale_update_probe_[0-9a-f]{32}\.txt$'
    if (-not $isOwnedPath) { throw "Refusing to clean an unowned managed-root sentinel path: $path" }
    if (Test-Path -LiteralPath $path) {
      Assert-NoReparsePathChain $root 'Managed-root sentinel cleanup owner root'
      Assert-NoReparsePathChain $path 'Managed-root sentinel cleanup path'
      $currentRootIdentity = Get-ProofDirectoryIdentity $root 'Managed-root sentinel cleanup current owner root'
      Assert-ProofIdentity $candidate.root_identity $currentRootIdentity 'Managed-root sentinel cleanup owner root'
      $item = Get-Item -LiteralPath $path -Force
      if ($item.PSIsContainer -or (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0)) { throw "Refusing to clean a non-file or linked managed-root sentinel: $path" }
      Assert-NoReparsePathChain $path 'Managed-root sentinel cleanup immediately before delete'
      $currentRootIdentity = Get-ProofDirectoryIdentity $root 'Managed-root sentinel cleanup owner root immediately before delete'
      Assert-ProofIdentity $candidate.root_identity $currentRootIdentity 'Managed-root sentinel cleanup owner root immediately before delete'
      [IO.File]::Delete($path)
    }
  }
  $script:OwnedManagedSentinels.Clear()
}

function Invoke-AllRuntimeCleanupSteps([object[]]$Steps) {
  $errors = [Collections.Generic.List[string]]::new()
  $executed = [Collections.Generic.List[string]]::new()
  foreach ($step in $Steps) {
    $name = [string]$step.name
    try { & $step.action }
    catch { $errors.Add("${name}: $($_.Exception.Message)") }
    finally { $executed.Add($name) }
  }
  return [ordered]@{ errors = $errors; executed = $executed }
}

function Invoke-SentinelCleanupSelfTest {
  $suite = Join-Path ([IO.Path]::GetTempPath()) ("voxvulgi_sentinel_cleanup_selftest_{0}_{1}" -f $PID, [Guid]::NewGuid().ToString('N'))
  $outside = Join-Path ([IO.Path]::GetTempPath()) ("voxvulgi_sentinel_cleanup_outside_{0}_{1}" -f $PID, [Guid]::NewGuid().ToString('N'))
  $savedDataRoot = $script:DataRoot
  $savedRuntimeRoot = $script:RuntimeRoot
  try {
    [IO.Directory]::CreateDirectory($suite) | Out-Null
    [IO.Directory]::CreateDirectory($outside) | Out-Null
    $script:DataRoot = $suite
    $script:RuntimeRoot = Join-Path $suite 'runtime'
    $selfTestRuntimeId = 'runtime_000000000000000000000000'
    $selfTestGeneration = Join-Path $script:RuntimeRoot ("generations\" + $selfTestRuntimeId)
    [IO.Directory]::CreateDirectory($selfTestGeneration) | Out-Null
    $selfTestManifest = Join-Path $selfTestGeneration 'runtime_manifest.json'
    Write-Utf8 $selfTestManifest "{}`n"
    [IO.Directory]::CreateDirectory($script:RuntimeRoot) | Out-Null
    Write-Utf8 (Join-Path $script:RuntimeRoot 'current.json') (([ordered]@{ schema_version=1; runtime_id=$selfTestRuntimeId; manifest_sha256=(Sha256 $selfTestManifest).ToLowerInvariant() } | ConvertTo-Json -Compress) + "`n")
    foreach ($root in (Get-ManagedPayloadRoots).Values) { [IO.Directory]::CreateDirectory([string]$root) | Out-Null }
    $normal = Add-ManagedPayloadRefreshSentinels
    Remove-OwnedManagedSentinels
    foreach ($row in $normal.Values) { if (Test-Path -LiteralPath ([string]$row.path)) { throw 'Sentinel cleanup self-test retained an owned regular sentinel.' } }

    $script:SentinelCleanupSelfTestLifecycle = [Collections.Generic.List[string]]::new()
    $lifecycleRun = Invoke-AllRuntimeCleanupSteps @(
      [ordered]@{ name = 'start_transcript'; action = { throw 'injected transcript-start failure' } },
      [ordered]@{ name = 'dismount'; action = { $script:SentinelCleanupSelfTestLifecycle.Add('dismount') } },
      [ordered]@{ name = 'failed_evidence'; action = { $script:SentinelCleanupSelfTestLifecycle.Add('failed_evidence') } }
    )
    if ($lifecycleRun.errors.Count -ne 1 -or (@($script:SentinelCleanupSelfTestLifecycle) -join ',') -cne 'dismount,failed_evidence' -or
        (@($lifecycleRun.executed) -join ',') -cne 'start_transcript,dismount,failed_evidence') { throw 'Sentinel cleanup self-test did not preserve cleanup after transcript-start failure.' }

    $junctionRows = Add-ManagedPayloadRefreshSentinels
    $owned = @($script:OwnedManagedSentinels | Where-Object { ([string]$_.root_path).EndsWith('\tools', [StringComparison]::OrdinalIgnoreCase) })
    if ($owned.Count -ne 1) { throw 'Sentinel cleanup self-test could not isolate the tools owner row.' }
    foreach ($candidate in @($script:OwnedManagedSentinels)) {
      if ($candidate -ne $owned[0] -and (Test-Path -LiteralPath ([string]$candidate.path))) { [IO.File]::Delete([string]$candidate.path) }
    }
    $script:OwnedManagedSentinels.Clear()
    $script:OwnedManagedSentinels.Add($owned[0])
    $toolsRoot = [IO.Path]::GetFullPath([string]$owned[0].root_path)
    $sentinelName = [IO.Path]::GetFileName([string]$owned[0].path)
    [IO.File]::Delete([string]$owned[0].path)
    [IO.Directory]::Delete($toolsRoot, $true)
    Write-Utf8 (Join-Path $outside $sentinelName) "outside must remain`n"
    New-Item -ItemType Junction -Path $toolsRoot -Target $outside -ErrorAction Stop | Out-Null
    $script:SentinelCleanupSelfTestDownstream = [Collections.Generic.List[string]]::new()
    $cleanupRun = Invoke-AllRuntimeCleanupSteps @(
      [ordered]@{ name = 'sentinel'; action = { Remove-OwnedManagedSentinels } },
      [ordered]@{ name = 'dismount'; action = { $script:SentinelCleanupSelfTestDownstream.Add('dismount') } },
      [ordered]@{ name = 'evidence'; action = { $script:SentinelCleanupSelfTestDownstream.Add('evidence') } }
    )
    if ($cleanupRun.errors.Count -ne 1 -or -not ([string]$cleanupRun.errors[0]).StartsWith('sentinel:', [StringComparison]::Ordinal) -or
        (@($script:SentinelCleanupSelfTestDownstream) -join ',') -cne 'dismount,evidence' -or
        (@($cleanupRun.executed) -join ',') -cne 'sentinel,dismount,evidence') { throw 'Sentinel cleanup self-test did not preserve downstream cleanup after junction rejection.' }
    if (-not (Test-Path -LiteralPath (Join-Path $outside $sentinelName) -PathType Leaf)) { throw 'Sentinel cleanup self-test mutated the outside sentinel.' }
    Write-Host 'SENTINEL_CLEANUP_SELFTEST_OK'
  } finally {
    $script:OwnedManagedSentinels.Clear()
    $script:DataRoot = $savedDataRoot
    $script:RuntimeRoot = $savedRuntimeRoot
    $junctionPath = Join-Path $selfTestGeneration 'tools'
    if (Test-Path -LiteralPath $junctionPath) {
      $junctionItem = Get-Item -LiteralPath $junctionPath -Force
      if (($junctionItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { [IO.Directory]::Delete($junctionPath) }
    }
    if (Test-Path -LiteralPath $suite) { [IO.Directory]::Delete($suite, $true) }
    if (Test-Path -LiteralPath $outside) { [IO.Directory]::Delete($outside, $true) }
  }
}

if ($SentinelCleanupSelfTest) {
  Invoke-SentinelCleanupSelfTest
  exit 0
}

if (Test-Path -LiteralPath $script:EvidenceRoot) { throw "EvidenceDir must be guaranteed-new: $script:EvidenceRoot" }
Assert-Leaf $CandidateReceipt 'Candidate receipt' | Out-Null
Assert-Leaf $ReferenceMedia 'Explicit reference media' | Out-Null
Assert-Leaf $SevenZipPath 'full x64 7-Zip' | Out-Null
Assert-Leaf $MtPath 'Windows SDK mt.exe' | Out-Null
$session = Assert-CleanStandardUserSession
$firewallBefore = Get-CanonicalFirewallAttestation
$transcript = Join-Path $script:EvidenceRoot 'runtime_proof_run.log'
try {
  [IO.Directory]::CreateDirectory($script:EvidenceRoot) | Out-Null
  Start-Transcript -LiteralPath $transcript -Force | Out-Null
  $script:TranscriptStarted = $true
  $candidatePath = [IO.Path]::GetFullPath($CandidateReceipt)
  $candidate = Get-Content -Raw -LiteralPath $candidatePath | ConvertFrom-Json
  if ($candidate.schema -ne 'voxvulgi.offline_package_candidate.v1' -or $candidate.outcome -ne 'candidate_requires_exact_iso_acceptance') { throw 'Candidate receipt schema/outcome is not acceptance-eligible.' }
  $version = [string]$candidate.app_version
  if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Candidate app version is invalid.' }
  $candidateRoot = [IO.Path]::GetFullPath((Split-Path -Parent $candidatePath)).TrimEnd('\')
  $packageRoot = [IO.Path]::GetFullPath((Join-Path $script:RepoRoot 'offline-installer-runtime\package_candidates')).TrimEnd('\')
  if (-not $candidateRoot.StartsWith($packageRoot + '\', [StringComparison]::OrdinalIgnoreCase) -or
      -not $candidatePath.StartsWith($candidateRoot + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Candidate receipt is outside the canonical package-candidate root.' }
  $iso = [IO.Path]::GetFullPath((Join-Path $candidateRoot ([string]$candidate.iso.file)))
  if (-not (Split-Path -Parent $iso).Equals($candidateRoot, [StringComparison]::OrdinalIgnoreCase)) { throw 'Candidate ISO escaped its candidate directory.' }
  Assert-Leaf $iso 'Exact candidate ISO' | Out-Null
  $isoHash = Sha256 $iso
  if (-not $isoHash.Equals([string]$candidate.iso.sha256, [StringComparison]::OrdinalIgnoreCase)) { throw 'Exact candidate ISO hash differs from its candidate receipt.' }
  $producerHash = Sha256 $script:ProducerPath

  $listingText = Invoke-Checked $SevenZipPath @('l', '-slt', $iso) 'Independently re-list exact candidate ISO' $script:EvidenceRoot
  if ($listingText -notmatch '(?im)^Type = Udf$') { throw 'Exact ISO is not independently recognized as UDF.' }
  $listingPath = Join-Path $script:EvidenceRoot 'candidate_iso_listing.txt'
  Write-Utf8 $listingPath ($listingText + "`n")
  $required = @('Install_VoxVulgi.exe', 'README.txt', 'release_manifest.json', 'payload/runtime_manifest.json', 'payload/payload_tools.7z', 'payload/payload_models.7z', 'payload/payload_huggingface.7z', 'payload/payload_voice_backends.7z')
  $listed = @([regex]::Matches($listingText, '(?im)^Path = (?<path>.+)$') | ForEach-Object { $_.Groups['path'].Value.Trim().Replace('\', '/').TrimStart('/') })
  foreach ($path in $required) { if (-not @($listed | Where-Object { $_.Equals($path, [StringComparison]::OrdinalIgnoreCase) }).Count) { throw "Exact ISO is missing $path" } }
  if (@($listed | Where-Object { $_ -match '(?i)\.bin$' }).Count) { throw 'Exact ISO contains a forbidden companion .bin slice.' }

  $script:MountedImage = Mount-DiskImage -ImagePath $iso -PassThru -ErrorAction Stop
  $volume = $script:MountedImage | Get-Volume | Where-Object DriveLetter | Select-Object -First 1
  if (-not $volume) { throw 'Mounted ISO has no readable drive-letter volume.' }
  $mountRoot = "$($volume.DriveLetter):\"
  $installer = Join-Path $mountRoot 'Install_VoxVulgi.exe'
  Assert-Leaf $installer 'Mounted root installer entrypoint' | Out-Null
  $releaseManifestPath = Join-Path $mountRoot 'release_manifest.json'
  Assert-Leaf $releaseManifestPath 'Mounted release manifest' | Out-Null
  $releaseManifest = Get-Content -Raw -LiteralPath $releaseManifestPath | ConvertFrom-Json
  if ([string]$releaseManifest.schema -cne 'voxvulgi.offline_release.v1' -or [string]$releaseManifest.app_version -cne $version -or [string]$releaseManifest.runtime_id -cne [string]$candidate.runtime_id) { throw 'Mounted release manifest identity differs from the candidate.' }
  if (-not (Sha256 $installer).Equals([string]$releaseManifest.wrapper.sha256, [StringComparison]::OrdinalIgnoreCase)) { throw 'Mounted wrapper hash differs from the mounted release manifest.' }
  foreach ($archive in @($releaseManifest.archives)) {
    $archivePath = Join-Path $mountRoot ([string]$archive.file).Replace('/', '\')
    Assert-Leaf $archivePath "Mounted archive $($archive.file)" | Out-Null
    if ((Get-Item -LiteralPath $archivePath).Length -ne [int64]$archive.bytes -or
        -not (Sha256 $archivePath).Equals([string]$archive.sha256, [StringComparison]::OrdinalIgnoreCase)) { throw "Mounted archive identity differs: $($archive.file)" }
  }
  $wrapperManifest = Assert-AsInvokerManifest $installer 'wrapper'
  $cleanInnoLog = Join-Path $script:EvidenceRoot 'clean_install_inno.log'
  $clean = Invoke-BoundedProcess $installer @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$cleanInnoLog") $InstallTimeoutSeconds 'Clean full-offline installation'
  if ($clean.exit_code -ne 0 -or $clean.elapsed_seconds -gt 1800) { throw "Clean full-offline installation failed/timed out: $($clean | ConvertTo-Json -Compress)" }
  $cleanPost = Get-InstalledPostcondition $version
  $binaryManifest = Assert-AsInvokerManifest $cleanPost.binary_path 'installed core binary'
  $cleanDurable = Assert-InstallerDurability $version 'clean install'
  $cleanManagedPayload = Get-ManagedPayloadSnapshot 'exact clean candidate install'
  $surrealServer = Assert-Leaf (Join-Path (Split-Path -Parent $cleanPost.binary_path) 'runtime\surrealdb\surreal.exe') 'Installed SurrealDB server beside the main binary'
  $surrealServerClean = [ordered]@{ path = $surrealServer.FullName; bytes = [int64]$surrealServer.Length; sha256 = Sha256 $surrealServer.FullName }
  $referenceMediaFull = [IO.Path]::GetFullPath($ReferenceMedia)

  # Every app launch below is hidden and runs on a new proof profile beside the standard
  # app-data folder, with a byte-identical copy of the installed runtime generation inside it.
  $proofRoot = New-ProofProfile 'profile'
  $runtimeCopy = Copy-InstalledRuntimeIntoProofProfile $proofRoot $cleanManagedPayload
  $firstLaunch = Start-InstalledHiddenApp $cleanPost.binary_path $proofRoot $version
  Assert-HiddenAppUsesProofRuntime $firstLaunch $proofRoot
  $workflow = Invoke-InstalledOfflineWorkflow $script:OwnedBridge $cleanPost.binary_path $proofRoot $referenceMediaFull $version
  $seed = Invoke-RetainedDataSeed $script:OwnedBridge $proofRoot $referenceMediaFull
  $logicalBefore = Get-RetainedDataSnapshot $script:OwnedBridge $seed
  $firstClose = Stop-InstalledHiddenApp
  $observedFirstRun = $workflow.process.observed
  foreach ($row in @($firstClose.observed_executables)) { $observedFirstRun[[string]$row.pid] = $row }
  $workflow.process = [ordered]@{ pid = $workflow.process.pid; observed_executables = @(Assert-OwnedProcessObservationTerminal $observedFirstRun $cleanPost.binary_path $proofRoot); terminal_descendants = 0 }

  # The stopped proof profile becomes the retained data of this account. Its SurrealDB store
  # is copied and hashed as plain files; nothing opens it while no app owns it.
  $retainedExclusions = @('installed_local_app_data', 'webview')
  $twinBefore = Get-RetainedTreeIdentity $proofRoot $retainedExclusions
  Copy-RetainedTreeIntoStandardProfile $proofRoot $retainedExclusions
  $standardBefore = Get-RetainedTreeIdentity $script:UserDataRoot @('diagnostics/installer')
  foreach ($field in @('file_count', 'directory_count', 'byte_count', 'tree_sha256')) { if ([string]$standardBefore.$field -cne [string]$twinBefore.$field) { throw "Retained data placed in the standard app-data folder differs from the stopped proof profile at $field." } }
  foreach ($retainedEntry in @('surrealkv', 'surreal_credentials.json', 'surreal_activation.json', 'config')) { if (-not (Test-Path -LiteralPath (Join-Path $script:UserDataRoot $retainedEntry))) { throw "Retained data in the standard app-data folder lacks $retainedEntry." } }
  $beforePath = Join-Path $script:EvidenceRoot 'update_state_before.json'
  Write-Json $beforePath ([ordered]@{ protected_tree = $standardBefore; logical = $logicalBefore })

  $managedSentinels = Add-ManagedPayloadRefreshSentinels
  $managedBeforeUpdate = Get-ManagedPayloadSnapshot 'pre-update stale fixture'
  foreach ($name in @('tools', 'models', 'huggingface', 'voice_backends')) {
    if ([string]$cleanManagedPayload.$name.tree_identity.tree_sha256 -ceq [string]$managedBeforeUpdate.$name.tree_identity.tree_sha256) { throw "Managed-root sentinel did not alter the pre-update tree identity for $name." }
  }
  $managedProcessRows = Start-ManagedUpdateProcessProbes $cleanPost.binary_path
  $managedLaunchBoundary = Assert-ManagedUpdateProcessProbesActiveAtLaunch $managedProcessRows
  $updateInnoLog = Join-Path $script:EvidenceRoot 'update_install_inno.log'
  $updateStartedAtUtc = [DateTime]::UtcNow
  $updateStartedTicks = [Diagnostics.Stopwatch]::GetTimestamp()
  $update = Invoke-BoundedProcess $installer @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$updateInnoLog") $InstallTimeoutSeconds 'Full-offline update installation'
  $updateFinishedTicks = [Diagnostics.Stopwatch]::GetTimestamp()
  $updateFinishedAtUtc = [DateTime]::UtcNow
  if ($update.exit_code -ne 0 -or $update.elapsed_seconds -gt 1800) { throw "Full-offline update failed/timed out: $($update | ConvertTo-Json -Compress)" }
  $managedRuntimeShutdown = Complete-ManagedUpdateProcessProbes $managedProcessRows $managedLaunchBoundary $updateStartedAtUtc $updateStartedTicks $updateFinishedAtUtc $updateFinishedTicks
  $updatePost = Get-InstalledPostcondition $version
  $updateDurable = Assert-InstallerDurability $version 'update install'
  $managedRuntimeShutdown['durable_log_binding'] = Assert-ManagedRuntimeDurableClosure $updateDurable.final_snapshot.path $managedRuntimeShutdown.processes
  $managedAfterUpdate = Get-ManagedPayloadSnapshot 'post-update installed payload'
  $managedPayloadRefresh = Assert-ManagedPayloadRefresh $cleanManagedPayload $managedBeforeUpdate $managedSentinels $managedAfterUpdate
  $surrealServerAfter = Assert-Leaf (Join-Path (Split-Path -Parent $updatePost.binary_path) 'runtime\surrealdb\surreal.exe') 'Installed SurrealDB server after update'
  if ((Sha256 $surrealServerAfter.FullName) -cne [string]$surrealServerClean.sha256) { throw 'Installed SurrealDB server differs after update of the same candidate.' }

  # Retained-data proof, part 1: Update left every retained file byte-for-byte unchanged.
  $standardAfter = Get-RetainedTreeIdentity $script:UserDataRoot @('diagnostics/installer')
  $twinAfter = Get-RetainedTreeIdentity $proofRoot $retainedExclusions
  foreach ($field in @('file_count', 'directory_count', 'byte_count', 'tree_sha256')) {
    if ([string]$standardAfter.$field -cne [string]$standardBefore.$field) { throw "Retained app data in the standard app-data folder changed across update at $field." }
    if ([string]$twinAfter.$field -cne [string]$standardAfter.$field) { throw "The stopped proof profile is no longer byte-identical to the retained app data at $field." }
  }
  # Part 2: the updated app opens those same bytes and returns the same records. It opens the
  # proof profile, proven byte-identical to the retained folder just above, because a hidden
  # launch refuses the standard app-data folder. The runtime copy inside the proof profile
  # was taken from the clean install; Assert-ManagedPayloadRefresh proved the updated
  # generation equal to it.
  $secondLaunch = Start-InstalledHiddenApp $updatePost.binary_path $proofRoot $version
  Assert-HiddenAppUsesProofRuntime $secondLaunch $proofRoot
  $logicalAfter = Get-RetainedDataSnapshot $script:OwnedBridge $seed
  $secondClose = Stop-InstalledHiddenApp
  $observedSecondRun = @{}
  foreach ($row in @($secondClose.observed_executables)) { $observedSecondRun[[string]$row.pid] = $row }
  $secondClose['observed_executables'] = @(Assert-OwnedProcessObservationTerminal $observedSecondRun $updatePost.binary_path $proofRoot)
  $afterPath = Join-Path $script:EvidenceRoot 'update_state_after.json'
  Write-Json $afterPath ([ordered]@{ protected_tree = $standardAfter; logical = $logicalAfter })
  if ((Sha256 $beforePath) -ne (Sha256 $afterPath)) { throw 'Protected file hashes and/or SurrealDB logical records changed across update.' }
  if ($cleanPost.generation -eq $updatePost.generation) { throw 'Update did not produce a fresh install generation.' }
  $firewallAfter = Get-CanonicalFirewallAttestation
  if (($firewallBefore | ConvertTo-Json -Depth 20 -Compress) -cne ($firewallAfter | ConvertTo-Json -Depth 20 -Compress)) { throw 'Canonical outbound+loopback firewall attestation changed during runtime proof.' }
  $networkPath = Join-Path $script:EvidenceRoot 'os_network_isolation.json'
  # The app reaches its own database server and serves its agent bridge on loopback TCP, so a
  # passing run shows loopback TCP inside this account worked; the outbound block is the
  # zero-download control.
  Write-Json $networkPath ([ordered]@{ policy = 'canonical_sid_bound_outbound_and_loopback_firewall_block'; before = $firewallBefore; after = $firewallAfter; loopback_tcp_used_by_app_database_and_bridge = $true; covered_executables = @($workflow.process.observed_executables); terminal_descendants = [int]$workflow.process.terminal_descendants })

  $receipt = [ordered]@{
    schema = 'voxvulgi.offline_full_runtime_proof.v3'; outcome = 'passed'; generated_at_utc = [DateTime]::UtcNow.ToString('o')
    producer = [ordered]@{ path = $script:ProducerPath; sha256 = $producerHash }
    app_version = $version
    reference_media = [ordered]@{ path = $referenceMediaFull; sha256 = Sha256 $ReferenceMedia; bytes = [int64](Get-Item -LiteralPath $ReferenceMedia).Length }
    candidate = [ordered]@{ receipt_path = $candidatePath; receipt_sha256 = Sha256 $candidatePath; candidate_root = $candidateRoot; iso_path = $iso; iso_sha256 = $isoHash; iso_rehash_sha256 = Sha256 $iso; iso_listing = [ordered]@{ path = $listingPath; sha256 = Sha256 $listingPath; filesystem = 'UDF'; required_paths = $required; bin_slices = 0 } }
    qualification_binding = [ordered]@{ runtime_id = [string]$candidate.runtime_id; qualified_runtime_receipt_sha256 = [string]$candidate.qualified_runtime_receipt_sha256 }
    release_manifest = [ordered]@{ path = $releaseManifestPath; sha256 = Sha256 $releaseManifestPath }
    standard_user_session = $session
    no_uac = [ordered]@{ wrapper_manifest = $wrapperManifest; installed_binary_manifest = $binaryManifest; standard_user_non_admin = $true }
    clean_install = [ordered]@{ exit_code = $clean.exit_code; elapsed_seconds = $clean.elapsed_seconds; inno_log = [ordered]@{ path = $cleanInnoLog; sha256 = Sha256 $cleanInnoLog }; postcondition = $cleanPost; durable = $cleanDurable; surreal_server = $surrealServerClean }
    hidden_app = [ordered]@{ launch_flag = '--surreal-installed-profile-proof'; proof_profile_parent = $script:ProofProfileParent; runtime_copy = $runtimeCopy; first_launch = $firstLaunch; first_close = $firstClose; second_launch = $secondLaunch; second_close = $secondClose }
    offline_workflow = $workflow
    network_isolation = [ordered]@{ path = $networkPath; sha256 = Sha256 $networkPath; firewall_schema = 'voxvulgi.offline_firewall_attestation.v1'; download_count = 0; loopback_tcp_used_by_app_database_and_bridge = $true; covered_executables = @($workflow.process.observed_executables); terminal_descendants = [int]$workflow.process.terminal_descendants }
    update = [ordered]@{ exit_code = $update.exit_code; elapsed_seconds = $update.elapsed_seconds; inno_log = [ordered]@{ path = $updateInnoLog; sha256 = Sha256 $updateInnoLog }; postcondition = $updatePost; durable = $updateDurable; seed = $seed; before = [ordered]@{ path = $beforePath; sha256 = Sha256 $beforePath }; after = [ordered]@{ path = $afterPath; sha256 = Sha256 $afterPath }; protected_state_unchanged = $true; retained_data = [ordered]@{ contract = 'voxvulgi.surrealdb_retained_data_proof.v1'; standard_app_data_root = $script:UserDataRoot; excluded_from_standard_tree = @('diagnostics/installer'); excluded_from_proof_profile = $retainedExclusions; standard_tree_before = $standardBefore; standard_tree_after = $standardAfter; proof_profile_tree_before = $twinBefore; proof_profile_tree_after = $twinAfter; retained_files_byte_identical_across_update = $true; updated_app_opened_byte_identical_twin = $true; logical_records_identical_across_update = $true }; representative_classes = @('preferences','subscription_lists','playlists','playlist_memberships','library_items'); generation_changed = $true; managed_payload_refresh = $managedPayloadRefresh; managed_runtime_shutdown = $managedRuntimeShutdown }
  }
  $receiptPath = Join-Path $script:EvidenceRoot 'offline_full_runtime_proof.json'
  Write-Json $receiptPath $receipt
  $script:ProofPassed = $true
  Step "Runtime proof passed and is bound to exact ISO $isoHash; receipt=$receiptPath"
} finally {
  $cleanupRun = Invoke-AllRuntimeCleanupSteps @(
    [ordered]@{ name = 'owned_app'; action = { Stop-OwnedApp } },
    [ordered]@{ name = 'owned_update_processes'; action = { Stop-OwnedUpdateProcesses } },
    [ordered]@{ name = 'owned_managed_sentinels'; action = { Remove-OwnedManagedSentinels } },
    [ordered]@{ name = 'owned_proof_profiles'; action = { Remove-OwnedProofProfiles } },
    [ordered]@{ name = 'mounted_iso'; action = { if ($null -ne $script:MountedImage) { Dismount-DiskImage -ImagePath $script:MountedImage.ImagePath -ErrorAction Stop } } },
    [ordered]@{ name = 'transcript'; action = { if ($script:TranscriptStarted) { Stop-Transcript | Out-Null; $script:TranscriptStarted = $false } } }
  )
  if ($cleanupRun.errors.Count -gt 0) { $script:ProofPassed = $false }
  if (-not $script:ProofPassed -and (Test-Path -LiteralPath $script:EvidenceRoot -PathType Container)) {
    try { [IO.Directory]::Delete($script:EvidenceRoot, $true) }
    catch { $cleanupRun.errors.Add("failed_evidence: $($_.Exception.Message)") }
  }
  if ($cleanupRun.errors.Count -gt 0) {
    throw "Runtime-proof cleanup failed after all cleanup steps executed: $(@($cleanupRun.errors) -join ' | ')"
  }
}

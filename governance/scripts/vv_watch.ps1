[CmdletBinding()]
param(
    [int]$DurationSeconds = 300,
    [int]$IntervalSeconds = 2,
    [string]$OutputRoot,
    [string]$AppDataDir,
    [string]$ProcessName = "desktop",
    [int]$TargetProcessId = 0,
    [int64]$TargetStartedAtMs = 0,
    [string]$TargetExecutablePath,
    [switch]$SelfTest,
    [switch]$Quiet,
    [switch]$NoPathProbe,
    [switch]$IncludeToolingProbe,
    [string]$IncidentId,
    [string]$WprProfilePath
)

$ErrorActionPreference = "Stop"

function Now-Ms {
    return [int64][DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
}

function Write-Utf8NoBomFile([string]$Path, [string]$Content) {
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
}

function Append-Utf8NoBomLine([string]$Path, [string]$Content) {
    $encoding = New-Object System.Text.UTF8Encoding($false)
    $writer = New-Object System.IO.StreamWriter($Path, $true, $encoding)
    try {
        $writer.WriteLine($Content)
    } finally {
        $writer.Dispose()
    }
}

function Get-OptionalFileLength([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) {
        return $null
    }
    try {
        $item = Get-Item -LiteralPath $Path -ErrorAction Stop
        if ($item.PSIsContainer) {
            return $null
        }
        return [int64]$item.Length
    } catch {
        return $null
    }
}

function Convert-ToJsonLine($Value, [int]$Depth = 10) {
    return ($Value | ConvertTo-Json -Depth $Depth -Compress)
}

function Redact-CommandLine([string]$CommandLine) {
    if ([string]::IsNullOrWhiteSpace($CommandLine)) {
        return $CommandLine
    }
    $redacted = $CommandLine
    $redacted = [regex]::Replace($redacted, '(?i)(--cookies(?:-from-browser)?\s+)"[^"]*"', '$1"<redacted>"')
    $redacted = [regex]::Replace($redacted, '(?i)(--cookies(?:-from-browser)?\s+)\S+', '$1<redacted>')
    $redacted = [regex]::Replace($redacted, '(?i)(--header(?:=|\s+))(["''])(\s*(?:proxy-)?authorization\s*:)\s*.*?\2', '$1$2$3 <redacted>$2')
    $redacted = [regex]::Replace($redacted, '(?i)\b(?:proxy-)?authorization\b\s*[:=]\s*(?:bearer|basic)\s+(?:"[^"]*"|''[^'']*''|[^\s,;:=]+)', 'Authorization: <redacted>')
    $redacted = [regex]::Replace($redacted, '(?i)(--(?:password|proxy|username|user-data-dir|profile-directory|auth|authorization)(?:=|\s+))(?:"[^"]*"|\S+)', '$1<redacted>')
    $redacted = [regex]::Replace($redacted, '(?i)(token|password|secret|cookie)=([^&\s"]+)', '$1=<redacted>')
    $redacted = [regex]::Replace($redacted, '(?i)(https?://)[^/@\s:]+:[^/@\s]+@', '$1<redacted>@')
    $redacted = [regex]::Replace($redacted, '(?i)[A-Z]:\\Users\\[^\s"]+', '<redacted_path>')
    $redacted = [regex]::Replace($redacted, '(?i)/(?:Users|home)/[^\s"]+', '<redacted_path>')
    return $redacted
}

function Test-SharedRedactionVectors {
    $vectorsPath = @(
        (Join-Path $PSScriptRoot "..\..\product\diagnostics\redaction_adversarial_vectors.json"),
        (Join-Path $PSScriptRoot "..\..\..\diagnostics\redaction_adversarial_vectors.json")
    ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if ([string]::IsNullOrWhiteSpace([string]$vectorsPath)) {
        throw "Shared redaction vector file is missing from the repository or shipped watcher layout"
    }
    $vectors = Get-Content -LiteralPath $vectorsPath -Raw | ConvertFrom-Json
    foreach ($vector in $vectors) {
        $redacted = Redact-CommandLine ([string]$vector.input)
        foreach ($secret in $vector.secrets) {
            if ($redacted.IndexOf([string]$secret, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "redaction self-test leaked shared secret: $secret"
            }
        }
        foreach ($context in $vector.preserve) {
            if ($redacted.IndexOf([string]$context, [StringComparison]::OrdinalIgnoreCase) -lt 0) {
                throw "redaction self-test removed useful context: $context"
            }
        }
        if ($redacted -notmatch '<redacted>') { throw "redaction self-test produced no marker" }
    }
}

function Get-ActiveAppIncidentId([string]$AppDir) {
    try {
        $traceDir = Get-DiagnosticsTraceDir -AppDir $AppDir
        $capturePath = Join-Path $traceDir "capture_state.json"
        if (-not (Test-Path -LiteralPath $capturePath -PathType Leaf)) { return $null }
        $capture = Get-Content -LiteralPath $capturePath -Raw | ConvertFrom-Json
        $isPreassignedArmedIncident = $capture.mode -eq "normal" -and -not [string]::IsNullOrWhiteSpace([string]$capture.armed_trigger)
        if (($capture.mode -eq "incident" -or $isPreassignedArmedIncident) -and -not [string]::IsNullOrWhiteSpace([string]$capture.incident_id)) {
            return [string]$capture.incident_id
        }
    } catch {}
    return $null
}

function Adopt-ActiveAppIncident(
    [string]$AppDir,
    [hashtable]$Metadata,
    [string]$RunDir,
    [ref]$CurrentIncidentId,
    [ref]$CurrentIncidentSource
) {
    if ([string]$CurrentIncidentSource.Value -ne "watch_only_unmatched") { return $false }
    $activeIncidentId = Get-ActiveAppIncidentId -AppDir $AppDir
    if ([string]::IsNullOrWhiteSpace([string]$activeIncidentId)) { return $false }
    $CurrentIncidentId.Value = [string]$activeIncidentId
    $CurrentIncidentSource.Value = "active_app_capture_after_watch_start"
    $Metadata.incident_id = [string]$activeIncidentId
    $Metadata.incident_source = "active_app_capture_after_watch_start"
    $Metadata.incident_inherited_at_ms = Now-Ms
    Write-Utf8NoBomFile -Path (Join-Path $RunDir "metadata.json") -Content ((Convert-ToJsonLine $Metadata 8) + "`n")
    return $true
}

function Update-SampleIncidentCorrelation([object]$Sample, [string]$AppDir, [string]$IncidentId) {
    if ($null -eq $Sample) { return }
    $Sample.incident_id = $IncidentId
    $processPid = if ($Sample.process -and $Sample.process.root) { $Sample.process.root.pid } else { $null }
    $processStartedAtMs = if ($Sample.bridge -and $Sample.bridge.file) { $Sample.bridge.file.started_at_ms } else { $null }
    $Sample.trace = Get-TraceSummary -AppDir $AppDir -CurrentProcessPid $processPid -ProcessStartedAtMs $processStartedAtMs -CorrelationIncidentId $IncidentId
}

function Write-SampleSnapshot([string]$Path, [object[]]$Samples) {
    $lines = @($Samples | ForEach-Object { Convert-ToJsonLine $_ 14 })
    $content = if ($lines.Count -gt 0) { ($lines -join "`n") + "`n" } else { "" }
    Write-Utf8NoBomFile -Path $Path -Content $content
}

function Quote-ProcessArg([string]$Value) {
    if ($null -eq $Value) {
        return '""'
    }
    return '"' + (($Value -replace '\\', '\\') -replace '"', '\"') + '"'
}

function Join-ProcessArguments([string[]]$Arguments) {
    if ($null -eq $Arguments -or $Arguments.Count -eq 0) {
        return ""
    }
    return (($Arguments | ForEach-Object { Quote-ProcessArg $_ }) -join " ")
}

function Invoke-ProcessCapture([string]$FilePath, [string[]]$Arguments, [int]$TimeoutMilliseconds) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $FilePath
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.Arguments = Join-ProcessArguments -Arguments $Arguments
    $proc = [System.Diagnostics.Process]::new()
    $proc.StartInfo = $psi
    $started = $false
    try {
        $started = $proc.Start()
        if (-not $started) {
            return [ordered]@{
                ok = $false
                timed_out = $false
                exit_code = $null
                stdout = ""
                stderr = "process failed to start"
            }
        }
        if (-not $proc.WaitForExit($TimeoutMilliseconds)) {
            try { $proc.Kill() } catch {}
            return [ordered]@{
                ok = $false
                timed_out = $true
                exit_code = $null
                stdout = ""
                stderr = "timeout after ${TimeoutMilliseconds}ms"
            }
        }
        $stdout = $proc.StandardOutput.ReadToEnd()
        $stderr = $proc.StandardError.ReadToEnd()
        return [ordered]@{
            ok = ($proc.ExitCode -eq 0)
            timed_out = $false
            exit_code = $proc.ExitCode
            stdout = $stdout
            stderr = $stderr
        }
    } catch {
        return [ordered]@{
            ok = $false
            timed_out = $false
            exit_code = $null
            stdout = ""
            stderr = $_.Exception.Message
        }
    } finally {
        $proc.Dispose()
    }
}

function Invoke-JobWithTimeout([scriptblock]$ScriptBlock, [object[]]$ArgumentList, [int]$TimeoutSeconds) {
    $job = Start-Job -ScriptBlock $ScriptBlock -ArgumentList $ArgumentList
    try {
        $completed = Wait-Job -Job $job -Timeout $TimeoutSeconds
        if (-not $completed) {
            Stop-Job -Job $job -ErrorAction SilentlyContinue | Out-Null
            return [ordered]@{
                ok = $false
                timed_out = $true
                value = $null
                error = "timeout after ${TimeoutSeconds}s"
            }
        }
        $result = Receive-Job -Job $job -ErrorAction Stop
        return [ordered]@{
            ok = $true
            timed_out = $false
            value = $result
            error = $null
        }
    } catch {
        return [ordered]@{
            ok = $false
            timed_out = $false
            value = $null
            error = $_.Exception.Message
        }
    } finally {
        Remove-Job -Job $job -Force -ErrorAction SilentlyContinue | Out-Null
    }
}

function Get-AppDataDir {
    param([string]$Override)
    if (-not [string]::IsNullOrWhiteSpace($Override)) {
        return [System.IO.Path]::GetFullPath($Override)
    }
    return (Join-Path $env:APPDATA "com.voxvulgi.voxvulgi")
}

function Get-RepoDesktopVersion([string]$RepoRoot) {
    $packagePath = Join-Path $RepoRoot "product\desktop\package.json"
    if (-not (Test-Path -LiteralPath $packagePath -PathType Leaf)) {
        return $null
    }
    try {
        $package = Get-Content -LiteralPath $packagePath -Raw | ConvertFrom-Json
        if ($package.version) {
            return [string]$package.version
        }
    } catch {
        return $null
    }
    return $null
}

function Get-ExecutableProductVersion([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path) -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $null
    }
    try {
        $version = (Get-Item -LiteralPath $Path).VersionInfo.ProductVersion
        if (-not [string]::IsNullOrWhiteSpace($version)) {
            return [string]$version
        }
    } catch {
        return $null
    }
    return $null
}

function Read-BridgeInfo([string]$AppDir) {
    $jsonPath = Join-Path $AppDir "agent_bridge.json"
    $portPath = Join-Path $AppDir "agent_bridge_port.txt"
    $info = [ordered]@{
        json_path = $jsonPath
        port_path = $portPath
        exists = $false
        pid = $null
        port = $null
        started_at_ms = $null
        pid_alive = $false
        stale = $false
        source = $null
        error = $null
    }

    try {
        if (Test-Path -LiteralPath $jsonPath -PathType Leaf) {
            $raw = Get-Content -LiteralPath $jsonPath -Raw
            $parsed = $raw | ConvertFrom-Json
            $info.exists = $true
            $info.source = "json"
            $info.pid = [int]$parsed.pid
            $info.port = [int]$parsed.port
            $info.started_at_ms = [int64]$parsed.started_at_ms
        } elseif (Test-Path -LiteralPath $portPath -PathType Leaf) {
            $info.exists = $true
            $info.source = "port"
            $info.port = [int]((Get-Content -LiteralPath $portPath -Raw).Trim())
        }

        if ($info.pid -ne $null) {
            try {
                $null = Get-Process -Id $info.pid -ErrorAction Stop
                $info.pid_alive = $true
            } catch {
                $info.stale = $true
            }
        }
    } catch {
        $info.error = $_.Exception.Message
    }
    return $info
}

function Invoke-BridgeProbe($BridgeInfo) {
    $probe = [ordered]@{
        health_ok = $false
        health_elapsed_ms = $null
        state_ok = $false
        state_elapsed_ms = $null
        state = $null
        error = $null
    }
    if (-not $BridgeInfo.exists -or $BridgeInfo.port -eq $null -or $BridgeInfo.stale) {
        $probe.error = "no live bridge"
        return $probe
    }

    try {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $health = Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/agent/health" -f $BridgeInfo.port) -TimeoutSec 2
        $sw.Stop()
        $probe.health_elapsed_ms = [int]$sw.ElapsedMilliseconds
        $probe.health_ok = ($health.status -eq "ok")
    } catch {
        $probe.error = "health: $($_.Exception.Message)"
        return $probe
    }

    try {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $state = Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/agent/state" -f $BridgeInfo.port) -TimeoutSec 2
        $sw.Stop()
        $probe.state_elapsed_ms = [int]$sw.ElapsedMilliseconds
        $probe.state_ok = $true
        $probe.state = $state
    } catch {
        $probe.error = "state: $($_.Exception.Message)"
    }
    return $probe
}

function Find-AppProcess([string]$Name, $BridgeInfo) {
    if ($TargetProcessId -gt 0) {
        $target = Get-Process -Id $TargetProcessId -ErrorAction Stop
        if ([Math]::Abs(([DateTimeOffset]$target.StartTime.ToUniversalTime()).ToUnixTimeMilliseconds() - $TargetStartedAtMs) -gt 2000 -or $target.Path -ne $TargetExecutablePath) { throw "Bound target identity changed; no process-name fallback" }
        if ($BridgeInfo.pid_alive -and $BridgeInfo.pid -ne $TargetProcessId) { throw "Bridge differs from bound target" }
        return $target
    }
    if ($BridgeInfo.pid_alive -and $BridgeInfo.pid -ne $null) {
        try {
            return Get-Process -Id $BridgeInfo.pid -ErrorAction Stop
        } catch {
            # Fall through to process-name lookup.
        }
    }
    $matches = @(Get-Process -Name $Name -ErrorAction SilentlyContinue | Sort-Object StartTime -Descending)
    if ($matches.Count -gt 0) {
        return $matches[0]
    }
    return $null
}

function Get-RootProcessIo($RootProcess) {
    # Process accounting includes cached/logical I/O; it is not physical disk or file attribution.
    $row = [ordered]@{ ok = $false; pid = $null; creation_filetime = $null; sampled_at_ms = (Now-Ms); read_operation_count = $null; read_transfer_bytes = $null; read_transfer_delta_bytes = $null; interval_ms = $null; read_bytes_per_second = $null; identity_reset = $true; error = $null; scope = 'root_process_logical_io_not_physical_disk' }
    try {
        if ($null -eq $RootProcess) { throw 'Root process absent' }
        $row.pid = [int]$RootProcess.Id
        if (-not ('VoxVulgiWatchIo' -as [type])) {
            Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class VoxVulgiWatchIo {
 [StructLayout(LayoutKind.Sequential)] public struct Counters {
  public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount;
  public ulong ReadTransferCount, WriteTransferCount, OtherTransferCount;
 }
 public struct Sample { public Counters Io; public ulong Created; }
 [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr OpenProcess(uint access,bool inherit,uint pid);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool GetProcessIoCounters(IntPtr h,out Counters io);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool GetProcessTimes(IntPtr h,out ulong created,out ulong exited,out ulong kernel,out ulong user);
 [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
 public static Sample Read(uint pid) {
  var h=OpenProcess(0x1000,false,pid); if(h==IntPtr.Zero)throw new Win32Exception(Marshal.GetLastWin32Error());
  try { Sample s; ulong exited,kernel,user;
   if(!GetProcessTimes(h,out s.Created,out exited,out kernel,out user))throw new Win32Exception(Marshal.GetLastWin32Error());
   if(!GetProcessIoCounters(h,out s.Io))throw new Win32Exception(Marshal.GetLastWin32Error());
   return s;
  } finally { CloseHandle(h); }
 }
}
'@
        }
        $value = [VoxVulgiWatchIo]::Read([uint32]$RootProcess.Id)
        $createdMs = [int64]($value.Created / 10000) - 11644473600000
        if ([Math]::Abs($createdMs - ([DateTimeOffset]$RootProcess.StartTime.ToUniversalTime()).ToUnixTimeMilliseconds()) -gt 2) { throw 'PID changed between discovery and counter handle' }
        $tick = [Diagnostics.Stopwatch]::GetTimestamp()
        $key = "$($RootProcess.Id):$($value.Created)"
        $row.pid = [int]$RootProcess.Id; $row.creation_filetime = $value.Created
        $row.read_operation_count = $value.Io.ReadOperationCount; $row.read_transfer_bytes = $value.Io.ReadTransferCount
        if ($null -ne $script:RootIoPrevious -and $script:RootIoPrevious.key -eq $key -and $value.Io.ReadTransferCount -ge $script:RootIoPrevious.bytes) {
            $elapsed = ($tick - $script:RootIoPrevious.tick) * 1000.0 / [Diagnostics.Stopwatch]::Frequency
            if ($elapsed -gt 0) {
                $row.identity_reset = $false; $row.interval_ms = $elapsed
                $row.read_transfer_delta_bytes = [decimal]$value.Io.ReadTransferCount - [decimal]$script:RootIoPrevious.bytes
                $row.read_bytes_per_second = [double]$row.read_transfer_delta_bytes * 1000.0 / $elapsed
            }
        }
        $script:RootIoPrevious = @{ key = $key; bytes = $value.Io.ReadTransferCount; tick = $tick }
        $row.ok = $true
    } catch {
        $script:RootIoPrevious = $null
        $row.error = $_.Exception.Message
    }
    return $row
}

function Get-ProcessTreeSnapshot($RootProcess) {
    $snapshot = [ordered]@{
        root = $null
        descendants = @()
        heavy_descendants = @()
        webview_descendants = @()
        descendant_count = 0
        heavy_descendant_count = 0
        error = $null
    }
    if ($null -eq $RootProcess) {
        $snapshot.error = "process not found"
        return $snapshot
    }

    try {
        $all = @(Get-CimInstance Win32_Process)
        $ids = @([int]$RootProcess.Id)
        for ($i = 0; $i -lt 6; $i++) {
            $next = @($all | Where-Object { $ids -contains [int]$_.ParentProcessId } | Select-Object -ExpandProperty ProcessId)
            $ids = @($ids + $next | Sort-Object -Unique)
        }
        $rows = @($all | Where-Object { $ids -contains [int]$_.ProcessId })
        $processRows = @()
        foreach ($row in $rows) {
            $processRows += [ordered]@{
                pid = [int]$row.ProcessId
                parent_pid = [int]$row.ParentProcessId
                name = [string]$row.Name
                command_line = Redact-CommandLine ([string]$row.CommandLine)
                creation_date = if ($row.CreationDate) { [string]$row.CreationDate } else { $null }
            }
        }
        $heavy = @($processRows | Where-Object {
            $_.name -notmatch '(?i)^msedgewebview2\.exe$' -and
            (($_.name + " " + $_.command_line) -match '(?i)yt-dlp|ffmpeg|python(\.exe)?|pip(\.exe)?|kokoro|demucs|VoiceEncoder|torch\.cuda|nvidia-smi|spleeter|huggingface')
        })
        $webview = @(
            $processRows |
                Where-Object { $_.name -match '(?i)^msedgewebview2\.exe$' } |
                ForEach-Object {
                    $row = $_
                    $live = Get-Process -Id $row.pid -ErrorAction SilentlyContinue
                    [ordered]@{
                        pid = $row.pid
                        parent_pid = $row.parent_pid
                        command_line = $row.command_line
                        responding = if ($live) { [bool]$live.Responding } else { $null }
                        cpu_seconds = if ($live) { try { [double]$live.CPU } catch { $null } } else { $null }
                        working_set_bytes = if ($live) { try { [int64]$live.WorkingSet64 } catch { $null } } else { $null }
                        private_memory_bytes = if ($live) { try { [int64]$live.PrivateMemorySize64 } catch { $null } } else { $null }
                        read_operation_count = if ($live) { try { [int64]$live.ReadOperationCount } catch { $null } } else { $null }
                        write_operation_count = if ($live) { try { [int64]$live.WriteOperationCount } catch { $null } } else { $null }
                    }
                }
        )

        $rootStartTime = $null
        $rootCpuSeconds = $null
        $rootWorkingSetBytes = $null
        $rootPrivateMemoryBytes = $null
        $rootHandleCount = $null
        try { $rootStartTime = $RootProcess.StartTime.ToString("o") } catch {}
        try { $rootCpuSeconds = [double]$RootProcess.CPU } catch {}
        try { $rootWorkingSetBytes = [int64]$RootProcess.WorkingSet64 } catch {}
        try { $rootPrivateMemoryBytes = [int64]$RootProcess.PrivateMemorySize64 } catch {}
        try { $rootHandleCount = [int]$RootProcess.HandleCount } catch {}

        $snapshot.root = [ordered]@{
            pid = [int]$RootProcess.Id
            name = [string]$RootProcess.ProcessName
            path = [string]$RootProcess.Path
            executable_product_version = Get-ExecutableProductVersion -Path ([string]$RootProcess.Path)
            responding = [bool]$RootProcess.Responding
            start_time = $rootStartTime
            cpu_seconds = $rootCpuSeconds
            working_set_bytes = $rootWorkingSetBytes
            private_memory_bytes = $rootPrivateMemoryBytes
            handle_count = $rootHandleCount
            io = (Get-RootProcessIo -RootProcess $RootProcess)
        }
        $snapshot.descendants = $processRows
        $snapshot.heavy_descendants = $heavy
        $snapshot.webview_descendants = $webview
        $snapshot.descendant_count = $processRows.Count
        $snapshot.heavy_descendant_count = $heavy.Count
    } catch {
        $snapshot.error = $_.Exception.Message
    }
    return $snapshot
}

function Get-LightweightProcessSnapshot($RootProcess) {
    $snapshot = [ordered]@{
        root = $null
        descendants = @()
        heavy_descendants = @()
        webview_descendants = @()
        descendant_count = 0
        heavy_descendant_count = 0
        error = $null
    }
    if ($null -eq $RootProcess) {
        $snapshot.error = "process not found"
        return $snapshot
    }
    try {
        $RootProcess.Refresh()
        $rootStartTime = $null
        $rootCpuSeconds = $null
        $rootWorkingSetBytes = $null
        $rootPrivateMemoryBytes = $null
        $rootHandleCount = $null
        try { $rootStartTime = $RootProcess.StartTime.ToString("o") } catch {}
        try { $rootCpuSeconds = [double]$RootProcess.CPU } catch {}
        try { $rootWorkingSetBytes = [int64]$RootProcess.WorkingSet64 } catch {}
        try { $rootPrivateMemoryBytes = [int64]$RootProcess.PrivateMemorySize64 } catch {}
        try { $rootHandleCount = [int]$RootProcess.HandleCount } catch {}
        $snapshot.root = [ordered]@{
            pid = [int]$RootProcess.Id
            name = [string]$RootProcess.ProcessName
            path = [string]$RootProcess.Path
            executable_product_version = Get-ExecutableProductVersion -Path ([string]$RootProcess.Path)
            responding = [bool]$RootProcess.Responding
            start_time = $rootStartTime
            cpu_seconds = $rootCpuSeconds
            working_set_bytes = $rootWorkingSetBytes
            private_memory_bytes = $rootPrivateMemoryBytes
            handle_count = $rootHandleCount
            io = (Get-RootProcessIo -RootProcess $RootProcess)
        }
    } catch {
        $snapshot.error = $_.Exception.Message
    }
    return $snapshot
}

function Get-PythonEnvironmentProbe([string]$AppDir) {
    $python = Join-Path $AppDir "tools\python\venv\Scripts\python.exe"
    $probe = [ordered]@{
        python_path = $python
        exists = (Test-Path -LiteralPath $python -PathType Leaf)
        ok = $false
        timed_out = $false
        packages = $null
        module_specs = $null
        transformer_requirements = $null
        error = $null
    }
    if (-not $probe.exists) {
        $probe.error = "venv python missing"
        return $probe
    }

    $code = @'
import importlib.metadata as m
import importlib.util
import json

names = [
    "huggingface-hub",
    "huggingface_hub",
    "transformers",
    "kokoro",
    "numpy",
    "pandas",
    "torch",
    "openvoice",
    "MyShell-OpenVoice",
    "openvoice-cli",
    "cosyvoice",
    "pyttsx3",
    "Resemblyzer",
]
packages = {}
for name in names:
    try:
        packages[name] = m.version(name)
    except Exception as exc:
        packages[name] = {"missing": True, "error": str(exc)}
module_names = [
    "kokoro",
    "openvoice",
    "openvoice.api",
    "cosyvoice",
]
module_specs = {}
for name in module_names:
    try:
        spec = importlib.util.find_spec(name)
        module_specs[name] = {
            "found": spec is not None,
            "origin": getattr(spec, "origin", None) if spec is not None else None,
        }
    except Exception as exc:
        module_specs[name] = {"found": False, "error": str(exc)}
try:
    reqs = [r for r in (m.requires("transformers") or []) if "huggingface-hub" in r.lower()]
except Exception as exc:
    reqs = [f"ERROR: {exc}"]
print(json.dumps({"packages": packages, "module_specs": module_specs, "transformer_requirements": reqs}, ensure_ascii=False))
'@

    $tmp = [System.IO.Path]::GetTempFileName()
    $scriptPath = [System.IO.Path]::ChangeExtension($tmp, ".py")
    try {
        Write-Utf8NoBomFile -Path $scriptPath -Content $code
        $result = Invoke-ProcessCapture -FilePath $python -Arguments @($scriptPath) -TimeoutMilliseconds 20000
        if ($result.timed_out) {
            $probe.timed_out = $true
            $probe.error = "python package probe timed out"
            return $probe
        }
        if (-not $result.ok) {
            $probe.error = "python package probe exit $($result.exit_code): $($result.stderr)"
            return $probe
        }
        $parsed = $result.stdout | ConvertFrom-Json
        $probe.ok = $true
        $probe.packages = $parsed.packages
        $probe.module_specs = $parsed.module_specs
        $probe.transformer_requirements = @($parsed.transformer_requirements | Where-Object { $_ -match 'huggingface-hub' })
    } catch {
        $probe.error = $_.Exception.Message
    } finally {
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $scriptPath -Force -ErrorAction SilentlyContinue
    }
    return $probe
}

function Normalize-PackageName([string]$Name) {
    if ([string]::IsNullOrWhiteSpace($Name)) {
        return ""
    }
    return (($Name.ToLowerInvariant()) -replace '[-_.]+', '-')
}

function Get-ProbedPackageVersion($PythonProbe, [string]$Name) {
    if ($null -eq $PythonProbe -or $null -eq $PythonProbe.packages) {
        return $null
    }
    $aliases = @($Name)
    if ((Normalize-PackageName -Name $Name) -eq "openvoice") {
        $aliases += "MyShell-OpenVoice"
    }
    foreach ($alias in $aliases) {
        $wanted = Normalize-PackageName -Name $alias
        foreach ($property in @($PythonProbe.packages.PSObject.Properties)) {
            if ((Normalize-PackageName -Name $property.Name) -ne $wanted) {
                continue
            }
            $value = $property.Value
            if ($null -eq $value) {
                return $null
            }
            if ($value -is [string]) {
                return $value
            }
            if ($null -ne $value.missing -and [bool]$value.missing) {
                return $null
            }
            return [string]$value
        }
    }
    return $null
}

function Get-ProbedModuleFound($PythonProbe, [string]$Name) {
    if ($null -eq $PythonProbe -or $null -eq $PythonProbe.module_specs) {
        return $false
    }
    foreach ($property in @($PythonProbe.module_specs.PSObject.Properties)) {
        if ($property.Name -ne $Name) {
            continue
        }
        $value = $property.Value
        if ($null -eq $value) {
            return $false
        }
        if ($null -ne $value.found) {
            return [bool]$value.found
        }
        return $false
    }
    return $false
}

function Format-ProbedPackageValue($Value) {
    if ($null -eq $Value) {
        return "-"
    }
    if ($Value -is [string]) {
        return $Value
    }
    if ($null -ne $Value.missing -and [bool]$Value.missing) {
        return "missing"
    }
    return [string]$Value
}

function Get-Sha256Hex([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.IO.File]::ReadAllBytes($Path)
        return (($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString("x2") }) -join "")
    } finally {
        $sha.Dispose()
    }
}

function Get-Sha256HexFromText([string]$Text) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($Text)
        return (($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString("x2") }) -join "")
    } finally {
        $sha.Dispose()
    }
}

function Get-RequirementVersions([string]$Path) {
    $versions = [ordered]@{}
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $versions
    }
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*([A-Za-z0-9_.-]+)==([^ \t]+)') {
            $versions[$matches[1]] = $matches[2]
        }
    }
    return $versions
}

function Get-BundledLockfileProbe([string]$RepoRoot, [string]$PackName) {
    $lockPath = Join-Path $RepoRoot ("product\engine\resources\tooling\lockfiles\{0}.lock.json" -f $PackName)
    $probe = [ordered]@{
        lockfile_path = $lockPath
        exists = (Test-Path -LiteralPath $lockPath -PathType Leaf)
        rendered_sha = $null
        required_versions = [ordered]@{}
        source_pins = @()
        error = $null
    }
    if (-not $probe.exists) {
        $probe.error = "repo lockfile missing"
        return $probe
    }
    try {
        $lock = Get-Content -LiteralPath $lockPath -Raw | ConvertFrom-Json
        $rendered = "# auto-generated from $($lock.pack) (WP-0232). Do not edit by hand.`n"
        foreach ($pkg in @($lock.packages)) {
            if (-not $pkg.sha256) {
                throw "package $($pkg.name)==$($pkg.version) has no sha256"
            }
            $rendered += "$($pkg.name)==$($pkg.version) --hash=sha256:$($pkg.sha256)`n"
            $probe.required_versions[[string]$pkg.name] = [string]$pkg.version
        }
        $probe.rendered_sha = Get-Sha256HexFromText -Text $rendered
        $probe.source_pins = @($lock.source_pins)
    } catch {
        $probe.error = $_.Exception.Message
    }
    return $probe
}

function Get-VoicePackInstallProbe([string]$AppDir, [string]$RepoRoot, $PythonProbe) {
    $packNames = @("tts_neural_local_v1", "tts_voice_preserving_local_v1")
    $reqDir = Join-Path $AppDir "tools\python\models\.lockfile_requirements"
    $stateDir = Join-Path $AppDir "tools\python\install_state"
    $probe = [ordered]@{}

    foreach ($packName in $packNames) {
        $reqPath = Join-Path $reqDir ("{0}.requirements.txt" -f $packName)
        $statePath = Join-Path $stateDir ("{0}.json" -f $packName)
        $requiredVersions = Get-RequirementVersions -Path $reqPath
        $bundled = Get-BundledLockfileProbe -RepoRoot $RepoRoot -PackName $packName
        $reqExists = Test-Path -LiteralPath $reqPath -PathType Leaf
        $expectedSha = if ($reqExists) { Get-Sha256Hex -Path $reqPath } else { $null }
        $state = $null
        $stateError = $null
        if (Test-Path -LiteralPath $statePath -PathType Leaf) {
            try {
                $state = Get-Content -Raw -LiteralPath $statePath | ConvertFrom-Json
            } catch {
                $stateError = $_.Exception.Message
            }
        }

        $installedSha = if ($null -ne $state -and $state.lockfile_sha) { [string]$state.lockfile_sha } else { $null }
        $lastOutcome = if ($null -ne $state -and $state.last_outcome) { [string]$state.last_outcome } else { $null }
        $lockfileSatisfied = (
            $null -ne $expectedSha -and
            $null -ne $installedSha -and
            $lastOutcome -eq "completed" -and
            $expectedSha -eq $installedSha
        )
        $bundledLockfileSatisfied = (
            $null -ne $bundled.rendered_sha -and
            $null -ne $installedSha -and
            $lastOutcome -eq "completed" -and
            $bundled.rendered_sha -eq $installedSha
        )
        $renderedRequirementsStale = (
            $null -ne $expectedSha -and
            $null -ne $bundled.rendered_sha -and
            $expectedSha -ne $bundled.rendered_sha
        )

        $mismatches = @()
        foreach ($entry in $requiredVersions.GetEnumerator()) {
            $installedVersion = Get-ProbedPackageVersion -PythonProbe $PythonProbe -Name $entry.Key
            if ($null -ne $installedVersion -and $installedVersion -ne [string]$entry.Value) {
                $mismatches += [ordered]@{
                    package = [string]$entry.Key
                    required = [string]$entry.Value
                    installed = [string]$installedVersion
                }
            }
        }
        $packageVersionsSatisfied = (@($mismatches).Count -eq 0)
        $bundledMismatches = @()
        foreach ($entry in $bundled.required_versions.GetEnumerator()) {
            $installedVersion = Get-ProbedPackageVersion -PythonProbe $PythonProbe -Name $entry.Key
            if ($null -ne $installedVersion -and $installedVersion -ne [string]$entry.Value) {
                $bundledMismatches += [ordered]@{
                    package = [string]$entry.Key
                    required = [string]$entry.Value
                    installed = [string]$installedVersion
                }
            }
        }
        $bundledPackageVersionsSatisfied = (@($bundledMismatches).Count -eq 0)
        $runtimeModules = @()
        if ($packName -eq "tts_neural_local_v1") {
            $runtimeModules = @("kokoro")
        } elseif ($packName -eq "tts_voice_preserving_local_v1") {
            $runtimeModules = @("openvoice.api")
        }
        $runtimeModuleMismatches = @()
        foreach ($moduleName in $runtimeModules) {
            if (-not (Get-ProbedModuleFound -PythonProbe $PythonProbe -Name $moduleName)) {
                $runtimeModuleMismatches += [ordered]@{
                    module = $moduleName
                    required = $true
                    found = $false
                }
            }
        }
        $runtimeModulesSatisfied = (@($runtimeModuleMismatches).Count -eq 0)
        $runtimeReady = $bundledPackageVersionsSatisfied -and $runtimeModulesSatisfied
        $installReceiptStale = (
            -not $bundledLockfileSatisfied -and
            $runtimeReady -and
            -not [string]::IsNullOrWhiteSpace($installedSha)
        )
        $satisfied = $runtimeReady

        $probe[$packName] = [ordered]@{
            requirements_path = $reqPath
            requirements_exists = [bool]$reqExists
            expected_lockfile_sha = $expectedSha
            bundled_lockfile_path = $bundled.lockfile_path
            bundled_lockfile_exists = [bool]$bundled.exists
            bundled_lockfile_error = $bundled.error
            bundled_lockfile_sha = $bundled.rendered_sha
            bundled_lockfile_satisfied = [bool]$bundledLockfileSatisfied
            rendered_requirements_stale = [bool]$renderedRequirementsStale
            install_state_path = $statePath
            install_state_exists = [bool](Test-Path -LiteralPath $statePath -PathType Leaf)
            install_state_error = $stateError
            installed_lockfile_sha = $installedSha
            last_outcome = $lastOutcome
            lockfile_satisfied = [bool]$lockfileSatisfied
            package_versions_satisfied = [bool]$packageVersionsSatisfied
            bundled_package_versions_satisfied = [bool]$bundledPackageVersionsSatisfied
            runtime_modules = @($runtimeModules)
            runtime_modules_satisfied = [bool]$runtimeModulesSatisfied
            runtime_ready = [bool]$runtimeReady
            install_receipt_stale = [bool]$installReceiptStale
            satisfied = [bool]$satisfied
            version_mismatches = @($mismatches)
            bundled_version_mismatches = @($bundledMismatches)
            runtime_module_mismatches = @($runtimeModuleMismatches)
        }
    }

    return $probe
}

function Get-DbPath([string]$AppDir) {
    return (Join-Path $AppDir "surrealkv")
}

function Get-ConfiguredStorageRoots([string]$AppDir) {
    # Library roots for the bounded path probe. They come from the two root config files; the
    # watcher has no database connection to ask.
    $roots = New-Object System.Collections.Generic.List[object]
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    $featurePath = Join-Path $AppDir "config\feature_storage_roots.json"
    if (Test-Path -LiteralPath $featurePath -PathType Leaf) {
        try {
            $feature = Get-Content -LiteralPath $featurePath -Raw | ConvertFrom-Json
            foreach ($name in @("video_root", "instagram_root", "tiktok_root", "image_root", "localization_root")) {
                $value = [string]$feature.$name
                if (-not [string]::IsNullOrWhiteSpace($value) -and $seen.Add($value)) {
                    $roots.Add([ordered]@{ id = "feature:$name"; path = $value })
                }
            }
        } catch {}
    }
    $aliasPath = Join-Path $AppDir "config\root_aliases.json"
    if (Test-Path -LiteralPath $aliasPath -PathType Leaf) {
        try {
            $aliases = Get-Content -LiteralPath $aliasPath -Raw | ConvertFrom-Json
            foreach ($alias in @($aliases.aliases)) {
                $value = [string]$alias.to_root
                if (-not [string]::IsNullOrWhiteSpace($value) -and $seen.Add($value)) {
                    $roots.Add([ordered]@{ id = "alias:$($alias.id)"; path = $value })
                }
            }
        } catch {}
    }
    return @($roots | Select-Object -First 20)
}

function Invoke-DbProbe([string]$AppDir) {
    # WP-0354: the application database is the SurrealDB store folder. It belongs to the app's own
    # server process, so the watcher never opens or queries it: it measures the folder within a
    # file and time budget. Whether the database answers is what the bridge probe reports.
    $db = Get-DbPath -AppDir $AppDir
    $probe = [ordered]@{
        db_path = $db
        engine = "surrealdb"
        exists = (Test-Path -LiteralPath $db -PathType Container)
        store_files = $null
        store_bytes = $null
        store_measure_truncated = $false
        ok = $false
        timed_out = $false
        elapsed_ms = $null
        roots = @(Get-ConfiguredStorageRoots -AppDir $AppDir)
        error = $null
    }
    if (-not $probe.exists) {
        $probe.error = "db missing"
        return $probe
    }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    try {
        $files = 0
        $bytes = [int64]0
        foreach ($file in [System.IO.Directory]::EnumerateFiles($db, "*", [System.IO.SearchOption]::AllDirectories)) {
            if ($files -ge 5000 -or $sw.ElapsedMilliseconds -ge 1500) {
                $probe.store_measure_truncated = $true
                break
            }
            $length = Get-OptionalFileLength -Path $file
            if ($null -ne $length) {
                $files += 1
                $bytes += $length
            }
        }
        $probe.store_files = $files
        $probe.store_bytes = $bytes
        $probe.ok = $true
    } catch {
        $probe.error = $_.Exception.Message
    } finally {
        $sw.Stop()
        $probe.elapsed_ms = [int]$sw.ElapsedMilliseconds
    }
    return $probe
}

function Invoke-PathProbe([object[]]$Roots) {
    $results = @()
    foreach ($root in @($Roots | Select-Object -First 8)) {
        $path = [string]$root.path
        if ([string]::IsNullOrWhiteSpace($path)) {
            continue
        }
        $jobResult = Invoke-JobWithTimeout -TimeoutSeconds 2 -ArgumentList @($path) -ScriptBlock {
            param($p)
            $sw = [Diagnostics.Stopwatch]::StartNew()
            $exists = Test-Path -LiteralPath $p
            $itemKind = $null
            if ($exists) {
                $item = Get-Item -LiteralPath $p -ErrorAction Stop
                $itemKind = if ($item.PSIsContainer) { "directory" } else { "file" }
            }
            $sw.Stop()
            [pscustomobject]@{
                exists = $exists
                kind = $itemKind
                elapsed_ms = [int]$sw.ElapsedMilliseconds
            }
        }
        $value = $jobResult.value | Select-Object -First 1
        $results += [ordered]@{
            id = $root.id
            path = $path
            ok = [bool]$jobResult.ok
            timed_out = [bool]$jobResult.timed_out
            exists = if ($value) { [bool]$value.exists } else { $null }
            kind = if ($value) { $value.kind } else { $null }
            elapsed_ms = if ($value) { [int]$value.elapsed_ms } else { $null }
            error = $jobResult.error
        }
    }
    return $results
}

function Get-DiagnosticsTraceDir([string]$AppDir) {
    foreach ($configName in @("diagnostics_trace_dir.txt", "codex_diagnostics_dir.txt")) {
        $configPath = Join-Path $AppDir ("config\{0}" -f $configName)
        if (-not (Test-Path -LiteralPath $configPath -PathType Leaf)) {
            continue
        }
        try {
            $configured = (Get-Content -LiteralPath $configPath -Raw).Trim()
            if (-not [string]::IsNullOrWhiteSpace($configured)) {
                return [System.IO.Path]::GetFullPath($configured)
            }
        } catch {}
    }
    return (Join-Path $AppDir "diagnostics\traces")
}

function Get-WprCapability([string]$ProfilePath, [string]$RunDir) {
    $command = Get-Command wpr.exe -ErrorAction SilentlyContinue
    $profileExists = -not [string]::IsNullOrWhiteSpace($ProfilePath) -and
        (Test-Path -LiteralPath $ProfilePath -PathType Leaf)
    $receiptPath = Join-Path $RunDir "wpr_capability.json"
    $receipt = [ordered]@{
        available = ($null -ne $command -and $profileExists)
        wpr_exe = if ($command) { [string]$command.Source } else { $null }
        profile_path = if ($profileExists) { [System.IO.Path]::GetFullPath($ProfilePath) } else { $ProfilePath }
        profile_exists = [bool]$profileExists
        capture_started = $false
        reason = if ($null -eq $command) {
            "wpr.exe is not installed or not on PATH"
        } elseif (-not $profileExists) {
            "Provide -WprProfilePath with the Microsoft WebView2 WPR profile to enable an operator-triggered ETW capture"
        } else {
            "Capability ready; vvwatch does not auto-start heavyweight ETW capture"
        }
        example_start = if ($command -and $profileExists) { "wpr.exe -start `"$ProfilePath`" -filemode" } else { $null }
        example_stop = if ($command -and $profileExists) { "wpr.exe -stop `"$(Join-Path $RunDir 'webview2_trace.etl')`"" } else { $null }
    }
    Write-Utf8NoBomFile -Path $receiptPath -Content ((Convert-ToJsonLine $receipt 8) + "`n")
    return $receipt
}

function Get-BoundedDiagnosticsTraceRows([string]$TraceDir, [string]$CorrelationIncidentId, [int]$Limit = 750) {
    $recentLines = [Collections.Generic.List[string]]::new()
    $historicalBatches = [Collections.Generic.List[object]]::new()
    $maxCompressedGenerationBytes = 8MB
    $current = Join-Path $TraceDir "diagnostics_trace.jsonl"
    if (Test-Path -LiteralPath $current -PathType Leaf) {
        foreach ($line in @(Get-Content -LiteralPath $current -Tail $Limit -ErrorAction SilentlyContinue)) {
            $recentLines.Add([string]$line)
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($CorrelationIncidentId)) {
        $incidentTrace = Join-Path $TraceDir ("incidents\{0}\trace.jsonl" -f $CorrelationIncidentId)
        if (Test-Path -LiteralPath $incidentTrace -PathType Leaf) {
            foreach ($line in @(Get-Content -LiteralPath $incidentTrace -Tail $Limit -ErrorAction SilentlyContinue)) {
                $recentLines.Add([string]$line)
            }
        }
    }
    if ($recentLines.Count -lt $Limit) {
        $generationFiles = @(Get-ChildItem -LiteralPath $TraceDir -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^diagnostics_trace\.(?:generation\..+|[1-5])\.(?:jsonl|zip)$' } |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 5)
        foreach ($file in $generationFiles) {
            $batch = [Collections.Generic.List[string]]::new()
            if ($file.Extension -ne '.zip') {
                foreach ($line in @(Get-Content -LiteralPath $file.FullName -Tail $Limit -ErrorAction SilentlyContinue)) {
                    $batch.Add([string]$line)
                }
            } elseif ($file.Length -le $maxCompressedGenerationBytes) {
                try {
                    Add-Type -AssemblyName System.IO.Compression.FileSystem -ErrorAction SilentlyContinue
                    $archive = [IO.Compression.ZipFile]::OpenRead($file.FullName)
                    try { $entry = $archive.Entries | Select-Object -First 1; if ($entry) { $reader = [IO.StreamReader]::new($entry.Open()); try { $ring = [Collections.Generic.Queue[string]]::new(); while (($line = $reader.ReadLine()) -ne $null) { if ($ring.Count -ge $Limit) { $null = $ring.Dequeue() }; $ring.Enqueue($line) }; foreach ($line in $ring) { $batch.Add($line) } } finally { $reader.Dispose() } } } finally { $archive.Dispose() }
                } catch {}
            }
            if ($batch.Count -gt 0) {
                # Generations are inspected newest-first, then prepended so the final bounded
                # projection remains chronological before current and incident rows.
                $historicalBatches.Insert(0, @($batch))
            }
            if (($recentLines.Count + ($historicalBatches | ForEach-Object { $_.Count } | Measure-Object -Sum).Sum) -ge $Limit) {
                break
            }
        }
    }
    $lines = [Collections.Generic.List[string]]::new()
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($batch in $historicalBatches) {
        foreach ($line in $batch) {
            if (-not [string]::IsNullOrWhiteSpace($line) -and $seen.Add($line)) { $lines.Add($line) }
        }
    }
    foreach ($line in $recentLines) {
        if (-not [string]::IsNullOrWhiteSpace($line) -and $seen.Add($line)) { $lines.Add($line) }
    }
    return @($lines | Select-Object -Last $Limit | ForEach-Object { try { $_ | ConvertFrom-Json } catch { $null } } | Where-Object { $null -ne $_ })
}

function Get-TraceSummary([string]$AppDir, $CurrentProcessPid, $ProcessStartedAtMs, [string]$CorrelationIncidentId) {
    $traceDir = Get-DiagnosticsTraceDir -AppDir $AppDir
    $report = Join-Path $traceDir "freeze_reports\freeze_report_latest.json"
    $rawTrace = Join-Path $traceDir "diagnostics_trace.jsonl"
    $summary = [ordered]@{
        report_path = $report
        raw_trace_path = $rawTrace
        exists = (
            (Test-Path -LiteralPath $report -PathType Leaf) -or
            (Test-Path -LiteralPath $rawTrace -PathType Leaf)
        )
        app_version = $null
        report_pid = $null
        current_process_pid = $CurrentProcessPid
        process_started_at_ms = $ProcessStartedAtMs
        report_stale = $false
        current_page = $null
        event_counts = @{}
        top_slow_commands = @()
        command_started_count = 0
        command_completed_count = 0
        command_incomplete_count = 0
        max_command_overlap = 0
        database_contention_count = 0
        database_contention_internal_count = 0
        database_contention_external_or_unknown_count = 0
        panel_transition_count = 0
        slow_panel_transitions = @()
        cleanup_stage_commands = @()
        freeze_or_skew_count = 0
        tools_command_count = 0
        incident_ids = @()
        incident_event_count = 0
        correlation_incident_id = $CorrelationIncidentId
        correlation_matched = $false
        frontend_long_task_count = 0
        frontend_long_task_max_ms = 0
        startup_phase_event_count = 0
        startup_phase_error_count = 0
        startup_database_lock_error_count = 0
        startup_phase_errors = @()
        startup_latest_phases = @()
        startup_incomplete_phases = @()
        startup_schema_running = $false
        startup_hydration_latest = $null
        startup_hydration_event_count = 0
        heartbeat_ack_count = 0
        heartbeat_main_ack_count = 0
        heartbeat_worker_ack_count = 0
        heartbeat_late_count = 0
        heartbeat_duplicate_count = 0
        heartbeat_queue_overflow_count = 0
        heartbeat_emit_to_receive_max_ms = 0
        heartbeat_queue_dwell_max_ms = 0
        heartbeat_persist_to_source_ack_max_ms = 0
        error = $null
    }
    if (-not $summary.exists) {
        return $summary
    }
    try {
        $traceRows = @()
        if (Test-Path -LiteralPath $report -PathType Leaf) {
            $r = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
            $summary.app_version = $r.app_version
            $summary.report_pid = $r.pid
            if ($null -ne $r.pid) {
                $summary.report_stale = (
                    $null -eq $CurrentProcessPid -or
                    [int]$r.pid -ne [int]$CurrentProcessPid
                )
            }
            $summary.current_page = $r.agent_state.current_page
            $traceRows = @($r.recent_trace)
        }
        if ((Test-Path -LiteralPath $rawTrace -PathType Leaf) -or (Test-Path -LiteralPath (Join-Path $traceDir "incidents") -PathType Container)) {
            $liveRows = @(Get-BoundedDiagnosticsTraceRows -TraceDir $traceDir -CorrelationIncidentId $CorrelationIncidentId -Limit 750)
            if ($liveRows.Count -gt 0) {
                $traceRows = $liveRows
            }
        }
        if ($null -ne $ProcessStartedAtMs) {
            $traceRows = @($traceRows | Where-Object { $_.ts_ms -ge $ProcessStartedAtMs })
        }
        $counts = [ordered]@{}
        foreach ($g in @($traceRows | Group-Object event | Sort-Object Count -Descending)) {
            $counts[$g.Name] = $g.Count
        }
        $summary.event_counts = $counts
        $startupRows = @(
            $traceRows |
                Where-Object { $_.event -eq "startup_phase" } |
                Sort-Object { [int64]$_.ts_ms }
        )
        $summary.startup_phase_event_count = $startupRows.Count
        $latestStartupByPhase = [ordered]@{}
        foreach ($row in $startupRows) {
            $phaseId = [string]$row.details.phase_id
            if ([string]::IsNullOrWhiteSpace($phaseId)) { continue }
            $latestStartupByPhase[$phaseId] = [pscustomobject]@{
                phase_id = $phaseId
                label = [string]$row.details.label
                state = [string]$row.details.state
                error = if ($null -ne $row.details.error) { [string]$row.details.error } else { $null }
                ts_ms = [int64]$row.ts_ms
            }
        }
        $summary.startup_latest_phases = @($latestStartupByPhase.Values)
        $summary.startup_phase_errors = @(
            $summary.startup_latest_phases |
                Where-Object {
                    $_.state -eq "error" -or
                    -not [string]::IsNullOrWhiteSpace([string]$_.error)
                }
        )
        $summary.startup_phase_error_count = $summary.startup_phase_errors.Count
        $summary.startup_database_lock_error_count = @(
            $summary.startup_phase_errors |
                Where-Object { [string]$_.error -match '(?i)database.*(?:locked|busy)|(?:locked|busy).*database' }
        ).Count
        $summary.startup_incomplete_phases = @(
            $summary.startup_latest_phases |
                Where-Object { $_.state -in @("pending", "running") }
        )
        $summary.startup_schema_running = @(
            $summary.startup_incomplete_phases |
                Where-Object { $_.phase_id -eq "db_schema" }
        ).Count -gt 0
        $hydrationRows = @(
            $traceRows |
                Where-Object { $_.event -eq "startup_hydration_progress" } |
                Sort-Object { [int64]$_.details.revision }
        )
        $summary.startup_hydration_event_count = $hydrationRows.Count
        if ($hydrationRows.Count -gt 0) {
            $summary.startup_hydration_latest = $hydrationRows[-1].details
        }
        $heartbeatAckRows = @($traceRows | Where-Object { $_.event -eq "heartbeat_source_acknowledged" })
        $summary.heartbeat_ack_count = $heartbeatAckRows.Count
        $summary.heartbeat_main_ack_count = @($heartbeatAckRows | Where-Object { $_.details.source -eq "main_thread" }).Count
        $summary.heartbeat_worker_ack_count = @($heartbeatAckRows | Where-Object { $_.details.source -eq "worker" }).Count
        $summary.heartbeat_late_count = @($heartbeatAckRows | Where-Object { [bool]$_.details.late }).Count
        $summary.heartbeat_duplicate_count = @($heartbeatAckRows | Where-Object { [bool]$_.details.duplicate }).Count
        $summary.heartbeat_queue_overflow_count = @($heartbeatAckRows | Where-Object { [bool]$_.details.queue_overflow }).Count
        foreach ($row in $heartbeatAckRows) {
            if ($null -ne $row.details.received_at_ms -and $null -ne $row.details.emitted_at_ms) {
                $emitToReceive = [int64]$row.details.received_at_ms - [int64]$row.details.emitted_at_ms
                if ($emitToReceive -gt $summary.heartbeat_emit_to_receive_max_ms) { $summary.heartbeat_emit_to_receive_max_ms = $emitToReceive }
            }
            if ($null -ne $row.details.source_acknowledged_at_ms -and $null -ne $row.details.persisted_at_ms) {
                $persistToAck = [int64]$row.details.source_acknowledged_at_ms - [int64]$row.details.persisted_at_ms
                if ($persistToAck -gt $summary.heartbeat_persist_to_source_ack_max_ms) { $summary.heartbeat_persist_to_source_ack_max_ms = $persistToAck }
            }
            if ($null -ne $row.details.queue_dwell_ms) {
                $queueDwell = [int64]$row.details.queue_dwell_ms
                if ($queueDwell -gt $summary.heartbeat_queue_dwell_max_ms) { $summary.heartbeat_queue_dwell_max_ms = $queueDwell }
            }
        }
        $summary.top_slow_commands = @(
            $traceRows |
                Where-Object { $_.event -eq "command_slow" } |
                ForEach-Object { [pscustomobject]@{ cmd = $_.details.cmd; elapsed_ms = $_.details.elapsed_ms; ts_ms = $_.ts_ms } } |
                Sort-Object elapsed_ms -Descending |
                Select-Object -First 10
        )
        $commandEvents = @(
            $traceRows |
                Where-Object { $_.event -in @("command_started", "command_completed") } |
                Sort-Object `
                    @{ Expression = { [int64]$_.ts_ms }; Ascending = $true },
                    @{ Expression = { if ($_.event -eq "command_started") { 0 } else { 1 } }; Ascending = $true }
        )
        $activeCommands = @{}
        $maxOverlap = 0
        foreach ($row in $commandEvents) {
            $invocationId = [string]$row.details.invocation_id
            if ([string]::IsNullOrWhiteSpace($invocationId)) {
                continue
            }
            if ($row.event -eq "command_started") {
                $activeCommands[$invocationId] = [string]$row.details.cmd
                if ($activeCommands.Count -gt $maxOverlap) {
                    $maxOverlap = $activeCommands.Count
                }
            } else {
                $activeCommands.Remove($invocationId)
            }
        }
        $summary.command_started_count = @($traceRows | Where-Object { $_.event -eq "command_started" }).Count
        $summary.command_completed_count = @($traceRows | Where-Object { $_.event -eq "command_completed" }).Count
        $summary.command_incomplete_count = $activeCommands.Count
        $summary.max_command_overlap = $maxOverlap
        $summary.database_contention_count = @(
            $traceRows | Where-Object { $_.event -in @("database_locked", "database_busy") }
        ).Count
        $summary.database_contention_internal_count = @(
            $traceRows | Where-Object {
                $_.event -in @("database_locked", "database_busy") -and
                $_.details.contention.classification -eq "internal_candidates"
            }
        ).Count
        $summary.database_contention_external_or_unknown_count = @(
            $traceRows | Where-Object {
                $_.event -in @("database_locked", "database_busy") -and
                $_.details.contention.classification -eq "external_or_unknown"
            }
        ).Count
        $panelRows = @($traceRows | Where-Object { $_.event -eq "panel_switch_rendered" })
        $summary.panel_transition_count = $panelRows.Count
        $summary.slow_panel_transitions = @(
            $panelRows |
                Where-Object { [int]$_.details.elapsed_ms -ge 250 } |
                Sort-Object { [int]$_.details.elapsed_ms } -Descending |
                Select-Object -First 10 |
                ForEach-Object {
                    [pscustomobject]@{
                        page = $_.details.page
                        transition_id = $_.details.transition_id
                        elapsed_ms = $_.details.elapsed_ms
                        superseded = $_.details.superseded
                        ts_ms = $_.ts_ms
                    }
                }
        )
        $summary.cleanup_stage_commands = @(
            $traceRows |
                Where-Object {
                    $_.event -eq "command_completed" -and
                    $_.details.cmd -match '^media_cleanup_'
                } |
                ForEach-Object {
                    [pscustomobject]@{
                        cmd = $_.details.cmd
                        elapsed_ms = $_.details.elapsed_ms
                        ts_ms = $_.ts_ms
                    }
                } |
                Select-Object -Last 20
        )
        $summary.freeze_or_skew_count = @($traceRows | Where-Object { $_.event -match 'freeze_detected|freeze_recovered|event_loop_skew' }).Count
        $summary.tools_command_count = @($traceRows | Where-Object { $_.details.cmd -match '^tools_' }).Count
        $incidentRows = @($traceRows | Where-Object {
            -not [string]::IsNullOrWhiteSpace($CorrelationIncidentId) -and
            [string]$_.incident_id -eq $CorrelationIncidentId
        })
        $summary.incident_ids = @($incidentRows | Select-Object -ExpandProperty incident_id -Unique)
        $summary.incident_event_count = $incidentRows.Count
        $summary.correlation_matched = $incidentRows.Count -gt 0
        $longTasks = @($traceRows | Where-Object { $_.event -eq 'frontend_long_task' })
        $summary.frontend_long_task_count = $longTasks.Count
        if ($longTasks.Count -gt 0) {
            $summary.frontend_long_task_max_ms = [int](
                $longTasks |
                    ForEach-Object { [int]$_.details.duration_ms } |
                    Measure-Object -Maximum |
                    Select-Object -ExpandProperty Maximum
            )
        }
    } catch {
        $summary.error = $_.Exception.Message
    }
    return $summary
}

function Get-HostPressureSnapshot {
    $snapshot = [ordered]@{
        process_count = 0
        total_working_set_bytes = [int64]0
        top_cpu_processes = @()
        top_memory_processes = @()
        error = $null
    }
    try {
        $processes = @(Get-Process -ErrorAction SilentlyContinue)
        $snapshot.process_count = $processes.Count
        $snapshot.total_working_set_bytes = [int64](($processes | Measure-Object WorkingSet64 -Sum).Sum)
        $snapshot.top_cpu_processes = @(
            $processes |
                Sort-Object CPU -Descending |
                Select-Object -First 8 |
                ForEach-Object {
                    [pscustomobject]@{
                        name = $_.ProcessName
                        pid = $_.Id
                        cpu_seconds = [double]$_.CPU
                        working_set_bytes = [int64]$_.WorkingSet64
                    }
                }
        )
        $snapshot.top_memory_processes = @(
            $processes |
                Sort-Object WorkingSet64 -Descending |
                Select-Object -First 8 |
                ForEach-Object {
                    [pscustomobject]@{
                        name = $_.ProcessName
                        pid = $_.Id
                        cpu_seconds = [double]$_.CPU
                        working_set_bytes = [int64]$_.WorkingSet64
                    }
                }
        )
    } catch {
        $snapshot.error = $_.Exception.Message
    }
    return $snapshot
}

function New-Sample(
    [string]$AppDir,
    [string]$ProcessName,
    [object]$PythonProbe,
    [object]$VoicePackInstallProbe,
    [bool]$SkipPathProbe,
    [bool]$HeavyProbe,
    [int]$SampleIndex,
    [int64]$ScheduledAtMs,
    [string]$CorrelationIncidentId
) {
    $sampleSw = [Diagnostics.Stopwatch]::StartNew()
    $probeDurations = [ordered]@{}

    $probeSw = [Diagnostics.Stopwatch]::StartNew()
    $bridge = Read-BridgeInfo -AppDir $AppDir
    $probeSw.Stop()
    $probeDurations.bridge_discovery_ms = [int]$probeSw.ElapsedMilliseconds

    $probeSw.Restart()
    $process = Find-AppProcess -Name $ProcessName -BridgeInfo $bridge
    $tree = if ($HeavyProbe) {
        Get-ProcessTreeSnapshot -RootProcess $process
    } else {
        Get-LightweightProcessSnapshot -RootProcess $process
    }
    $probeSw.Stop()
    $probeDurations.process_tree_ms = [int]$probeSw.ElapsedMilliseconds

    $probeSw.Restart()
    $bridgeProbe = Invoke-BridgeProbe -BridgeInfo $bridge
    $probeSw.Stop()
    $probeDurations.bridge_probe_ms = [int]$probeSw.ElapsedMilliseconds

    $probeSw.Restart()
    $trace = Get-TraceSummary -AppDir $AppDir -CurrentProcessPid $tree.root.pid -ProcessStartedAtMs $bridge.started_at_ms -CorrelationIncidentId $CorrelationIncidentId
    $probeSw.Stop()
    $probeDurations.trace_probe_ms = [int]$probeSw.ElapsedMilliseconds

    $liveSchemaMigration = $null -ne $tree.root -and [bool]$trace.startup_schema_running
    $probeSw.Restart()
    $dbProbe = if ($HeavyProbe -and $liveSchemaMigration) {
        [ordered]@{
            skipped = $true
            ok = $false
            timed_out = $false
            roots = @()
            error = "suppressed because startup schema migration is running"
        }
    } elseif ($HeavyProbe) {
        Invoke-DbProbe -AppDir $AppDir
    } else {
        [ordered]@{
            skipped = $true
            ok = $false
            timed_out = $false
            roots = @()
            error = "skipped on lightweight sample"
        }
    }
    $probeSw.Stop()
    $probeDurations.db_probe_ms = [int]$probeSw.ElapsedMilliseconds

    $pathProbe = @()
    $probeSw.Restart()
    if ($HeavyProbe -and -not $SkipPathProbe -and $dbProbe.roots -and $dbProbe.roots.Count -gt 0) {
        $pathProbe = @(Invoke-PathProbe -Roots $dbProbe.roots)
    }
    $probeSw.Stop()
    $probeDurations.path_probe_ms = [int]$probeSw.ElapsedMilliseconds

    $probeSw.Restart()
    $hostPressure = if ($HeavyProbe) {
        Get-HostPressureSnapshot
    } else {
        [ordered]@{ skipped = $true }
    }
    $probeSw.Stop()
    $probeDurations.host_pressure_ms = [int]$probeSw.ElapsedMilliseconds

    $sampleSw.Stop()
    $capturedAtMs = Now-Ms
    return [ordered]@{
        ts_ms = $capturedAtMs
        incident_id = $CorrelationIncidentId
        sample_index = $SampleIndex
        scheduled_at_ms = $ScheduledAtMs
        schedule_lag_ms = [Math]::Max(0, $capturedAtMs - $ScheduledAtMs)
        sample_elapsed_ms = [int]$sampleSw.ElapsedMilliseconds
        heavy_probe = $HeavyProbe
        probe_durations = $probeDurations
        process = $tree
        host_pressure = $hostPressure
        bridge = [ordered]@{
            file = $bridge
            probe = $bridgeProbe
        }
        db = $dbProbe
        path_probe = $pathProbe
        python_environment = $PythonProbe
        voice_pack_install_state = $VoicePackInstallProbe
        trace = $trace
    }
}

function Write-Summary([string]$RunDir, [object[]]$Samples, [hashtable]$Metadata) {
    $summaryJson = Join-Path $RunDir "summary.json"
    $summaryMd = Join-Path $RunDir "summary.md"
    $notResponding = @($Samples | Where-Object { $_.process.root -and $_.process.root.responding -eq $false }).Count
    $bridgeFailures = @($Samples | Where-Object { -not $_.bridge.probe.health_ok }).Count
    $heavySamples = @($Samples | Where-Object { $_.process.heavy_descendant_count -gt 0 }).Count
    $dbTimeouts = @($Samples | Where-Object { $_.db.timed_out }).Count
    $dbSchemaSuppressed = @(
        $Samples | Where-Object { $_.db.error -eq "suppressed because startup schema migration is running" }
    ).Count
    $pathTimeouts = 0
    foreach ($sample in $Samples) {
        $pathTimeouts += @($sample.path_probe | Where-Object { $_.timed_out }).Count
    }
    $sampleElapsedValues = @($Samples | ForEach-Object { [double]$_.sample_elapsed_ms })
    $sampleElapsedAverage = if ($sampleElapsedValues.Count -gt 0) {
        [Math]::Round(($sampleElapsedValues | Measure-Object -Average).Average, 1)
    } else {
        0
    }
    $sampleElapsedMax = if ($sampleElapsedValues.Count -gt 0) {
        [int](($sampleElapsedValues | Measure-Object -Maximum).Maximum)
    } else {
        0
    }
    $scheduleLagValues = @($Samples | ForEach-Object { [double]$_.schedule_lag_ms })
    $scheduleLagMax = if ($scheduleLagValues.Count -gt 0) {
        [int](($scheduleLagValues | Measure-Object -Maximum).Maximum)
    } else {
        0
    }
    $finishedAtMs = Now-Ms
    $actualMonitorElapsedMs = if ($Metadata.monitor_started_at_ms) {
        [int64]($finishedAtMs - [int64]$Metadata.monitor_started_at_ms)
    } else {
        $null
    }
    $actualSampleWindowElapsedMs = if ($Metadata.sample_window_started_at_ms) {
        [int64]($finishedAtMs - [int64]$Metadata.sample_window_started_at_ms)
    } else {
        $null
    }

    $latestTrace = if ($Samples.Count -gt 0) { $Samples[-1].trace } else { $null }
    $terminalProcessRoot = if ($Samples.Count -gt 0) { $Samples[-1].process.root } else { $null }
    $latestObservedProcessSample = $Samples |
        Where-Object { $null -ne $_.process.root } |
        Select-Object -Last 1
    $latestLiveBridgeSample = $Samples |
        Where-Object { $_.bridge.probe.health_ok -and $null -ne $_.bridge.probe.state } |
        Select-Object -Last 1
    $latestProcessRoot = if ($latestObservedProcessSample) { $latestObservedProcessSample.process.root } else { $null }
    $latestBridgeState = if ($latestLiveBridgeSample) { $latestLiveBridgeSample.bridge.probe.state } else { $null }
    $observedProcessPids = @(
        $Samples |
            Where-Object { $null -ne $_.process.root -and $null -ne $_.process.root.pid } |
            ForEach-Object { [int]$_.process.root.pid } |
            Sort-Object -Unique
    )
    $observedBridgePids = @(
        $Samples |
            Where-Object { $null -ne $_.bridge.file.pid } |
            ForEach-Object { [int]$_.bridge.file.pid } |
            Sort-Object -Unique
    )
    $launchTransitions = [Collections.Generic.List[object]]::new()
    $exitTransitions = [Collections.Generic.List[object]]::new()
    $previousPid = $null
    foreach ($sample in $Samples) {
        $currentPid = if ($sample.process.root -and $null -ne $sample.process.root.pid) {
            [int]$sample.process.root.pid
        } else {
            $null
        }
        if ($null -eq $previousPid -and $null -ne $currentPid) {
            $launchTransitions.Add([pscustomobject]@{
                pid = $currentPid
                sample_index = [int]$sample.sample_index
                ts_ms = [int64]$sample.ts_ms
            })
        } elseif ($null -ne $previousPid -and ($null -eq $currentPid -or $currentPid -ne $previousPid)) {
            $exitTransitions.Add([pscustomobject]@{
                pid = [int]$previousPid
                observed_absent_at_sample = [int]$sample.sample_index
                observed_absent_at_ms = [int64]$sample.ts_ms
                replacement_pid = $currentPid
            })
        }
        $previousPid = $currentPid
    }
    $processLifecycle = [ordered]@{
        observed_process_pids = $observedProcessPids
        observed_bridge_pids = $observedBridgePids
        process_present_sample_count = @($Samples | Where-Object { $null -ne $_.process.root }).Count
        stale_bridge_sample_count = @($Samples | Where-Object { $_.bridge.file.stale }).Count
        launch_transitions = @($launchTransitions)
        exit_transitions = @($exitTransitions)
        terminal_process_pid = if ($terminalProcessRoot) { $terminalProcessRoot.pid } else { $null }
        terminal_bridge_pid = if ($Samples.Count -gt 0) { $Samples[-1].bridge.file.pid } else { $null }
        terminal_bridge_pid_alive = if ($Samples.Count -gt 0) { $Samples[-1].bridge.file.pid_alive } else { $false }
    }
    $repoDesktopVersion = if ($Metadata.repo_desktop_version) { [string]$Metadata.repo_desktop_version } else { $null }
    $liveAppVersion = if ($latestBridgeState -and $latestBridgeState.app_version) {
        [string]$latestBridgeState.app_version
    } elseif ($latestTrace -and -not $latestTrace.report_stale -and $latestTrace.app_version) {
        [string]$latestTrace.app_version
    } else {
        $null
    }
    $executableProductVersion = if ($latestProcessRoot -and $latestProcessRoot.executable_product_version) { [string]$latestProcessRoot.executable_product_version } else { $null }
    $appVersionMismatch = (
        -not [string]::IsNullOrWhiteSpace($repoDesktopVersion) -and
        (
            (-not [string]::IsNullOrWhiteSpace($liveAppVersion) -and $repoDesktopVersion -ne $liveAppVersion) -or
            (-not [string]::IsNullOrWhiteSpace($executableProductVersion) -and $repoDesktopVersion -ne $executableProductVersion)
        )
    )
    $summary = [ordered]@{
        output_dir = $RunDir
        incident_id = $Metadata.incident_id
        started_at = $Metadata.started_at
        finished_at = (Get-Date).ToString("o")
        sample_count = $Samples.Count
        app_data_dir = $Metadata.app_data_dir
        repo_desktop_version = $repoDesktopVersion
        live_app_version = $liveAppVersion
        executable_product_version = $executableProductVersion
        app_version_mismatch = [bool]$appVersionMismatch
        requested_duration_ms = [int64]$Metadata.duration_seconds * 1000
        actual_monitor_elapsed_ms = $actualMonitorElapsedMs
        actual_sample_window_elapsed_ms = $actualSampleWindowElapsedMs
        bootstrap_elapsed_ms = $Metadata.bootstrap_elapsed_ms
        skipped_intervals = [int]$Metadata.skipped_intervals
        sample_elapsed_average_ms = $sampleElapsedAverage
        sample_elapsed_max_ms = $sampleElapsedMax
        schedule_lag_max_ms = $scheduleLagMax
        not_responding_samples = $notResponding
        bridge_failure_samples = $bridgeFailures
        heavy_child_process_samples = $heavySamples
        db_timeout_samples = $dbTimeouts
        db_probe_suppressed_schema_samples = $dbSchemaSuppressed
        path_timeout_count = $pathTimeouts
        process_lifecycle = $processLifecycle
        wpr_capability = $Metadata.wpr_capability
        latest_trace = $latestTrace
        python_environment = if ($Samples.Count -gt 0) { $Samples[0].python_environment } else { $null }
        voice_pack_install_state = if ($Samples.Count -gt 0) { $Samples[0].voice_pack_install_state } else { $null }
    }
    Write-Utf8NoBomFile -Path $summaryJson -Content ((Convert-ToJsonLine $summary 12) + "`n")

    $md = New-Object System.Text.StringBuilder
    $null = $md.AppendLine("# VoxVulgi External Watch Summary")
    $null = $md.AppendLine()
    $null = $md.AppendLine("- Output dir: $RunDir")
    $null = $md.AppendLine("- Incident ID: $($summary.incident_id)")
    $null = $md.AppendLine("- Samples: $($summary.sample_count)")
    $null = $md.AppendLine("- Requested sample window: $($summary.requested_duration_ms) ms")
    $null = $md.AppendLine("- Actual sample window: $($summary.actual_sample_window_elapsed_ms) ms")
    $null = $md.AppendLine("- Full monitor elapsed: $($summary.actual_monitor_elapsed_ms) ms")
    $null = $md.AppendLine("- One-time bootstrap: $($summary.bootstrap_elapsed_ms) ms")
    $null = $md.AppendLine("- Skipped intervals: $($summary.skipped_intervals)")
    $null = $md.AppendLine("- Sample elapsed average/max: $($summary.sample_elapsed_average_ms) / $($summary.sample_elapsed_max_ms) ms")
    $null = $md.AppendLine("- Maximum schedule lag: $($summary.schedule_lag_max_ms) ms")
    $null = $md.AppendLine("- App data: $($summary.app_data_dir)")
    $null = $md.AppendLine("- Repo desktop version: $($summary.repo_desktop_version)")
    $null = $md.AppendLine("- Live app version: $($summary.live_app_version)")
    $null = $md.AppendLine("- Executable product version: $($summary.executable_product_version)")
    $null = $md.AppendLine("- Not-responding samples: $notResponding")
    $null = $md.AppendLine("- Bridge failure samples: $bridgeFailures")
    $null = $md.AppendLine("- Heavy child process samples: $heavySamples")
    $null = $md.AppendLine("- DB timeout samples: $dbTimeouts")
    $null = $md.AppendLine("- DB probes suppressed during schema migration: $dbSchemaSuppressed")
    $null = $md.AppendLine("- Path timeout count: $pathTimeouts")
    $null = $md.AppendLine("- Observed app PIDs: $(@($summary.process_lifecycle.observed_process_pids) -join ', ')")
    $null = $md.AppendLine("- Observed bridge PIDs: $(@($summary.process_lifecycle.observed_bridge_pids) -join ', ')")
    $null = $md.AppendLine("- Process launch/exit transitions: $(@($summary.process_lifecycle.launch_transitions).Count) / $(@($summary.process_lifecycle.exit_transitions).Count)")
    $null = $md.AppendLine("- Stale bridge samples: $($summary.process_lifecycle.stale_bridge_sample_count)")
    $null = $md.AppendLine("- WPR/WebView2 capability ready: $($summary.wpr_capability.available) ($($summary.wpr_capability.reason))")
    if ($summary.app_version_mismatch) {
        $null = $md.AppendLine("- App version mismatch: live app/executable version differs from the repo under test; rebuild or reinstall before treating UI evidence as current.")
    }
    if ($latestTrace -and $latestTrace.report_stale) {
        $null = $md.AppendLine("- Stale freeze report: report pid $($latestTrace.report_pid) has no matching live app pid (current=$($latestTrace.current_process_pid))")
    }
    if ($summary.python_environment -and $summary.python_environment.packages) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Python Environment")
        foreach ($name in @("huggingface-hub", "transformers", "kokoro", "numpy", "pandas", "torch", "openvoice", "MyShell-OpenVoice", "openvoice-cli", "cosyvoice")) {
            $value = Format-ProbedPackageValue -Value $summary.python_environment.packages.$name
            $null = $md.AppendLine("- ${name}: $value")
        }
        if ($summary.python_environment.module_specs) {
            foreach ($name in @("kokoro", "openvoice.api", "cosyvoice")) {
                $found = Get-ProbedModuleFound -PythonProbe $summary.python_environment -Name $name
                $null = $md.AppendLine("- module ${name}: found=$found")
            }
        }
        if ($summary.python_environment.transformer_requirements) {
            $null = $md.AppendLine("- transformers requirement(s): $($summary.python_environment.transformer_requirements -join '; ')")
        }
    }
    if ($summary.voice_pack_install_state) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Voice Pack Install State")
        foreach ($packName in @("tts_neural_local_v1", "tts_voice_preserving_local_v1")) {
            $pack = $summary.voice_pack_install_state.$packName
            if ($null -eq $pack) {
                continue
            }
            $expected = if ($pack.expected_lockfile_sha) { ([string]$pack.expected_lockfile_sha).Substring(0, [Math]::Min(12, ([string]$pack.expected_lockfile_sha).Length)) } else { "-" }
            $bundled = if ($pack.bundled_lockfile_sha) { ([string]$pack.bundled_lockfile_sha).Substring(0, [Math]::Min(12, ([string]$pack.bundled_lockfile_sha).Length)) } else { "-" }
            $installed = if ($pack.installed_lockfile_sha) { ([string]$pack.installed_lockfile_sha).Substring(0, [Math]::Min(12, ([string]$pack.installed_lockfile_sha).Length)) } else { "-" }
            $null = $md.AppendLine("- ${packName}: satisfied=$($pack.satisfied); runtime_ready=$($pack.runtime_ready); receipt_stale=$($pack.install_receipt_stale); lockfile=$($pack.lockfile_satisfied); bundled=$($pack.bundled_lockfile_satisfied); stale_rendered=$($pack.rendered_requirements_stale); versions=$($pack.package_versions_satisfied); bundled_versions=$($pack.bundled_package_versions_satisfied); runtime=$($pack.runtime_modules_satisfied); outcome=$($pack.last_outcome); expected=$expected; bundled_sha=$bundled; installed=$installed")
            foreach ($mismatch in @($pack.version_mismatches)) {
                if ($pack.rendered_requirements_stale) {
                    $null = $md.AppendLine("  - stale rendered requirement mismatch $($mismatch.package): old app-data requirements expected $($mismatch.required), installed $($mismatch.installed)")
                } else {
                    $null = $md.AppendLine("  - rendered requirement mismatch $($mismatch.package): required $($mismatch.required), installed $($mismatch.installed)")
                }
            }
            foreach ($mismatch in @($pack.bundled_version_mismatches)) {
                $null = $md.AppendLine("  - current bundled lockfile mismatch $($mismatch.package): required $($mismatch.required), installed $($mismatch.installed)")
            }
            foreach ($mismatch in @($pack.runtime_module_mismatches)) {
                $null = $md.AppendLine("  - missing runtime module $($mismatch.module)")
            }
        }
    }
    if ($latestTrace -and $latestTrace.top_slow_commands) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Top Slow Commands From Latest App Freeze Report")
        foreach ($row in @($latestTrace.top_slow_commands | Select-Object -First 8)) {
            $null = $md.AppendLine("- $($row.cmd): $($row.elapsed_ms) ms")
        }
    }
    if ($latestTrace) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Startup Lifecycle")
        $null = $md.AppendLine("- Startup phase events: $($latestTrace.startup_phase_event_count)")
        $null = $md.AppendLine("- Startup phase errors: $($latestTrace.startup_phase_error_count)")
        $null = $md.AppendLine("- Startup database lock errors: $($latestTrace.startup_database_lock_error_count)")
        $null = $md.AppendLine("- Hydration progress events: $($latestTrace.startup_hydration_event_count)")
        if ($latestTrace.startup_hydration_latest) {
            $null = $md.AppendLine("- Latest hydration revision/phase/state: $($latestTrace.startup_hydration_latest.revision) / $($latestTrace.startup_hydration_latest.phase_id) / $($latestTrace.startup_hydration_latest.state)")
        }
        $incompletePhaseText = @(
            $latestTrace.startup_incomplete_phases |
                ForEach-Object { "$($_.phase_id)=$($_.state)" }
        ) -join ", "
        $null = $md.AppendLine("- Incomplete startup phases: $incompletePhaseText")
        foreach ($row in @($latestTrace.startup_phase_errors)) {
            $null = $md.AppendLine("- Startup error $($row.phase_id): $($row.error)")
        }
        foreach ($row in @($summary.process_lifecycle.exit_transitions)) {
            $null = $md.AppendLine("- Process exit observed: pid=$($row.pid), absent_at_sample=$($row.observed_absent_at_sample), replacement_pid=$($row.replacement_pid)")
        }
    }
    if ($latestTrace) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Heartbeat Delivery")
        $null = $md.AppendLine("- Source acknowledgements total/main/worker: $($latestTrace.heartbeat_ack_count) / $($latestTrace.heartbeat_main_ack_count) / $($latestTrace.heartbeat_worker_ack_count)")
        $null = $md.AppendLine("- Late/duplicate/overflow: $($latestTrace.heartbeat_late_count) / $($latestTrace.heartbeat_duplicate_count) / $($latestTrace.heartbeat_queue_overflow_count)")
        $null = $md.AppendLine("- Max emitted-to-native-receive / queue-dwell / persisted-to-source-ack: $($latestTrace.heartbeat_emit_to_receive_max_ms) / $($latestTrace.heartbeat_queue_dwell_max_ms) / $($latestTrace.heartbeat_persist_to_source_ack_max_ms) ms")
    }
    if ($latestTrace) {
        $null = $md.AppendLine()
        $null = $md.AppendLine("## Contention and Navigation")
        $null = $md.AppendLine("- Maximum overlapping commands: $($latestTrace.max_command_overlap)")
        $null = $md.AppendLine("- Commands started/completed/incomplete: $($latestTrace.command_started_count) / $($latestTrace.command_completed_count) / $($latestTrace.command_incomplete_count)")
        $null = $md.AppendLine("- Database busy/locked events: $($latestTrace.database_contention_count)")
        $null = $md.AppendLine("- Classified internal / external-or-unknown: $($latestTrace.database_contention_internal_count) / $($latestTrace.database_contention_external_or_unknown_count)")
        $null = $md.AppendLine("- Panel transitions measured: $($latestTrace.panel_transition_count)")
        $null = $md.AppendLine("- Correlated incident events: $($latestTrace.incident_event_count) across $(@($latestTrace.incident_ids).Count) incident ID(s)")
        $null = $md.AppendLine("- Frontend long tasks: $($latestTrace.frontend_long_task_count); max $($latestTrace.frontend_long_task_max_ms) ms")
        foreach ($row in @($latestTrace.slow_panel_transitions)) {
            $null = $md.AppendLine("- Slow panel $($row.page): $($row.elapsed_ms) ms (transition $($row.transition_id), superseded=$($row.superseded))")
        }
        foreach ($row in @($latestTrace.cleanup_stage_commands)) {
            $null = $md.AppendLine("- Cleanup stage $($row.cmd): $($row.elapsed_ms) ms")
        }
    }
    Write-Utf8NoBomFile -Path $summaryMd -Content $md.ToString()
    return $summary
}

if ($DurationSeconds -lt 1) {
    throw "-DurationSeconds must be >= 1"
}
if ($IntervalSeconds -lt 1) {
    throw "-IntervalSeconds must be >= 1"
}
if ($TargetProcessId -lt 0 -or (($TargetProcessId -gt 0) -ne ($TargetStartedAtMs -gt 0)) -or (($TargetProcessId -gt 0) -ne (-not [string]::IsNullOrWhiteSpace($TargetExecutablePath)))) {
    throw 'Bind TargetProcessId, TargetStartedAtMs and TargetExecutablePath together, or omit all three'
}

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$appDir = Get-AppDataDir -Override $AppDataDir
if ([string]::IsNullOrWhiteSpace($OutputRoot)) {
    $OutputRoot = Join-Path $appDir "diagnostics\external_watch"
}
$OutputRoot = [System.IO.Path]::GetFullPath($OutputRoot)
New-Item -ItemType Directory -Force -Path $OutputRoot | Out-Null

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$runDir = Join-Path $OutputRoot ("watch_{0}" -f $stamp)
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

$incidentSource = "operator"
if ([string]::IsNullOrWhiteSpace($IncidentId)) {
    $IncidentId = Get-ActiveAppIncidentId -AppDir $appDir
    $incidentSource = "active_app_capture"
}
if ([string]::IsNullOrWhiteSpace($IncidentId)) {
    $IncidentId = "watch-" + [guid]::NewGuid().ToString("N")
    $incidentSource = "watch_only_unmatched"
}
$wprCapability = Get-WprCapability -ProfilePath $WprProfilePath -RunDir $runDir

$monitorStartedAtMs = Now-Ms
$metadata = @{
    repo_root = $repoRoot
    repo_desktop_version = Get-RepoDesktopVersion -RepoRoot $repoRoot
    app_data_dir = $appDir
    output_root = $OutputRoot
    run_dir = $runDir
    incident_id = $IncidentId
    incident_source = $incidentSource
    started_at = (Get-Date).ToString("o")
    duration_seconds = $DurationSeconds
    interval_seconds = $IntervalSeconds
    process_name = $ProcessName
    target_binding = @{ pid = $TargetProcessId; started_at_ms = $TargetStartedAtMs; executable_path = $TargetExecutablePath }
    self_test = [bool]$SelfTest
    no_path_probe = [bool]$NoPathProbe
    include_tooling_probe = [bool]$IncludeToolingProbe
    monitor_pid = $PID
    powershell_version = $PSVersionTable.PSVersion.ToString()
    monitor_started_at_ms = $monitorStartedAtMs
    sample_window_started_at_ms = $null
    bootstrap_elapsed_ms = $null
    skipped_intervals = 0
    wpr_capability = $wprCapability
}
Write-Utf8NoBomFile -Path (Join-Path $runDir "metadata.json") -Content ((Convert-ToJsonLine $metadata 8) + "`n")

if (-not $Quiet) {
    Write-Host "VoxVulgi external watch writing to: $runDir"
    Write-Host "Duration: ${DurationSeconds}s; interval: ${IntervalSeconds}s"
}

$samplesPath = Join-Path $runDir "samples.jsonl"
if ($IncludeToolingProbe) {
    $pythonProbe = Get-PythonEnvironmentProbe -AppDir $appDir
    $voicePackInstallProbe = Get-VoicePackInstallProbe -AppDir $appDir -RepoRoot $repoRoot -PythonProbe $pythonProbe
} else {
    $pythonProbe = [ordered]@{
        skipped = $true
        reason = "Use -IncludeToolingProbe when Python/package diagnostics are relevant."
    }
    $voicePackInstallProbe = [ordered]@{
        skipped = $true
        reason = "Tooling probe not requested."
    }
}
$sampleWindowStartedAt = Get-Date
$metadata.sample_window_started_at_ms = Now-Ms
$metadata.bootstrap_elapsed_ms = [int64]($metadata.sample_window_started_at_ms - $monitorStartedAtMs)
Write-Utf8NoBomFile -Path (Join-Path $runDir "metadata.json") -Content ((Convert-ToJsonLine $metadata 8) + "`n")
$samples = New-Object System.Collections.Generic.List[object]
$deadline = $sampleWindowStartedAt.AddSeconds($DurationSeconds)
$nextDue = $sampleWindowStartedAt
$sampleIndex = 0
$heavyProbeEverySamples = [Math]::Max(1, [int][Math]::Ceiling(30.0 / $IntervalSeconds))

do {
    $now = Get-Date
    if ($now -lt $nextDue) {
        $waitMs = [int][Math]::Max(1, ($nextDue - $now).TotalMilliseconds)
        Start-Sleep -Milliseconds $waitMs
    }
    $sampleIndex += 1
    # Capture may be armed or triggered after vvwatch starts. Re-read the app-owned state on
    # every sample and replace only the watcher-generated unmatched ID; an explicit -IncidentId
    # remains authoritative.
    [void](Adopt-ActiveAppIncident -AppDir $appDir -Metadata $metadata -RunDir $runDir -CurrentIncidentId ([ref]$IncidentId) -CurrentIncidentSource ([ref]$incidentSource))
    $heavyProbe = ($sampleIndex -eq 1) -or ((($sampleIndex - 1) % $heavyProbeEverySamples) -eq 0)
    $scheduledAtMs = [int64][DateTimeOffset]::new($nextDue).ToUnixTimeMilliseconds()
    $sample = New-Sample -AppDir $appDir -ProcessName $ProcessName -PythonProbe $pythonProbe -VoicePackInstallProbe $voicePackInstallProbe -SkipPathProbe ([bool]$NoPathProbe) -HeavyProbe $heavyProbe -SampleIndex $sampleIndex -ScheduledAtMs $scheduledAtMs -CorrelationIncidentId $IncidentId
    # New-Sample performs bounded external probes and can consume the remainder of the watch
    # window. Re-read the app-owned incident immediately afterwards so the terminal sample and
    # summary still inherit an incident armed while those probes were running.
    if (Adopt-ActiveAppIncident -AppDir $appDir -Metadata $metadata -RunDir $runDir -CurrentIncidentId ([ref]$IncidentId) -CurrentIncidentSource ([ref]$incidentSource)) {
        Update-SampleIncidentCorrelation -Sample $sample -AppDir $appDir -IncidentId $IncidentId
    }
    $samples.Add($sample)
    Append-Utf8NoBomLine -Path $samplesPath -Content (Convert-ToJsonLine $sample 14)
    if (-not $Quiet) {
        $root = $sample.process.root
        $page = $sample.bridge.probe.state.current_page
        $heavy = $sample.process.heavy_descendant_count
        $responding = if ($root) { $root.responding } else { $false }
        $startupErrors = [int]$sample.trace.startup_phase_error_count
        $startupIncomplete = @($sample.trace.startup_incomplete_phases | ForEach-Object { "$($_.phase_id)=$($_.state)" }) -join ","
        Write-Host ("sample {0}: responding={1} page={2} bridge={3} heavy_children={4} startup_errors={5} startup_incomplete={6}" -f $samples.Count, $responding, $page, $sample.bridge.probe.health_ok, $heavy, $startupErrors, $startupIncomplete)
        if ($samples.Count -gt 1) {
            $previousRoot = $samples[$samples.Count - 2].process.root
            if ($previousRoot -and (-not $root -or [int]$root.pid -ne [int]$previousRoot.pid)) {
                Write-Warning ("process exit observed: pid={0} absent_at_sample={1} replacement_pid={2}" -f $previousRoot.pid, $sample.sample_index, $(if ($root) { $root.pid } else { $null }))
            }
        }
    }
    $nextDue = $nextDue.AddSeconds($IntervalSeconds)
    $now = Get-Date
    while ($nextDue -le $now -and $nextDue -lt $deadline) {
        $metadata.skipped_intervals = [int]$metadata.skipped_intervals + 1
        $nextDue = $nextDue.AddSeconds($IntervalSeconds)
    }
    if ($now -ge $deadline) {
        if (Adopt-ActiveAppIncident -AppDir $appDir -Metadata $metadata -RunDir $runDir -CurrentIncidentId ([ref]$IncidentId) -CurrentIncidentSource ([ref]$incidentSource)) {
            Update-SampleIncidentCorrelation -Sample $sample -AppDir $appDir -IncidentId $IncidentId
            Write-SampleSnapshot -Path $samplesPath -Samples @($samples.ToArray())
        }
        break
    }
    if ($nextDue -ge $deadline) {
        $remainingMs = [int][Math]::Max(1, ($deadline - $now).TotalMilliseconds)
        Start-Sleep -Milliseconds $remainingMs
        if (Adopt-ActiveAppIncident -AppDir $appDir -Metadata $metadata -RunDir $runDir -CurrentIncidentId ([ref]$IncidentId) -CurrentIncidentSource ([ref]$incidentSource)) {
            Update-SampleIncidentCorrelation -Sample $sample -AppDir $appDir -IncidentId $IncidentId
            Write-SampleSnapshot -Path $samplesPath -Samples @($samples.ToArray())
        }
        break
    }
} while ($true)

# One final bounded state read closes the race between the last terminal check and summary write.
if (Adopt-ActiveAppIncident -AppDir $appDir -Metadata $metadata -RunDir $runDir -CurrentIncidentId ([ref]$IncidentId) -CurrentIncidentSource ([ref]$incidentSource)) {
    if ($samples.Count -gt 0) {
        Update-SampleIncidentCorrelation -Sample $samples[$samples.Count - 1] -AppDir $appDir -IncidentId $IncidentId
        Write-SampleSnapshot -Path $samplesPath -Samples @($samples.ToArray())
    }
}
Write-Utf8NoBomFile -Path (Join-Path $runDir "metadata.json") -Content ((Convert-ToJsonLine $metadata 8) + "`n")
$summary = Write-Summary -RunDir $runDir -Samples @($samples.ToArray()) -Metadata $metadata
if (-not $Quiet) {
    Write-Host "Summary: $(Join-Path $runDir 'summary.md')"
}

if ($SelfTest) { Test-SharedRedactionVectors }
if ($SelfTest -and $summary.sample_count -lt 1) {
    throw "self-test produced no samples"
}

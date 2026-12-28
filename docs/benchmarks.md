# Measuring an idle Windows session

One local development build, **not** the published 0.1.1 binary. Windows 11 x64 (build 26200), Windows PowerShell 5.1, Rust 1.98.1, `x86_64-pc-windows-msvc`, release profile and the repository’s static CRT configuration. The machine was on AC power. This measures a normal timed background worker with no display, PID or AC-only option.

| Metric | Observed |
|---|---:|
| Executable | 423,424 bytes |
| Worker private memory, min–max | 1,155,072–1,245,184 bytes |
| Samples | 12, about five seconds apart |
| Observation window after two seconds of warm-up | 60,246 ms |
| Change in reported worker CPU time | 0 ms |

Private memory is not total working set. A zero delta means no CPU time was recorded at the counter’s resolution, not that the worker can never use CPU. This is one run, not a guarantee. `--ac-only` wakes to check the power source; do not extrapolate these results to that mode. Neither the sampling process nor short-lived CLI invocations are included.

## Reproduce

From the repository root, run `cargo build --release --locked`, then use a fresh PowerShell session. The following is the measurement script. It uses an isolated instance, takes a temporary power request and releases it in `finally`. It does not edit the power plan. Record the source revision and system configuration when comparing runs.

```powershell
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path 'target/release/antidorm.exe').Path
$id = 'bench-' + [guid]::NewGuid().ToString('N')
$oldDir = $env:ANTIDORM_STATE_DIR
$oldInstance = $env:ANTIDORM_INSTANCE
$env:ANTIDORM_STATE_DIR = Join-Path $env:TEMP $id
$env:ANTIDORM_INSTANCE = $id
try {
    & $exe 3m -q
    if ($LASTEXITCODE -ne 0) { throw 'start failed' }
    $file = Join-Path $env:ANTIDORM_STATE_DIR 'session.txt'
    $worker = [int](Get-Content $file | ConvertFrom-StringData).pid
    $p = Get-Process -Id $worker
    if ($p.Path -ne $exe) { throw 'unexpected worker' }
    Start-Sleep -Seconds 2
    $p.Refresh()
    $cpu = $p.TotalProcessorTime
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $bytes = foreach ($i in 1..12) {
        Start-Sleep -Seconds 5
        $p.Refresh()
        if ($p.HasExited) { throw 'worker exited' }
        $p.PrivateMemorySize64
    }
    $watch.Stop()
    [pscustomobject]@{
        FileBytes = (Get-Item $exe).Length
        Samples = $bytes.Count
        MinPrivateBytes = ($bytes | Measure-Object -Minimum).Minimum
        MaxPrivateBytes = ($bytes | Measure-Object -Maximum).Maximum
        ElapsedMs = $watch.ElapsedMilliseconds
        WorkerCpuMs = ($p.TotalProcessorTime - $cpu).TotalMilliseconds
    }
} finally {
    & $exe off -q
    $env:ANTIDORM_STATE_DIR = $oldDir
    $env:ANTIDORM_INSTANCE = $oldInstance
}
```

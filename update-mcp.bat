@echo off
setlocal
set "NBS_UPDATE_FILE=%~f0"
powershell.exe -NoProfile -Command "$code=[IO.File]::ReadAllText($env:NBS_UPDATE_FILE); & ([scriptblock]::Create($code.Substring($code.LastIndexOf('# PowerShell body'))))"
set "rc=%errorlevel%"
if not "%rc%"=="0" echo Update failed.
if /i not "%~1"=="--no-pause" pause
exit /b %rc%

# PowerShell body
$ErrorActionPreference = 'Stop'
function Get-BuildHash($path) {
    $stream = [IO.File]::OpenRead($path)
    try {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { [BitConverter]::ToString($sha.ComputeHash($stream)) }
        finally { $sha.Dispose() }
    } finally { $stream.Dispose() }
}
$root = Split-Path -Parent $env:NBS_UPDATE_FILE
$dir = Join-Path $root '.mcp-bin'
$dest = Join-Path $dir 'nbs-mcp.exe'
$tmp = Join-Path $dir ([guid]::NewGuid().ToString() + '.tmp')
try {
    $source = $null
    # Release wins ties.
    foreach ($profile in 'release','debug') {
        $path = Join-Path $root "target\$profile\nbs-mcp.exe"
        if ([IO.File]::Exists($path)) {
            $file = Get-Item -LiteralPath $path
            Write-Host "$profile  $($file.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss.fff'))"
            if (!$source -or $file.LastWriteTimeUtc -gt $source.LastWriteTimeUtc) {
                $source = $file
            }
        }
    }
    if (!$source) { throw 'No MCP build found. Run cargo build -p nbs-mcp first.' }
    Write-Host "Selected: $($source.FullName)"
    [void][IO.Directory]::CreateDirectory($dir)
    [IO.File]::Copy($source.FullName, $tmp)
    $hash = Get-BuildHash $tmp
    if (!$hash -or $hash -ne (Get-BuildHash $source.FullName)) {
        throw 'Build changed during copy. Retry after the build finishes.'
    }
    if ([IO.File]::Exists($dest) -and (Get-BuildHash $dest) -eq $hash) {
        Write-Host 'Already up to date. No processes stopped.'
        exit 0
    }
    foreach ($proc in (Get-Process -Name nbs-mcp -ErrorAction SilentlyContinue)) {
        if ($proc.Path -eq $dest) {
            Write-Host "Stopping PID $($proc.Id)  $dest"
            $proc.Kill()
            if (!$proc.WaitForExit(5000)) { throw 'MCP did not exit in time.' }
        }
    }
    if ([IO.File]::Exists($dest)) {
        [IO.File]::Replace($tmp, $dest, "$tmp.bak")
        [IO.File]::Delete("$tmp.bak")
    } else {
        [IO.File]::Move($tmp, $dest)
    }
    Write-Host "Updated: $dest"
    Write-Host 'Reconnect MCP in your agent if needed.'
} catch {
    Write-Host $_.Exception.Message -ForegroundColor Red
    exit 1
} finally {
    if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) }
}
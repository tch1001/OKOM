param([switch] $Managed)
$ErrorActionPreference = 'Stop'
if ($Managed) { $env:OKOM_SWAP_MANAGED = '1' }
Add-Type -AssemblyName System.Windows.Forms
$project = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$state = Join-Path $env:LOCALAPPDATA 'one-keyboard-one-mouse'
$settingsPath = Join-Path $state 'screen-swap-connection.json'
$viewer = Join-Path $project 'target\windows-display-swap.exe'
$source = Join-Path $PSScriptRoot 'ScreenSwap.cs'
$ssh = (Get-Command ssh.exe).Source
$tunnel = $null
$instance = [Threading.Mutex]::new($false, 'Local\OneKeyboardOneMouse.DisplaySwap')
$ownsInstance = $false

function Show-ExistingPreview {
    $open = Get-Process -Name 'windows-display-swap' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $viewer -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
        Select-Object -First 1
    if (!$open) { return $false }
    $shell = New-Object -ComObject WScript.Shell
    if (!$Managed) { $null = $shell.AppActivate($open.Id) }
    return $true
}

try {
    if (Show-ExistingPreview) { return }
    try { $ownsInstance = $instance.WaitOne(0) }
    catch [Threading.AbandonedMutexException] { $ownsInstance = $true }
    if (!$ownsInstance) {
        $windowTimeout = [DateTime]::UtcNow.AddSeconds(8)
        while ([DateTime]::UtcNow -lt $windowTimeout -and !(Show-ExistingPreview)) { Start-Sleep -Milliseconds 150 }
        return
    }

    if (!(Test-Path -LiteralPath $settingsPath)) { throw 'The wired Mac address and host-key alias have not been configured.' }
    $settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
    foreach ($address in @($settings.wiredAddress, $settings.hostKeyAlias)) {
        $parsed = $null
        if (![System.Net.IPAddress]::TryParse($address, [ref]$parsed) -or $parsed.AddressFamily -ne [System.Net.Sockets.AddressFamily]::InterNetwork) {
            throw 'The display swap configuration needs two valid IPv4 addresses.'
        }
    }
    if (!(Test-Path -LiteralPath $viewer) -or (Get-Item $source).LastWriteTimeUtc -gt (Get-Item $viewer).LastWriteTimeUtc) {
        $compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
        New-Item -ItemType Directory -Path (Split-Path -Parent $viewer) -Force | Out-Null
        & $compiler /nologo /target:winexe /optimize+ /reference:System.Drawing.dll /reference:System.Windows.Forms.dll /reference:System.Web.Extensions.dll "/out:$viewer" $source
        if ($LASTEXITCODE -ne 0) { throw 'The display swap app did not build.' }
    }

    if (Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 47836 -State Listen -ErrorAction SilentlyContinue) {
        if (Show-ExistingPreview) { return }
        throw 'Another program is using the local display swap port (47836).'
    }
    $log = Join-Path $state 'screen-swap-tunnel.log'
    $arguments = @('-N', '-T', '-o', 'BatchMode=yes', '-o', 'ExitOnForwardFailure=yes', '-o', 'ConnectTimeout=6',
        '-o', "HostName=$($settings.wiredAddress)", '-o', "HostKeyAlias=$($settings.hostKeyAlias)",
        '-L', '127.0.0.1:47836:127.0.0.1:47835', 'mac')
    $tunnel = Start-Process -FilePath $ssh -ArgumentList $arguments -RedirectStandardError $log -WindowStyle Hidden -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(9)
    do {
        if ($tunnel.HasExited) { throw ('The wired SSH tunnel failed. ' + ((Get-Content -LiteralPath $log -Tail 2) -join ' ')) }
        $ready = Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort 47836 -State Listen -ErrorAction SilentlyContinue |
            Where-Object OwningProcess -eq $tunnel.Id
        if ($ready) { break }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    if (!$ready) { throw 'The wired SSH tunnel did not start.' }
    Start-Process -FilePath $viewer -WorkingDirectory $project -Wait
} catch {
    if ($Managed) { $_.Exception.Message | Set-Content (Join-Path $state 'screen-swap-launch-error.log') }
    else { [Windows.Forms.MessageBox]::Show($_.Exception.Message, 'OKOM Display Swap') | Out-Null }
} finally {
    if ($tunnel -and !$tunnel.HasExited) { Stop-Process -InputObject $tunnel -ErrorAction SilentlyContinue }
    if ($ownsInstance) { $instance.ReleaseMutex() }
    $instance.Dispose()
}

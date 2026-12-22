param([switch] $Managed)
$ErrorActionPreference = 'Stop'
if ($Managed) { $env:OKOM_SWAP_MANAGED = '1' }
Add-Type -AssemblyName System.Windows.Forms
$project = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$state = Join-Path $env:LOCALAPPDATA 'one-keyboard-one-mouse'
$settingsPath = Join-Path $state 'screen-swap-connection.json'
$viewer = Join-Path $project 'target\windows-display-swap.exe'
$sources = Get-ChildItem -LiteralPath $PSScriptRoot -Filter '*.cs' -File
# FFmpeg is optional. An installation with no video tools can still use JPEG.
$ffmpeg = Get-Command 'ffmpeg.exe' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($ffmpeg) { $env:OKOM_FFMPEG = $ffmpeg.Source }
elseif (!$env:OKOM_FFMPEG) {
    # Explorer may have started before WinGet updated the user's PATH.
    $packages = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Packages\Gyan.FFmpeg_*\ffmpeg-*\bin\ffmpeg.exe'
    $package = Get-Item -Path $packages -ErrorAction SilentlyContinue | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
    if ($package) { $env:OKOM_FFMPEG = $package.FullName }
}
$ssh = (Get-Command ssh.exe).Source
$tunnel = $null
$instance = [Threading.Mutex]::new($false, 'Local\OneKeyboardOneMouse.DisplaySwap')
$ownsInstance = $false

# Check the existing local OKOM port and the exact SSH process that opened
# it. Avoid loading the PowerShell networking module on every swap.
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Net;
using System.Runtime.InteropServices;

public static class OkomTunnel
{
    [DllImport("iphlpapi.dll")]
    private static extern uint GetExtendedTcpTable(IntPtr table, ref int size,
        bool sort, int family, int tableClass, int reserved);
    [StructLayout(LayoutKind.Sequential)]
    private struct Listener
    {
        public uint State, Address, Port, Remote, RemotePort;
        public int Owner;
    }

    public static int Owner()
    {
        int bytes = 4096;
        for (int attempt = 0; attempt < 4; attempt++)
        {
            IntPtr data = Marshal.AllocHGlobal(bytes);
            try
            {
                uint error = GetExtendedTcpTable(data, ref bytes, false, 2, 3, 0);
                if (error == 122) continue;
                if (error != 0) throw new Win32Exception((int)error);
                int stride = Marshal.SizeOf(typeof(Listener));
                int count = Marshal.ReadInt32(data);
                for (int i = 0; i < count && 4 + (i+1)*stride <= bytes; i++)
                {
                    var row = (Listener)Marshal.PtrToStructure(IntPtr.Add(data, 4 + i*stride), typeof(Listener));
                    if (row.Address == 0x0100007f &&
                        unchecked((ushort)IPAddress.NetworkToHostOrder((short)row.Port)) == 47836)
                        return row.Owner;
                }
                return 0;
            }
            finally { Marshal.FreeHGlobal(data); }
        }
        throw new Win32Exception(122);
    }
}
'@

# A USB Ethernet adapter may select a different link-local address after
# sleep or unplugging. Ask the paired Mac over its usual SSH alias. Keep the
# saved address as a fallback when only the Ethernet link is up.
function Get-WiredMacAddress([string] $interfaceName, [string] $saved) {
    if ($interfaceName -cnotmatch '^en[0-9]{1,4}$' -or !$saved.StartsWith('169.254.')) { return $saved }
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $ssh
    $info.Arguments = "-T -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=2 mac /usr/sbin/ipconfig getifaddr $interfaceName"
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $query = $null
    try {
        $query = [Diagnostics.Process]::Start($info)
        if (!$query.WaitForExit(2800)) { $query.Kill(); return $saved }
        if ($query.ExitCode -eq 0) {
            $ip = $query.StandardOutput.ReadToEnd().Trim()
            $parsed = $null
            if ($ip -match '^169\.254\.[0-9]{1,3}\.[0-9]{1,3}$' -and [Net.IPAddress]::TryParse($ip, [ref]$parsed)) {
                return $parsed.ToString()
            }
        }
    } catch {
        # The wire can be available even if the normal alias is offline.
    } finally {
        if ($query) { $query.Dispose() }
    }
    return $saved
}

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
    if (!(Test-Path -LiteralPath $viewer) -or ($sources | Where-Object LastWriteTimeUtc -gt (Get-Item $viewer).LastWriteTimeUtc)) {
        $compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
        New-Item -ItemType Directory -Path (Split-Path -Parent $viewer) -Force | Out-Null
        $files = $sources.FullName
        $wpf = Join-Path (Split-Path -Parent $compiler) 'WPF'
        & $compiler /nologo /target:winexe /optimize+ /reference:System.Drawing.dll /reference:System.Windows.Forms.dll /reference:System.Web.Extensions.dll /reference:Microsoft.CSharp.dll "/reference:$wpf\WindowsBase.dll" "/reference:$wpf\UIAutomationClient.dll" "/reference:$wpf\UIAutomationTypes.dll" "/out:$viewer" @files
        if ($LASTEXITCODE -ne 0) { throw 'The display swap app did not build.' }
    }

    if ([OkomTunnel]::Owner() -ne 0) {
        if (Show-ExistingPreview) { return }
        throw 'Another program is using the local display swap port (47836).'
    }
    $log = Join-Path $state 'screen-swap-tunnel.log'
    $address = Get-WiredMacAddress $settings.wiredInterface $settings.wiredAddress
    $arguments = @('-N', '-T', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=yes', '-o', 'ExitOnForwardFailure=yes', '-o', 'ConnectTimeout=6',
        '-o', "HostName=$address", '-o', "HostKeyAlias=$($settings.hostKeyAlias)",
        '-L', '127.0.0.1:47836:127.0.0.1:47835', 'mac')
    $tunnel = Start-Process -FilePath $ssh -ArgumentList $arguments -RedirectStandardError $log -WindowStyle Hidden -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(9)
    do {
        if ($tunnel.HasExited) { throw ('The wired SSH tunnel failed. ' + ((Get-Content -LiteralPath $log -Tail 2) -join ' ')) }
        $ready = [OkomTunnel]::Owner() -eq $tunnel.Id
        if ($ready) { break }
        Start-Sleep -Milliseconds 50
    } while ([DateTime]::UtcNow -lt $deadline)
    if (!$ready) { throw 'The wired SSH tunnel did not start.' }
    Remove-Item -LiteralPath (Join-Path $state 'screen-swap-launch-error.log') -ErrorAction SilentlyContinue
    if ($Managed) { Start-Process -FilePath $viewer -WorkingDirectory $project -WindowStyle Hidden -Wait }
    else { Start-Process -FilePath $viewer -WorkingDirectory $project -Wait }
} catch {
    if ($Managed) { $_.Exception.Message | Set-Content (Join-Path $state 'screen-swap-launch-error.log') }
    else { [Windows.Forms.MessageBox]::Show($_.Exception.Message, 'OKOM Display Swap') | Out-Null }
} finally {
    if ($tunnel -and !$tunnel.HasExited) { Stop-Process -InputObject $tunnel -ErrorAction SilentlyContinue }
    if ($ownsInstance) { $instance.ReleaseMutex() }
    $instance.Dispose()
}

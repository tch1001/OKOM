param([switch] $Inspect, [switch] $StartController)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

# WinForms makes a tray menu topmost each time it opens. Put the click-through
# viewer above it again. The viewer is excluded from capture, so the projected
# Windows desktop still shows the menu and accepts clicks.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;

public static class OkomTrayDisplay
{
    // Keep controller-side atomic replacement possible while reading.
    public static string ReadPublished(string path)
    {
        using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
        using (var reader = new StreamReader(file))
            return reader.ReadToEnd();
    }

    private delegate bool Visit(IntPtr window, IntPtr data);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Visit visit, IntPtr data);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] private static extern bool GetWindowDisplayAffinity(IntPtr window, out uint affinity);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr window, IntPtr after,
        int x, int y, int width, int height, uint flags);

    public static void CoverMenu(IntPtr menu, uint viewerProcess)
    {
        IntPtr monitor = MonitorFromWindow(menu, 0);
        if (monitor == IntPtr.Zero) return;
        EnumWindows(delegate(IntPtr window, IntPtr data) {
            uint process, affinity;
            GetWindowThreadProcessId(window, out process);
            if (process != viewerProcess || !IsWindowVisible(window) ||
                MonitorFromWindow(window, 0) != monitor ||
                !GetWindowDisplayAffinity(window, out affinity) || affinity != 0x11) return true;

            const uint noSize = 1, noMove = 2, noActivate = 0x10, noOwnerOrder = 0x200;
            SetWindowPos(window, new IntPtr(-1), 0, 0, 0, 0, noSize | noMove | noActivate | noOwnerOrder);
            return false;
        }, IntPtr.Zero);
    }
}
'@

$project = $PSScriptRoot
$controllerPath = Join-Path $project 'target\debug\one-keyboard-one-mouse.exe'
$layoutPath = Join-Path $project 'layout.json'
$layoutExample = Join-Path $project 'layout.example.json'
$terminal = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$ssh = (Get-Command ssh.exe).Source
$stateDirectory = Join-Path $env:LOCALAPPDATA 'one-keyboard-one-mouse'
Add-Type -Path (Join-Path $project 'windows\SwapProgress.cs') -ReferencedAssemblies 'System.Windows.Forms','System.Drawing'
$controllerPortPath = Join-Path $stateDirectory 'controller-port.txt'
$errorLog = Join-Path $stateDirectory 'windows-controller.log'
$outLog = Join-Path $stateDirectory 'windows-controller-output.log'
$script:controller = $null

function Find-Controller {
    if ($script:controller -and !$script:controller.HasExited) { return $script:controller.Id }
    $matchingProcess = Get-CimInstance Win32_Process -Filter "Name = 'one-keyboard-one-mouse.exe'" |
        Where-Object { $_.ExecutablePath -eq $controllerPath -and $_.CommandLine -match '\srun\s+--(?:managed|control)\s' } |
        Select-Object -First 1
    if ($matchingProcess) { return $matchingProcess.ProcessId }
}

function Show-TrayError([string] $message) {
    $tray.ShowBalloonTip(5000, 'One Keyboard One Mouse', $message, [Windows.Forms.ToolTipIcon]::Error)
}

function Ensure-Layout {
    if (!(Test-Path -LiteralPath $layoutPath)) {
        Copy-Item -LiteralPath $layoutExample -Destination $layoutPath
    }
}

function Start-Controller {
    if (Find-Controller) { return }
    if (!(Test-Path -LiteralPath $controllerPath)) {
        throw 'Build the Windows app with cargo build --locked before starting it.'
    }
    Ensure-Layout
    New-Item -ItemType Directory -Path $stateDirectory -Force | Out-Null
    $arguments = @('run', '--managed', 'brick', 'layout.json')
    if (Test-Path -LiteralPath $controllerPortPath) {
        $configuredPort = (Get-Content -LiteralPath $controllerPortPath -Raw).Trim()
        $port = [uint16]0
        if (![uint16]::TryParse($configuredPort, [ref]$port) -or $port -eq 0) {
            throw 'Enter a UDP port from 1 to 65535 in controller-port.txt.'
        }
        $arguments += @('--port', $port.ToString())
    }
    $script:controller = Start-Process -FilePath $controllerPath -WorkingDirectory $project `
        -ArgumentList $arguments -WindowStyle Hidden `
        -RedirectStandardError $errorLog -RedirectStandardOutput $outLog -PassThru
}

function Stop-Controller {
    $controllerId = Find-Controller
    if ($controllerId) {
        $running = Get-Process -Id $controllerId -ErrorAction SilentlyContinue
        if ($running -and $running.Path -eq $controllerPath) {
            $stop = Join-Path $stateDirectory 'native-layout-stop-swap'
            [IO.File]::WriteAllText("$stop.tmp", "shutdown")
            Move-Item -LiteralPath "$stop.tmp" -Destination $stop -Force
            for ($i = 0; $i -lt 30 -and (Test-Path -LiteralPath $stop); $i++) {
                Start-Sleep -Milliseconds 20
            }
            if (!$running.WaitForExit(5000) -and !$running.HasExited) { Stop-Process -InputObject $running }
            $running.WaitForExit(2000) | Out-Null
        }
    }
    $script:controller = $null
    foreach ($file in @('native-layout-toggle-swap','native-layout-select.json','screen-swap-command.json','screen-swap-input.json','screen-swap-target.json')) {
        Remove-Item -LiteralPath (Join-Path $stateDirectory $file) -ErrorAction SilentlyContinue
    }
    # Let the viewer release its hidden cursor and its video stream.
    $viewer = Join-Path $project 'target\windows-display-swap.exe'
    foreach ($session in (Get-Process -Name 'windows-display-swap' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq $viewer })) {
        if (!$session.WaitForExit(1600) -and !$session.HasExited) { Stop-Process -InputObject $session }
    }
}

function Update-Tray {
    if ($script:controller -and $script:controller.HasExited) {
        $exitCode = $script:controller.ExitCode
        $script:controller.Dispose()
        $script:controller = $null
        if ($exitCode -ne 0 -and (Test-Path -LiteralPath $errorLog)) {
            $message = Get-Content -LiteralPath $errorLog -Tail 1
            if ($message) { Show-TrayError $message }
        }
    }
    $running = [bool](Find-Controller)
    $startItem.Enabled = !$running
    $stopItem.Enabled = $running
    $restartItem.Enabled = $running
    $logItem.Enabled = Test-Path -LiteralPath $errorLog
    if ($running) { $tray.Text = 'One Keyboard One Mouse - controller running' }
    else { $tray.Text = 'One Keyboard One Mouse' }
}

function Edit-File([string] $path) {
    Start-Process -FilePath 'notepad.exe' -ArgumentList ('"{0}"' -f $path)
}

function Open-LayoutEditor {
    if (!(Find-Controller)) { Start-Controller }
    $editorPath = Join-Path $project 'target\windows-layout-editor.exe'
    $editor = Get-Item -LiteralPath $editorPath -ErrorAction SilentlyContinue
    $opened = Get-Process -Name 'windows-layout-editor' -ErrorAction SilentlyContinue |
        Where-Object { $editor -and $_.Path -eq $editorPath -and $_.StartTime.ToUniversalTime() -ge $editor.LastWriteTimeUtc -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
        Select-Object -First 1
    if ($opened -and (New-Object -ComObject WScript.Shell).AppActivate($opened.Id)) { return }
    $sources = Get-ChildItem -LiteralPath (Join-Path $project 'windows') -Filter '*.cs'
    if (!$editor -or ($sources | Where-Object LastWriteTimeUtc -gt $editor.LastWriteTimeUtc)) {
        & (Join-Path $project 'windows\build-layout-editor.ps1')
    }
    $snapshot = Join-Path $stateDirectory 'native-layout.json'
    $deadline = [DateTime]::UtcNow.AddSeconds(3)
    while (!(Test-Path -LiteralPath $snapshot) -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 125
    }
    if (!(Test-Path -LiteralPath $snapshot)) { throw 'The layout editor could not start. See the controller log.' }
    Start-Process -FilePath $editorPath -ArgumentList ('"{0}"' -f $snapshot)
}

function Toggle-DisplaySwap {
    if (!(Find-Controller)) { Start-Controller }
    $snapshot = Join-Path $stateDirectory 'native-layout.json'
    $layout = [OkomTrayDisplay]::ReadPublished($snapshot) | ConvertFrom-Json
    if (!$layout.profile.layout.swap) { throw 'Choose desktops in Edit layout and key mappings first.' }
    New-Item -Path (Join-Path $stateDirectory 'native-layout-toggle-swap') -ItemType File -Force | Out-Null
}

function Set-DisplayPreference([hashtable] $choice) {
    if (!(Find-Controller)) { Start-Controller }
    $request = Join-Path $stateDirectory 'native-layout-select.json'
    $temp = $request + '.' + [Guid]::NewGuid().ToString('N') + '.tmp'
    try {
        [IO.File]::WriteAllText($temp, ($choice | ConvertTo-Json -Compress))
        # Publish only complete requests, including when the user switches
        # twice before the controller has consumed the earlier selection.
        if ([IO.File]::Exists($request)) {
            try { [IO.File]::Replace($temp, $request, [NullString]::Value); return }
            catch [IO.FileNotFoundException] { } # Controller just consumed it.
        }
        [IO.File]::Move($temp, $request)
    } finally {
        if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
    }
}

function Update-ConfigurationMenu {
    $compressionMenu.Enabled = $false
    $compressionMenu.Text = 'Video compression'
    while ($configurationMenu.DropDownItems.Count -gt 0) {
        $entry = $configurationMenu.DropDownItems[0]
        $configurationMenu.DropDownItems.RemoveAt(0)
        $entry.Dispose()
    }
    $configurationMenu.Enabled = $false
    try {
        $snapshot = [OkomTrayDisplay]::ReadPublished((Join-Path $stateDirectory 'native-layout.json')) | ConvertFrom-Json
        $preferred = $snapshot.profile.layout.video_codec
        if (!$preferred) { $preferred = 'auto' }
        foreach ($option in $compressionMenu.DropDownItems) {
            $option.Checked = $option.Tag -eq $preferred
            if ($option.Tag -eq $snapshot.active_codec -and $snapshot.swap_active) {
                $compressionMenu.Text = 'Video compression (' + $option.Text + ')'
            }
        }
        $compressionMenu.Enabled = $true
        $catalog = $snapshot.configurations
        foreach ($physical in $catalog.physical) {
            foreach ($virtual in $catalog.virtuals) {
                if ($virtual.physical_id -cne $physical.id) { continue }
                $text = '{0}  /  {1}' -f $physical.name, $virtual.name
                $active = $virtual.id -ceq $catalog.active_id
                if ($active -and $virtual.selection -and !$snapshot.profile.layout.swap.enabled) {
                    $text += ' (paused)'
                }
                $entry = $configurationMenu.DropDownItems.Add($text.Replace('&', '&&'))
                $entry.Tag = [string]$virtual.id
                if ($virtual.shortcut) { $entry.ShortcutKeyDisplayString = 'F' + [string]$virtual.shortcut }
                $entry.Checked = $active
                $entry.add_Click({
                    param($sender, $event)
                    try { Set-DisplayPreference @{ id = [string]$sender.Tag } }
                    catch { Write-Warning $_.Exception.Message }
                })
            }
        }
        $configurationMenu.Enabled = $configurationMenu.DropDownItems.Count -gt 0
    } catch {
        # The snapshot can be unavailable on startup. Keep the recovery and
        # controller controls accessible and retry on the next menu opening.
        Write-Warning $_.Exception.Message
    }
}

function Open-Ssh([string] $destination) {
    $command = "& '$($ssh.Replace("'", "''"))' $destination"
    Start-Process -FilePath $terminal -ArgumentList @('-NoLogo', '-NoExit', '-Command', $command)
}

$menu = New-Object Windows.Forms.ContextMenuStrip
$tray = New-Object Windows.Forms.NotifyIcon
$tray.Icon = [Drawing.SystemIcons]::Application
$tray.Text = 'One Keyboard One Mouse'
$tray.ContextMenuStrip = $menu

function Add-MenuItem([string] $text, [scriptblock] $action) {
    $item = $menu.Items.Add($text)
    $item.Tag = $action
    $item.add_Click({
        param($sender, $event)
        try { & ([scriptblock]$sender.Tag); Update-Tray } catch { Show-TrayError $_.Exception.Message }
    })
    return $item
}

$startItem = Add-MenuItem 'Start controller' { Start-Controller }
$stopItem = Add-MenuItem 'Stop controller' { Stop-Controller }
$restartItem = Add-MenuItem 'Restart controller and reload layout' { Stop-Controller; Start-Controller }
$configurationMenu = $menu.Items.Add('Virtual configurations')
$configurationMenu.add_DropDownOpened({
    if ($script:projectedViewer) {
        [OkomTrayDisplay]::CoverMenu($configurationMenu.DropDown.Handle, $script:projectedViewer)
    }
})
$null = Add-MenuItem 'Toggle Display Swap' { Toggle-DisplaySwap }
$compressionMenu = $menu.Items.Add('Video compression')
foreach ($codec in ([ordered]@{auto='Automatic'; h264='H.264'; hevc='H.265 (HEVC)'; jpeg='JPEG'}).GetEnumerator()) {
    $option = $compressionMenu.DropDownItems.Add($codec.Value)
    $option.Tag = $codec.Key
    $option.add_Click({
        param($sender, $event)
        try { Set-DisplayPreference @{ codec = [string]$sender.Tag } }
        catch { Write-Warning $_.Exception.Message }
    })
}
$compressionMenu.add_DropDownOpened({
    if ($script:projectedViewer) {
        [OkomTrayDisplay]::CoverMenu($compressionMenu.DropDown.Handle, $script:projectedViewer)
    }
})
$null = Add-MenuItem 'Edit layout and key mappings' { Open-LayoutEditor }
$logItem = Add-MenuItem 'Open controller log' { Edit-File $errorLog }
$null = $menu.Items.Add((New-Object Windows.Forms.ToolStripSeparator))
$null = Add-MenuItem 'SSH to Mac' { Open-Ssh 'mac' }
$null = Add-MenuItem 'SSH to Home' { Open-Ssh 'home' }
$null = $menu.Items.Add((New-Object Windows.Forms.ToolStripSeparator))
$null = Add-MenuItem 'Open project folder' { Start-Process -FilePath 'explorer.exe' -ArgumentList ('"{0}"' -f $project) }
$null = Add-MenuItem 'Exit tray' {
    Stop-Controller
    [Windows.Forms.Application]::ExitThread()
}

if ($Inspect) {
    $menu.Items | Where-Object Text | Select-Object -ExpandProperty Text
    $tray.Dispose()
    $menu.Dispose()
    return
}

$instance = New-Object Threading.Mutex($false, 'Local\OneKeyboardOneMouse.WindowsTray')
try { $haveInstance = $instance.WaitOne(0) } catch [Threading.AbandonedMutexException] { $haveInstance = $true }
if (!$haveInstance) { $instance.Dispose(); return }
$reload = New-Object Threading.EventWaitHandle($false, [Threading.EventResetMode]::AutoReset, 'Local\OneKeyboardOneMouse.ReloadLayout')
$tick = New-Object Windows.Forms.Timer
$tick.Interval = 1500
$tick.add_Tick({
    try {
        $null = $reload.WaitOne(0)
        Update-Tray
    } catch { Show-TrayError $_.Exception.Message }
})
function Get-ProjectedViewerId {
    $command = Join-Path $stateDirectory 'screen-swap-command.json'
    if (!(Test-Path -LiteralPath $command)) { return }
    try {
        $request = [OkomTrayDisplay]::ReadPublished($command) | ConvertFrom-Json
        # Cover only menus that Windows is also sending to a Mac monitor.
        if (!$request -or $request.capture_display) { return }
        if ($null -ne $request.plan) {
            if (!$request.plan.from_windows.Count) { return }
        } elseif ($request.virtual_size) { return }
        $viewer = Join-Path $project 'target\windows-display-swap.exe'
        Get-Process -Name 'windows-display-swap' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq $viewer } | Select-Object -First 1 -ExpandProperty Id
    } catch {
        # A swap can finish between the menu opening and reading its request.
        return
    }
}

# NotifyIcon gives its hidden window foreground ownership for a right-click.
# Mirror that step for a left-click so Windows can dismiss the popup when
# another app receives focus, even if that app was already active.
$menuOwner = New-Object Windows.Forms.NativeWindow
$menuOwner.CreateHandle((New-Object Windows.Forms.CreateParams))

# A click forwarded to another computer never reaches the Windows desktop.
# Close on the handoff itself. Watch only while open and compare against the
# opening mode so a stale file cannot prevent access to Start controller.
$cursorPath = Join-Path $stateDirectory 'screen-swap-cursor'
function Get-TrayCursorMode {
    try { [OkomTrayDisplay]::ReadPublished($cursorPath) }
    catch [IO.IOException] { return }
    catch [UnauthorizedAccessException] { return }
}
$dismiss = New-Object Windows.Forms.Timer
$dismiss.Interval = 75
$dismiss.add_Tick({
    $mode = Get-TrayCursorMode
    if ($mode -and $mode -ne $script:openingMode) {
        $menu.Close([Windows.Forms.ToolStripDropDownCloseReason]::AppFocusChange)
    }
})
$menu.add_Closed({ $dismiss.Stop() })
$menu.add_Opening({
    Update-Tray
    Update-ConfigurationMenu
    $script:projectedViewer = Get-ProjectedViewerId
})
$menu.add_Opened({
    $script:openingMode = Get-TrayCursorMode
    if ($script:openingMode) { $dismiss.Start() }
    if ($script:projectedViewer) {
        [OkomTrayDisplay]::CoverMenu($menu.Handle, $script:projectedViewer)
    }
})
$tray.add_MouseClick({
    param($sender, $event)
    if ($event.Button -eq [Windows.Forms.MouseButtons]::Left) {
        $null = [OkomTrayDisplay]::SetForegroundWindow($menuOwner.Handle)
        $menu.Show([Windows.Forms.Cursor]::Position)
    }
})
$swapProgress = New-Object OkomSwapProgress($stateDirectory)
try {
    Update-Tray
    $tray.Visible = $true
    if ($StartController) {
        try { Start-Controller; Update-Tray } catch { Show-TrayError $_.Exception.Message }
    }
    $tick.Start()
    [Windows.Forms.Application]::Run()
} finally {
    $swapProgress.Dispose()
    $dismiss.Dispose()
    $menuOwner.DestroyHandle()
    $tick.Dispose()
    $reload.Dispose()
    $tray.Dispose()
    $menu.Dispose()
    $instance.ReleaseMutex()
    $instance.Dispose()
}

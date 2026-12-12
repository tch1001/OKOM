param([switch] $Inspect, [switch] $StartController)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$project = $PSScriptRoot
$controllerPath = Join-Path $project 'target\debug\one-keyboard-one-mouse.exe'
$layoutPath = Join-Path $project 'layout.json'
$layoutExample = Join-Path $project 'layout.example.json'
$terminal = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$ssh = (Get-Command ssh.exe).Source
$stateDirectory = Join-Path $env:LOCALAPPDATA 'one-keyboard-one-mouse'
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
    if (!$controllerId) { return }
    $running = Get-Process -Id $controllerId -ErrorAction SilentlyContinue
    if (!$running -or $running.Path -ne $controllerPath) { return }
    Stop-Process -InputObject $running
    $running.WaitForExit(2000) | Out-Null
    $script:controller = $null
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
    $opened = Get-Process -Name 'windows-layout-editor' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $editorPath -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
        Select-Object -First 1
    if ($opened -and (New-Object -ComObject WScript.Shell).AppActivate($opened.Id)) { return }
    $editor = Get-Item -LiteralPath $editorPath -ErrorAction SilentlyContinue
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
    $layout = Get-Content -LiteralPath $snapshot -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json
    if (!$layout.profile.layout.swap) { throw 'Choose your swap displays once in Edit layout and key mappings.' }
    New-Item -Path (Join-Path $stateDirectory 'native-layout-toggle-swap') -ItemType File -Force | Out-Null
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
$null = Add-MenuItem 'Toggle Display Swap' { Toggle-DisplaySwap }
$null = Add-MenuItem 'Edit layout and key mappings' { Open-LayoutEditor }
$logItem = Add-MenuItem 'Open controller log' { Edit-File $errorLog }
$null = $menu.Items.Add((New-Object Windows.Forms.ToolStripSeparator))
$null = Add-MenuItem 'SSH to Mac' { Open-Ssh 'mac' }
$null = Add-MenuItem 'SSH to Home' { Open-Ssh 'home' }
$null = $menu.Items.Add((New-Object Windows.Forms.ToolStripSeparator))
$null = Add-MenuItem 'Open project folder' { Start-Process -FilePath 'explorer.exe' -ArgumentList ('"{0}"' -f $project) }
$null = Add-MenuItem 'Exit tray' {
    if ($script:controller -and !$script:controller.HasExited) { Stop-Controller }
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
$menu.add_Opening({ Update-Tray })
$tray.add_MouseClick({
    param($sender, $event)
    if ($event.Button -eq [Windows.Forms.MouseButtons]::Left) {
        $menu.Show([Windows.Forms.Cursor]::Position)
    }
})
try {
    Update-Tray
    $tray.Visible = $true
    if ($StartController) {
        try { Start-Controller; Update-Tray } catch { Show-TrayError $_.Exception.Message }
    }
    $tick.Start()
    [Windows.Forms.Application]::Run()
} finally {
    $tick.Dispose()
    $reload.Dispose()
    $tray.Dispose()
    $menu.Dispose()
    $instance.ReleaseMutex()
    $instance.Dispose()
}

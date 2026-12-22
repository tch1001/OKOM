$ErrorActionPreference = 'Stop'
$framework = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$tests = Join-Path $PSScriptRoot '..\..\..\target\ui-check'
New-Item -Type Directory -Force -Path $tests | Out-Null
$checker = Join-Path $tests 'verify-ui.exe'
$sources = @(
    (Join-Path $PSScriptRoot 'UiCheck.cs')
    (Join-Path $PSScriptRoot '..\..\SwapProgress.cs')
    (Join-Path $PSScriptRoot '..\ProjectedShell.cs')
)
& "$framework\csc.exe" /nologo /target:exe /optimize+ /reference:System.Drawing.dll /reference:System.Windows.Forms.dll /reference:Microsoft.CSharp.dll "/reference:$framework\WPF\WindowsBase.dll" "/reference:$framework\WPF\UIAutomationClient.dll" "/reference:$framework\WPF\UIAutomationTypes.dll" "/out:$checker" @sources
if ($LASTEXITCODE) { throw 'Display UI checks did not build.' }
& $checker
if ($LASTEXITCODE) { throw 'Display UI checks failed.' }

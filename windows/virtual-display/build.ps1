param([switch]$Test)
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$output = Join-Path $project 'target\windows-virtual-display.exe'
$compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
New-Item -ItemType Directory -Path (Split-Path -Parent $output) -Force | Out-Null
$sources = @((Join-Path $PSScriptRoot 'VirtualDisplay.cs'), (Join-Path $PSScriptRoot 'DisplayPaths.cs'))
& $compiler /nologo /target:winexe /platform:x64 /optimize+ /reference:System.Web.Extensions.dll "/out:$output" @sources
if ($LASTEXITCODE -ne 0) { throw 'The Windows virtual display helper did not build.' }
if ($Test) {
    $testOutput = Join-Path $project 'target\windows-virtual-display-tests.exe'
    $testSource = Join-Path $PSScriptRoot 'VirtualDisplayTests.cs'
    & $compiler /nologo /target:winexe /platform:x64 /reference:System.Web.Extensions.dll /main:VirtualDisplayTests "/out:$testOutput" @sources $testSource
    if ($LASTEXITCODE -ne 0) { throw 'The virtual display tests did not build.' }
    & $testOutput | Out-String
    if ($LASTEXITCODE -ne 0) { throw 'The virtual display tests failed.' }
}

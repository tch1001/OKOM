param([string] $MacSamples, [switch] $SoftwareEncoder)
$ErrorActionPreference = 'Stop'
$tests = Join-Path $PSScriptRoot '..\..\..\target\codec-check'
New-Item -Type Directory -Force -Path $tests | Out-Null
$compiler = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$checker = Join-Path $tests 'verify-codecs.exe'
& $compiler /nologo /target:exe /optimize+ /reference:System.Drawing.dll /reference:System.Web.Extensions.dll "/out:$checker" (Join-Path $PSScriptRoot 'CodecCheck.cs') (Join-Path $PSScriptRoot '..\VideoPipe.cs')
if ($LASTEXITCODE) { throw 'The codec tests did not build.' }
$ffmpeg = (Get-Command 'ffmpeg.exe' -CommandType Application | Select-Object -First 1).Source
$options = @($ffmpeg, $SoftwareEncoder.IsPresent.ToString())
if ($MacSamples) { $options += (Resolve-Path -LiteralPath $MacSamples).Path }
& $checker @options
if ($LASTEXITCODE) { throw 'Display codec tests failed.' }

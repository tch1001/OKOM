# The default only verifies the pinned upstream download. -Install requires
# an already elevated x64 process and confirmation through normal Windows UI.
[CmdletBinding()]
param([switch]$Install)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$url = 'https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/26.12.3/VirtualDisplayDriver-x64.Driver.Only.zip'
$archiveHash = '9238068C6288E05445381E7BFB111D71E1A554D44F5F9293D5156D181C83C066'
$hashes = @{
    'MttVDD.cat' = 'EE3501E3120210E16CF198B57CAC55B23F4AD41A58F597199D99C47D6A5F5AC8'
    'MttVDD.dll' = 'B0E39E6EA01171F1DCA7B047D09100400F40883CE6A4FE1B37EB80AC095D7828'
    'MttVDD.inf' = '2CB2BBF71A3174BC37E5E12BE245EB8B767B6B3AAC0AB2B36DA55CCC61F943B9'
    'vdd_settings.xml' = 'F2D9D56CB62AB7F406B47B0C351AEBE8B22486E7567953D591F69D439E03A535'
}
$destination = 'C:\VirtualDisplayDriver'

function Confirm-OkomPackage([string]$Folder) {
    foreach ($file in $hashes.Keys) {
        $path = Join-Path $Folder $file
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $hashes[$file]) {
            throw "Unexpected file hash for $file."
        }
        if ($file -in 'MttVDD.cat', 'MttVDD.dll') {
            $signature = Get-AuthenticodeSignature -LiteralPath $path
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '^CN=SignPath Foundation,') {
                throw "Windows did not validate the SignPath Foundation signature on $file."
            }
        }
    }
}

if ($Install) {
    if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or ![Environment]::Is64BitProcess) {
        throw 'Installation requires native x64 Windows and 64-bit PowerShell.'
    }
    $user = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if (!$user.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run setup.ps1 -Install in an administrator PowerShell after reviewing the driver installation instructions.'
    }
    if (Test-Path -LiteralPath $destination) {
        throw 'C:\VirtualDisplayDriver already exists. Leave the existing installation intact and review the manual setup instructions.'
    }
    $existing = Get-PnpDevice | Where-Object {
        $_.HardwareID -contains 'Root\MttVDD' -or $_.HardwareID -contains 'MttVDD'
    }
    if ($existing) { throw 'Virtual Display Driver is already present. Do not install a second copy.' }
    Add-Type -Path (Join-Path $PSScriptRoot 'InstallAdapter.cs')
}

$staging = Join-Path ([IO.Path]::GetTempPath()) ('okom-vdd-' + [Guid]::NewGuid().ToString('N'))
$archive = Join-Path $staging 'driver.zip'
$files = Join-Path $staging 'package'
New-Item -ItemType Directory -Path $staging | Out-Null
try {
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $archiveHash) {
        throw 'The upstream virtual display package does not match the pinned release.'
    }
    Expand-Archive -LiteralPath $archive -DestinationPath $files
    Confirm-OkomPackage $files
    Write-Output 'Verified Virtual Display Driver 26.12.3 x64 and its SignPath Foundation signatures.'
    if (!$Install) { return }

    New-Item -ItemType Directory -Path $destination | Out-Null
    foreach ($file in $hashes.Keys) {
        Copy-Item -LiteralPath (Join-Path $files $file) -Destination $destination
    }
    Confirm-OkomPackage $destination
    $restart = [OkomVddSetup]::Install((Join-Path $destination 'MttVDD.inf'))
    if ($restart) { Write-Warning 'Windows requires a restart before registration.' }
    Write-Output 'Set the new screen to Extend, keep a physical screen primary, then register it from your usual Windows account.'
} finally {
    # Only these known files in the newly allocated verification directory.
    foreach ($file in $hashes.Keys) {
        $path = Join-Path $files $file
        if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force }
    }
    if (Test-Path -LiteralPath $archive -PathType Leaf) { Remove-Item -LiteralPath $archive -Force }
    if (Test-Path -LiteralPath $files -PathType Container) { [IO.Directory]::Delete($files) }
    [IO.Directory]::Delete($staging)
}

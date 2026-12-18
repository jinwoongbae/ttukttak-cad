# Builds the Microsoft Store package: dist\ttukttak-cad-<version>.msix
# from the folder scripts\package.ps1 makes (run that first, or pass -Build).
#   powershell -ExecutionPolicy Bypass -File scripts\package_msix.ps1 [-Build] [-Sign]
# Identity: installer\msix-identity.json, with the values Partner Center
# shows under Product management -> Product identity:
#   { "Name": "...", "Publisher": "CN=...", "PublisherDisplayName": "..." }
# Without it a local test identity is used (not accepted by the Store).
#   -Sign  signs with a self-made test certificate, to install the package
#          on this PC. The Store signs the uploaded package itself: upload it unsigned.
param([switch]$Build, [switch]$Sign)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$folder = Join-Path $root "dist\ttukttak-cad-$version-windows-x64"
if ($Build -or -not (Test-Path $folder)) {
    & (Join-Path $PSScriptRoot 'package.ps1') -SkipInstaller
}

$idFile = Join-Path $root 'installer\msix-identity.json'
if (Test-Path $idFile) {
    $id = Get-Content $idFile -Raw -Encoding UTF8 | ConvertFrom-Json
} else {
    Write-Host 'installer\msix-identity.json이 없어 시험용 이름으로 만듭니다 (스토어에는 못 올림).'
    $id = [pscustomobject]@{ Name = 'TtukttakCAD.Test'; Publisher = 'CN=TtukttakCAD Test'; PublisherDisplayName = 'TtukttakCAD' }
}

# Windows wants four numbers, the Store a 0 at the end.
$parts = @($version.Split('-')[0].Split('.') | ForEach-Object { [int]$_ })
while ($parts.Count -lt 3) { $parts += 0 }
$msixVersion = '{0}.{1}.{2}.0' -f $parts[0], $parts[1], $parts[2]

# The package's contents: the program folder, its logos and the manifest.
$layout = Join-Path $root 'dist\msix-layout'
if (Test-Path $layout) { Remove-Item -Recurse -Force $layout }
Copy-Item $folder $layout -Recurse
New-Item -ItemType Directory -Force (Join-Path $layout 'Assets') | Out-Null
Copy-Item (Join-Path $root 'assets\msix\*.png') (Join-Path $layout 'Assets')
$esc = { param($s) [System.Security.SecurityElement]::Escape($s) }
$manifest = (Get-Content (Join-Path $root 'installer\AppxManifest.xml') -Raw -Encoding UTF8).
    Replace('{{NAME}}', (& $esc $id.Name)).
    Replace('{{PUBLISHER}}', (& $esc $id.Publisher)).
    Replace('{{PUBLISHER_DISPLAY_NAME}}', (& $esc $id.PublisherDisplayName)).
    Replace('{{DISPLAY_NAME}}', '뚝딱캐드').
    Replace('{{VERSION}}', $msixVersion)
[System.IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, (New-Object System.Text.UTF8Encoding $false))

$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory -Filter '10.*' | Sort-Object Name -Descending |
    ForEach-Object { Join-Path $_.FullName 'x64' } | Where-Object { Test-Path (Join-Path $_ 'makeappx.exe') } | Select-Object -First 1
if (-not $kit) { throw 'Windows SDK(makeappx.exe)가 없습니다. Visual Studio 설치 관리자에서 Windows SDK를 설치하세요.' }

$msix = Join-Path $root "dist\ttukttak-cad-$version.msix"
if (Test-Path $msix) { Remove-Item -Force $msix }
& (Join-Path $kit 'makeappx.exe') pack /d $layout /p $msix /o /h SHA256
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }

if ($Sign) {
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $id.Publisher -and $_.NotAfter -gt (Get-Date) } | Select-Object -First 1
    if (-not $cert) {
        $cert = New-SelfSignedCertificate -Type Custom -Subject $id.Publisher -KeyUsage DigitalSignature -FriendlyName 'TtukttakCAD MSIX test' `
            -CertStoreLocation Cert:\CurrentUser\My -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    }
    & (Join-Path $kit 'signtool.exe') sign /fd SHA256 /sha1 $cert.Thumbprint $msix
    if ($LASTEXITCODE -ne 0) { throw 'signtool failed' }
    $cer = Join-Path $root 'dist\ttukttak-cad-msix-test.cer'
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Write-Host "test certificate: $cer (설치하려면 이 인증서를 '신뢰할 수 있는 사람'에 넣어야 합니다)"
}
Write-Host "msix:   $msix ($($id.Name) $msixVersion)"

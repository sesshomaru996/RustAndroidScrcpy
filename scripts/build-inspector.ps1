param([string]$Sdk = $env:ANDROID_SDK_ROOT)
$ErrorActionPreference = 'Stop'
if (!$Sdk) { $Sdk = $env:ANDROID_HOME }
if (!$Sdk) { $Sdk = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
$javac = if ($env:JAVA_HOME) { Join-Path $env:JAVA_HOME 'bin\javac.exe' } else { (Get-Command javac).Source }
$android = Get-ChildItem "$Sdk/platforms/android-*/android.jar" |
    Where-Object { $_.Directory.Name -match '^android-\d+$' -and [int]$_.Directory.Name.Substring(8) -ge 34 } |
    Sort-Object { [int]$_.Directory.Name.Substring(8) } -Descending | Select-Object -First 1
$d8 = Get-ChildItem "$Sdk/build-tools/*/d8.bat" |
    Where-Object { $_.Directory.Name -as [version] } |
    Sort-Object { [version]$_.Directory.Name } -Descending | Select-Object -First 1
if (!$android -or !$d8) { throw 'Android SDK platform 34+ and build-tools required for ras-inspector.' }
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    New-Item -ItemType Directory -Force target/inspector | Out-Null
    & $javac -encoding UTF-8 --release 8 -cp $android.FullName -d target/inspector android/RasInspector.java
    if ($LASTEXITCODE) { throw 'Inspector compilation failed' }
    & $d8.FullName --min-api 26 --lib $android.FullName --output target/ras-inspector.jar target/inspector/RasInspector.class
    if ($LASTEXITCODE) { throw 'Inspector dex build failed' }
} finally { Pop-Location }

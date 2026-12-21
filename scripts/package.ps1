$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'Release build failed' }
    $zip = 'target/scrcpy.zip'
    if (-not (Test-Path $zip)) {
        Invoke-WebRequest 'https://github.com/Genymobile/scrcpy/releases/download/v5.1/scrcpy-win64-v5.1.zip' -OutFile $zip
    }
    if ((Get-FileHash $zip).Hash -ne 'c605b06a5875f54dcceecc499dcee0eca0e3102ecfacf738660c12dbcbdc78d4') {
        throw 'Invalid scrcpy 5.1 archive'
    }
    Expand-Archive $zip target/vendor -Force
    $out = 'dist/Escrcpy-Native'
    $tools = "$out/tools"
    New-Item -ItemType Directory -Force $tools | Out-Null
    Copy-Item target/release/escrcpy-native.exe $out
    Copy-Item target/vendor/scrcpy-win64-v5.1/* -Include *.dll,*.exe,*.png,LICENSE.txt,scrcpy-server -Destination $tools
    $ffmpeg = (Get-Command ffmpeg.exe -CommandType Application | Select-Object -First 1).Source
    Copy-Item -LiteralPath $ffmpeg -Destination $tools
    $license = Join-Path (Split-Path (Split-Path $ffmpeg)) LICENSE
    if (Test-Path $license) { Copy-Item -LiteralPath $license -Destination "$tools/FFmpeg-LICENSE.txt" }
    Copy-Item README.md $out
    Compress-Archive -Path $out -DestinationPath "$out-win64.zip" -CompressionLevel Fastest -Force
    Get-FileHash "$out-win64.zip"
} finally { Pop-Location }

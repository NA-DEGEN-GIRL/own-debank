# Builds a signed APK without Gradle: cargo-ndk -> aapt2 -> zip -> zipalign -> apksigner.
param([string[]]$Abi = @('arm64-v8a'), [string]$Out = 'ui-spike-arm64.apk')
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$sdk = "$env:LOCALAPPDATA\Android\Sdk"
$env:ANDROID_HOME = $sdk
$env:ANDROID_NDK_HOME = "$sdk\ndk\30.0.16248370"
$bt = "$sdk\build-tools\36.0.0"
$jar = "$sdk\platforms\android-36\android.jar"
# cargo-ndk -P 26 exports ANDROID_PLATFORM=26, which Slint's build script (android-build) would
# take as the SDK platform to compile its Java helper against ("No Android platforms found").
$env:ANDROID_JAR = $jar
$env:ANDROID_BUILD_TOOLS_VERSION = '36.0.0'
$work = "$root\out\apk"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Force "$work\stage" | Out-Null
Push-Location $root
try {
    $targets = $Abi | ForEach-Object { '-t', $_ }
    cargo ndk @targets -P 26 -o "$work\stage\lib" build --release --lib --no-default-features
    & "$bt\aapt2.exe" compile --dir android\res -o "$work\res.zip"
    & "$bt\aapt2.exe" link -o "$work\base.apk" -I $jar --manifest android\AndroidManifest.xml `
        --min-sdk-version 26 --target-sdk-version 36 --version-code 1 --version-name 0.1.0 "$work\res.zip"
    # -0: libraries stay uncompressed (needed by extractNativeLibs=false).
    & "$env:JAVA_HOME\bin\jar.exe" -u -f "$work\base.apk" -0 -M -C "$work\stage" lib
    & "$bt\zipalign.exe" -P 16 -f 4 "$work\base.apk" "$work\aligned.apk"
    $ks = "$root\out\spike-debug.keystore"
    if (-not (Test-Path $ks)) {
        & "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore $ks -storepass android -keypass android `
            -alias spike -keyalg RSA -keysize 2048 -validity 10000 -dname 'CN=ui-spike debug'
    }
    & "$bt\apksigner.bat" sign --ks $ks --ks-pass pass:android --out "$root\out\$Out" "$work\aligned.apk"
    & "$bt\apksigner.bat" verify --min-sdk-version 26 "$root\out\$Out"
    & "$bt\zipalign.exe" -c -P 16 4 "$root\out\$Out"
    Get-Item "$root\out\$Out" | Select-Object Name, Length
} finally { Pop-Location }

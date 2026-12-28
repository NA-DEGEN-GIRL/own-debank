# Builds a signed APK without Gradle: cargo-ndk -> aapt2 -> jar -> zipalign -> apksigner.
# The signing key lives outside the project. Back up %USERPROFILE%\.own-debank: an APK signed with
# another key cannot update an installed one.
param(
    [string[]]$Abi = @('arm64-v8a'),
    [ValidateSet('release', 'quick')][string]$Profile = 'release',
    [string]$Out = 'own-debank.apk',
    [switch]$Mock
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
$sdk = "$env:LOCALAPPDATA\Android\Sdk"
$bt = "$sdk\build-tools\36.0.0"
$jar = "$sdk\platforms\android-36\android.jar"
$env:ANDROID_HOME = $sdk
$env:ANDROID_NDK_HOME = "$sdk\ndk\30.0.16248370"
# cargo-ndk -P 26 exports ANDROID_PLATFORM=26, which Slint's build script (android-build) would
# take as the SDK platform to compile its Java helper against ("No Android platforms found").
$env:ANDROID_JAR = $jar
$env:ANDROID_BUILD_TOOLS_VERSION = '36.0.0'

$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "((\d+)\.(\d+)\.(\d+))"').Groups
$versionCode = [int]$version[2].Value * 10000 + [int]$version[3].Value * 100 + [int]$version[4].Value

function Get-SigningKey {
    $dir = "$env:USERPROFILE\.own-debank"
    $key = @{ Store = "$dir\release.keystore"; PasswordFile = "$dir\release.password" }
    if (Test-Path $key.Store) {
        if (-not (Test-Path $key.PasswordFile)) { throw "The password file next to $($key.Store) is missing." }
        return $key
    }
    New-Item -ItemType Directory -Force $dir | Out-Null
    # Never overwrite a password that may belong to a keystore moved elsewhere.
    if (Test-Path $key.PasswordFile) { throw "$($key.PasswordFile) exists without its keystore." }
    $password = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    [IO.File]::WriteAllText($key.PasswordFile, $password)
    & "$env:JAVA_HOME\bin\keytool.exe" -genkeypair -keystore $key.Store -storepass:file $key.PasswordFile `
        -alias own-debank -keyalg RSA -keysize 4096 -validity 10000 -dname 'CN=own-debank' 2>&1 | Out-Null
    return $key
}

$work = "$root\out\apk"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Force "$work\stage" | Out-Null
Push-Location $root
try {
    $targets = $Abi | ForEach-Object { '-t', $_ }
    $features = $Mock ? @('--features', 'mock') : @()
    cargo ndk @targets -P 26 -o "$work\stage\lib" build -p own-debank-android --lib --profile $Profile @features
    & "$bt\aapt2.exe" compile --dir apps\android\res -o "$work\res.zip"
    & "$bt\aapt2.exe" link -o "$work\base.apk" -I $jar --manifest apps\android\AndroidManifest.xml `
        --min-sdk-version 26 --target-sdk-version 36 `
        --version-code $versionCode --version-name $version[1].Value "$work\res.zip"
    # -0: libraries stay uncompressed (needed by extractNativeLibs=false).
    & "$env:JAVA_HOME\bin\jar.exe" -u -f "$work\base.apk" -0 -M -C "$work\stage" lib
    & "$bt\zipalign.exe" -P 16 -f 4 "$work\base.apk" "$work\aligned.apk"
    $key = Get-SigningKey
    & "$bt\apksigner.bat" sign --ks $key.Store --ks-pass "file:$($key.PasswordFile)" --out "out\$Out" "$work\aligned.apk"
    & "$bt\apksigner.bat" verify --min-sdk-version 26 "out\$Out"
    & "$bt\zipalign.exe" -c -P 16 4 "out\$Out"
    Remove-Item -Recurse -Force $work
    Get-Item "out\$Out" | Select-Object Name, Length
} finally { Pop-Location }

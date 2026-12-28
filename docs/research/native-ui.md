# Native UI stack: Slint 1.19.1, proven on Windows and Android

Date 2026-12-28. Marks: **LIVE** = observed here, **DOC** = official docs, source or issue tracker, **UNVERIFIED** = not tested.

## Decision

Use **Slint 1.19.1** (pinned `=1.19.1`): software renderer on Windows, Skia/OpenGL (the only choice in the backend) on Android.
APKs are built by a 40-line PowerShell script with cargo-ndk, aapt2, zipalign and apksigner. No Gradle, Java or Kotlin of our own.

Prototype: `D:\projects\own-debank\prototypes\ui-spike\` (screenshots in `screenshots\`, all looked at).

## Measurements (LIVE)

Windows 11, 12 logical CPUs, display scale 150 %, 420x760 logical window, 500-row list, one HTTPS request done. Other work was loading the CPU (about 67-71 %), so treat times as upper bounds.

| Windows release build | exe | private memory | private working set | working set | idle CPU, 30 s | window visible |
|---|---|---|---|---|---|---|
| **Slint, software** | 10,433,536 B | **7.5 MB** | 6.6 MB | 34.6 MB | 0 ms | 186-665 ms |
| Slint, femtovg (OpenGL) | 11,040,768 B (both renderers) | 136.6 MB | 112.5 MB | 219.7 MB | 0 ms | 2,730 ms |
| egui/eframe 0.38.1, glow | 5,645,824 B | 136.9 MB | 119.7 MB | 176 MB | 0 ms | 1,117 ms |

- Software build after scrolling 7.9 MB, minimized 7.8 MB; idle CPU at most 15.6 ms per 30 s (one timer tick, 0.05 % of a core).
- Continuous wheel scrolling, about 4 s:

| Renderer | 630x1140 px | 3840x2054 px (maximized) |
|---|---|---|
| software | 1,969 ms CPU, 7.6 MB | 3,359 ms CPU, 35.3 MB |
| femtovg | 1,781 ms CPU, 88.2 MB | 2,547 ms CPU, 185 MB |

  Software costs little more CPU than OpenGL. At maximized 4K it uses about 83 % of one core *while scrolling*. Frame rate was not measured.
- The very first femtovg launch, during a parallel build, showed no window within 15 s. Later launches were fine; cause not investigated.
- The egui app is a smaller stand-in (label, text field, 500 virtual rows, same request, malgun.ttf loaded from disk), so it is indicative, not a strict match. The GPU driver probably accounts for most of the memory in both OpenGL cases (inference).

| Android (API 35 x86_64 emulator, pixel_6, host GPU) | value |
|---|---|
| APK arm64-v8a, library stored uncompressed | 16,134,718 B (.so 16,109,472 B; deflates to 7,897,968 B) |
| APK x86_64 | 17,510,971 B |
| Total PSS | 48.0 MB after start, 52-54 MB after use |
| PSS after 6 Home/return cycles, IME open | 53.9 MB (no clear growth) |
| Idle CPU | 0 ticks in 30 s (100 Hz clock), 0 in 20 s after scrolling |
| Cold start TotalTime | 1,864 ms first ever, then 343 / 277 / 218 ms |

The emulator reports Graphics PSS = 0 because GL memory lives on the host. **A real phone will show more.** The arm64 APK builds, verifies and has 16 KB aligned segments, but was **not run** on hardware.

## What was exercised

| Item | Windows | Android |
|---|---|---|
| Korean text, regular and bold | LIVE, Malgun Gothic | LIVE, system fallback |
| 500 rows, scroll, tap to detail | LIVE | LIVE |
| Text field input | LIVE (paced synthetic keys) | LIVE (Gboard shown; text sent by adb) |
| Clipboard copy, then in-app paste button | **UNVERIFIED** (the user's clipboard was left alone) | LIVE, full address accepted |
| HTTPS POST from a thread updates UI | LIVE | LIVE |
| Cached value first, error under stale value offline, recovery | not tested offline | LIVE |
| Layout shrinks above the soft keyboard; Enter closes it | n/a | LIVE |
| Back: IME closes, detail to list (one level), list exits | Escape LIVE | LIVE on API 35 |
| Relaunch in the same process after Back | n/a | LIVE |
| Safe area, landscape with display cutout | n/a | LIVE |
| High DPI | LIVE at 150 % | LIVE at 420 dpi |
| Hangul composition in a text field | UNVERIFIED | UNVERIFIED |

HTTPS call used (LIVE, no key): `POST https://api.hyperliquid.xyz/info`, `Content-Type: application/json`, body `{"type":"allMids"}`.
The response is one JSON object of symbol to decimal string in USD; the UI displayed e.g. `BTC $50191.5`, `ETH $1606.25`. See `hyperliquid.md` for limits.

## Comparison

| | Slint 1.19.1 | egui/eframe 0.38.1 |
|---|---|---|
| Idle CPU | 0 (LIVE) | 0 (LIVE) |
| Windows memory | 7.5 MB with software renderer (LIVE) | 137 MB with glow (LIVE) |
| exe | 10.4 MB | 5.6 MB |
| Virtualized list | `ListView`, variable row content | `ScrollArea::show_rows`, fixed row height |
| Android keyboard/IME | Built-in Java helper: InputConnection, handles, cut/copy/paste menu (DOC source, partly LIVE) | Open issues #5590 "Keyboard not opening under Android", #2893, #3802 (DOC) |
| Android safe area | `Window.safe-area-insets`, `virtual-keyboard-size` (LIVE) | Open issue #7748 (DOC) |
| Back button | `Key.Back` (LIVE) | Supported since #7073 (DOC) |
| Korean font | System fonts, automatic fallback (LIVE) | No built-in CJK; load a font yourself, or the new system-font provider (DOC) |
| License | GPL-3.0, royalty-free 2.0, or commercial | MIT OR Apache-2.0 |

Others, not built: iced 0.14.0 (last release 2025-12), makepad-widgets 1.0.0 (2025-05), dioxus-native 0.7.10. Versions and dates are LIVE from crates.io; their Android quality is UNVERIFIED. None was pursued once Slint passed.

**License (DOC).** Under the Royalty-free License 2.0, distributing the app requires either the `AboutSlint` widget in an About screen reachable from the top-level menu (or the splash screen), or the Slint badge on a public web page. Put `AboutSlint` in the settings/About page. Embedded use is excluded; Windows and phones are allowed.

## Font strategy

- No bundled font.
- Windows: set `default-font-family: "Malgun Gothic"` (present on Windows 11). Read from the system at run time.
- Android: leave the family empty. Latin comes from the default font and Hangul from the system fallback, even with the emulator in its default locale (LIVE).
- Korean wraps between syllables; there is no `keep-all` option (issue #15566). Prefer short labels and `overflow: elide`.

## Exact Cargo.toml

```toml
[package]
name = "ui-spike"
version = "0.1.0"
edition = "2024"
rust-version = "1.92"
publish = false

[lib]
name = "ui_spike_core"            # must differ from the bin name, else both write the same .pdb
crate-type = ["cdylib", "rlib"]

[[bin]]
name = "ui-spike"
path = "src/main.rs"

[features]
default = []
femtovg = ["slint/renderer-femtovg"]   # comparison only

[dependencies]
slint = { version = "=1.19.1", default-features = false, features = ["std", "compat-1-2"] }
ureq = { version = "3.6", default-features = false, features = ["rustls", "gzip"] }
serde_json = "1"

[target.'cfg(windows)'.dependencies]
slint = { version = "=1.19.1", default-features = false, features = ["backend-winit", "renderer-software", "accessibility"] }

[target.'cfg(target_os = "android")'.dependencies]
slint = { version = "=1.19.1", default-features = false, features = ["backend-android-activity-06"] }

[build-dependencies]
slint-build = "=1.19.1"

[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"
```

`cargo tree` (LIVE): ureq 3.6.1 + rustls 0.23.49 + **aws-lc-rs 1.20.0** (not ring) + webpki-roots 1.0.12. No OpenSSL, native-tls or platform verifier, so no JNI setup for TLS. Roots are compiled in, so user-installed proxy CAs are not trusted.

`build.rs` forces the dark widgets: `CompilerConfiguration::new().with_style("fluent-dark".into())`.

Android entry point:

```rust
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    let dir = app.internal_data_path().unwrap_or_else(std::env::temp_dir);
    slint::android::init(app).unwrap();
    run(dir).unwrap();
}
```

## Build commands

```powershell
# Windows
cargo build --release            # target\release\ui-spike.exe

# Android (JAVA_HOME = JDK 21)
pwsh -File scripts\build-apk.ps1 -Abi arm64-v8a -Out ui-spike-arm64.apk     # phone
pwsh -File scripts\build-apk.ps1 -Abi x86_64    -Out ui-spike-x86_64.apk    # emulator

# Emulator: always address it by serial, other devices may be attached
emulator -avd owndebank-test -port 5580 -no-window -no-audio -no-boot-anim -no-snapshot -gpu host -memory 2048 -cores 2
adb -s emulator-5580 install -r out\ui-spike-x86_64.apk
adb -s emulator-5580 shell am start -W -n dev.owndebank.uispike/android.app.NativeActivity
```

What the script runs, in order:

1. `cargo ndk -t <abi> -P 26 -o out\apk\stage\lib build --release --lib --no-default-features`
2. `aapt2 compile --dir android\res`, then `aapt2 link -I android-36\android.jar --manifest ... --min-sdk-version 26 --target-sdk-version 36`
3. `jar -u -f base.apk -0 -M -C stage lib` (stored, not compressed)
4. `zipalign -P 16 -f 4`
5. `apksigner sign`, then verify

Fat-LTO builds took 2-4 min incremental and 14 min for the first Windows build on the loaded machine. Use dev builds or `lto = "thin"` while iterating. `target\` is 3.6 GB.

The debug keystore is generated in `out\` (git-ignored). **The real app needs one stable keystore, backed up**: an APK signed with another key cannot update an installed one.

## Manifest

Full file: `android\AndroidManifest.xml`. The parts that matter:

```xml
<uses-permission android:name="android.permission.INTERNET" />
<application android:hasCode="false" android:allowBackup="false"
    android:extractNativeLibs="false" android:enableOnBackInvokedCallback="false" ...>
  <activity android:name="android.app.NativeActivity" android:exported="true"
      android:launchMode="singleTask" android:windowSoftInputMode="adjustResize"
      android:configChanges="orientation|screenSize|smallestScreenSize|screenLayout|keyboard|keyboardHidden|navigation|uiMode|density|fontScale|locale|layoutDirection">
    <meta-data android:name="android.app.lib_name" android:value="ui_spike_core" />
```

`android.app.lib_name` must equal the `[lib] name`. The theme sets a dark `windowBackground` and transparent system bars, which avoids a white flash.

## Workarounds and gotchas

1. **`No Android platforms found` (LIVE).** `cargo ndk -P 26` exports `ANDROID_PLATFORM=26`; the `android-build` crate used by Slint reads it as the SDK platform and looks for `android-26`. Set `ANDROID_JAR` to `platforms\android-36\android.jar`.
2. **Back arriving twice on Android 16 (DOC, issue #15380).** One press sends `Key.Back` twice when the back callback is enabled. The manifest sets `enableOnBackInvokedCallback="false"` to force the single key path. LIVE as one level per press on API 35; **UNVERIFIED on API 36**, no image installed.
3. **`android_main` runs again in the same process (LIVE).** Back finishes the activity but the pid stays. Do not use one-shot statics for app state, and expect worker results to arrive after the old window is gone (issue #15381). `Weak::upgrade_in_event_loop` was safe here.
4. **`if` destroys its subtree (LIVE).** Field text and scroll offset vanished on navigation until bound to root properties: `text <=> root.address-text`, `content-y <=> root.list-y`. `viewport-y` is deprecated in 1.19.
5. **Back only works if something has focus.** Wrap the UI in one root `FocusScope`, set `forward-focus`, and call `scope.focus()` after navigation. Return `reject` at the top level so Android exits.
6. **Focus outlives the keyboard (LIVE).** After Back hides the IME the field keeps focus, and the keyboard returns on rotation or resume. Move focus away after submit.
7. **Keyboard inset is not automatic.** Subtract `max(safe-area-insets.bottom, virtual-keyboard-size.height)` from the content height.
8. Long addresses show only their tail. Show a shortened `0x1234...abcd` once accepted.
9. fluent buttons are 32 px high, small for touch. Use custom controls of at least 44-48 px on Android.
10. Skia memory growth per window re-creation on Mali GPUs (DOC, issue #14397: 1.6-1.9 MB per return). Not seen in the emulator; check on a real Mali phone.
11. The Java helper is loaded from memory, so the app closes on GrapheneOS with dynamic code loading restricted (DOC, issue #14877).
12. SwiftKey text editing has open bugs (DOC, issue #9240). The paste button avoids the keyboard entirely.
13. `accepted` on Enter can misbehave during IME composition (DOC, issue #15659). Offer a visible add button too.
14. Test scripts on Windows: winit ignores a bare `WM_CHAR`, and `WM_KEYDOWN` posted with no delay corrupted characters. At 25 ms spacing the visible text was right. Tools that inject keys very fast could hit the same.

## Recommended structure for the real app

- Workspace: `core` (no UI dependency), `ui` (Slint + glue, rlib), `desktop` (bin), `android` (cdylib). This also removes the lib/bin name clash and stops Windows builds linking an unused DLL.
- Plain threads with blocking ureq, one per source, each posting its own result by `upgrade_in_event_loop`. No async runtime needed.
- Keep relative ages ("3 min ago") fresh with a slow timer (30-60 s) only while the window is active; a static string goes stale, a fast timer costs idle CPU.
- Cache in `internal_data_path()` on Android and `%LOCALAPPDATA%\<app>` on Windows; write to a temp file, then rename.

## Sources

- https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/android.md
- https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/general.md
- https://docs.slint.dev/latest/docs/slint/guide/development/fonts.md
- https://github.com/slint-ui/slint/blob/v1.19.1/LICENSE.md and CHANGELOG.md
- Crate sources of `i-slint-backend-android-activity` 1.19.1 and `android-build` 0.1.4
- Slint issues 9240, 14397, 14877, 15380, 15381, 15566, 15659; egui issues 2893, 3802, 5590, 7748

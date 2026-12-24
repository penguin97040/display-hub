# Pictures of the display's own screens

Draws the display's screens on a Windows computer, from the firmware's real screen code
(`main/ui*.c`, `main/storage_key.c` and `dh_core`) and the same LVGL, and writes one PNG a scene
at the display's size, 368 × 448. Nothing here reaches a display, and it opens no port.

**This is not part of CI**, and `../CMakeLists.txt` doesn't build it: CI has no LVGL.

## What it needs

- Visual Studio Build Tools with C++ (it brings the compiler, CMake and Ninja). It builds with
  MSVC only.
- LVGL's folder. ESP-IDF fetches it into `firmware/managed_components/lvgl__lvgl` the first time
  the firmware is built. Git ignores it, so a new worktree doesn't have it: name another
  checkout's with `-DDH_LVGL_DIR`.

## Build and run

In PowerShell, from the top of the repository:

```powershell
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
& "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
cmake -S firmware/host-tests/screens -B dist/screens -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build dist/screens
New-Item -ItemType Directory -Force dist/shots | Out-Null
dist/screens/dh_screens.exe dist/shots
```

| To | Do |
| --- | --- |
| Draw some scenes | `dh_screens.exe dist/shots page-meter updating` |
| List the scenes | `dh_screens.exe --list` |
| Picture another checkout's firmware | Add `-DDH_FIRMWARE_DIR=<its firmware folder>` to the first `cmake`, and use another build folder |
| Use LVGL from elsewhere | Add `-DDH_LVGL_DIR=<folder>` |
| Write the width of about 200 strings, as LVGL measures them | `dh_widths.exe widths.json` |

## Adding a scene

One row in `scenes.c`: its name, the snapshot it shows (a file in `snapshots/` or, starting with
`v1/`, in `protocol/v1/`; or none), how many swipes left, and the storage, hub and update facts. Swipes and scrolls go through LVGL's own touch
handling, as a finger would.

## How true the pictures are

The words, fonts, sizes, line breaks, colours (16-bit) and scroll bars are the firmware's own.
What a picture can't show: how bright or sharp the real screen is, how fast it draws, or how it
feels to touch. The settings in `include/lv_conf.h` must match the `CONFIG_LV_` lines in
`firmware/sdkconfig.defaults`. The other headers in `include/` stand in for ESP-IDF's and Mbed
TLS's.

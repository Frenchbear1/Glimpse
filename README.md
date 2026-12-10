<p align="center"><img src="assets/icon.png" width="96" alt="Glimpse icon"></p>

<h1 align="center">Glimpse</h1>
<p align="center">A small, fast screenshot tool for Windows, written in Rust.<br>Capture windows, regions, full screens, and <b>whole scrolling pages</b>.</p>

---

## Download

Grab **Glimpse.exe** from the [latest release](../../releases/tag/latest) and run it. There's no installer and nothing else to install.
On first run it opens the main window and puts an icon in the system tray.

> Windows SmartScreen may warn you because the exe isn't code-signed. Click **More info → Run anyway**.

## What it does

Press **PrintScreen** (or your own hotkey) and your **favourite tool** starts right away (pick it in Settings › Print Screen), with the **capture bar** on top so you can switch:
**Region · Window · Element · Scrolling · Screen · All screens · Last area · Delay · ⚙ Settings · ✕**.

- **Region**: drag an area (a single click is ignored, so slips don't capture anything).
- **Window**: click a window.
- **Element**: hover any button, panel, image or list item in any app (via UI Automation); scroll the wheel to pick a bigger or smaller part; click to capture.

After a capture the image is on your clipboard (optionally with a sound — your own file or a soft click, off by default), and Glimpse's own popup slides in with a preview and **Edit / Delete / Show in folder**. Its position, size, time on screen and contents are all set in Settings.

**Paste many screenshots at once:** click **Add to clipboard with previous** on the popup and this capture joins the ones already on the clipboard. Keep doing it on each new capture to build a stack. One Ctrl+V then pastes them all: as separate files in Discord, Slack, Teams, email and Explorer, as separate pictures in Word/Outlook, or as one combined image in apps that take a single picture.
You can drag the bar by any empty spot and it remembers where you left it. It stays on top of every window until you press Esc, click ×, press the hotkey again or start a capture.
Keys 1–5 pick a mode, `D` cycles the delay and `Enter` starts a normal selection. The gear opens the full window with recent captures and settings.

Each mode can also have its own direct hotkey:

| Capture | Default hotkey | How |
|---|---|---|
| **Window or region** | *(off — set one in Settings)* | The screen freezes and dims. Hover to highlight a window and click to grab it, or drag any area. A magnifier shows exact pixels and colour codes. |
| **Scrolling capture** | `Ctrl+PrintScreen` | Click inside the part that scrolls (a web page, chat, PDF, code editor…). Glimpse scrolls it for you and stitches everything into one tall image. |
| **Full screen** | `Shift+PrintScreen` | The monitor under your mouse. |
| **Repeat last region** | `Ctrl+Shift+PrintScreen` | The same area as last time, which is handy for before/after shots. |

Also available: all monitors at once, and delayed captures of 3, 5 or 10 s (from the tray menu or the main window). Left-click the tray icon to open the capture bar.

### How the scrolling capture works
- **It finds the scrolling area on its own.** It compares frames to work out which part of the window moves. Fixed headers, browser toolbars, sticky nav bars, sidebars and footers are left out, so they aren't repeated down the image. You can turn this off in Settings to keep the window frame.
- **The stitching is exact.** Each new frame is lined up with the last one by matching rows of pixels. The scrollbar is ignored because it moves every time. If a page doesn't scroll pixel-perfectly, a fuzzy matcher takes over.
- **It adapts to the page.** It learns how far one wheel notch scrolls and takes big steps that still overlap safely. Before each grab it waits for smooth scrolling to finish. If it scrolls too far, it backs up and tries again.
- **It knows when to stop.** It stops at the end of the page, when you press **Esc**, or when you move the mouse. It can scroll to the top first, and it has a height limit you can set.
- The progress pill shown during capture never appears in your screenshots.

### After a capture
The image goes straight to your **clipboard** and is saved to your screenshots folder. A Windows notification pops up in the corner with a preview and **Edit** / **Delete** buttons (click the preview itself to edit). It also stays in the notification panel. You can change all of this in Settings, including opening the editor right away instead.

### The editor
The editor (opened from **Edit** in the notification) has these tools:
**arrow, rectangle, ellipse, line, pen, highlighter, text, pixelate/redact, numbered steps, colour picker, crop, trim empty borders.**
It also has unlimited undo/redo (`Ctrl+Z` / `Ctrl+Y`), `Ctrl+C` to copy, `Ctrl+S` to save, and `Ctrl+Shift+S` for Save as (PNG or JPEG). Zoom with `Ctrl+wheel`, pan with `Space+drag` or the middle mouse button, and hold `Shift` for straight lines and perfect squares.
Each tool has a single-letter shortcut (`A` arrow, `R` rectangle, `T` text, `B` pixelate, `C` crop…).
Very tall scrolling captures (30 000 px and more) open instantly because they're shown in tiles.

### In the capture overlay
`Space` captures the whole screen · `Ctrl+A` captures every monitor · arrow keys move the cursor 1 px (hold `Shift` for 10 px) · `Enter` confirms · right-click or `Esc` cancels.

## Settings
Open the main window from the tray, then go to **Settings**. There you can:
- choose what happens after a capture (open the editor, copy, save; any combination)
- set the save folder and the format
- change the hotkeys
- adjust the scrolling-capture behaviour
- turn the magnifier on or off
- choose whether Glimpse starts with Windows

> **Shortcuts:** each action can have any number of them. In Settings click **+ Add** and press the keys. Glimpse warns you right there if a combination clashes with another action, a well-known shortcut or another app. It catches keys with a low-level keyboard hook, so Print Screen works even when Windows or another tool has claimed it.

> **Print Screen doesn't work?** Windows 11 uses Print Screen for the Snipping Tool by default. To free it up, go to *Settings › Accessibility › Keyboard* and turn off **"Use the Print screen key to open screen capture"**, or choose different keys in Glimpse's settings. Glimpse tells you when a hotkey is taken.

## Command line
```
Glimpse.exe                          tray + main window
Glimpse.exe --daemon                 tray only
Glimpse.exe --capture smart|scroll|full|all|last [--delay 3]
Glimpse.exe --edit <image>           open an image in the editor
```

## Building from source
Install [Rust](https://rustup.rs), then run:
```
cargo build --release
```
The exe is written to `target\release\glimpse.exe`. GitHub Actions also builds it on every push to `main` and publishes it as the `latest` release.

**Tech:** pure Win32 (GDI and DWM through the `windows` crate) for the tray, hotkeys, capture overlay and screen grabbing, so these start instantly. The editor and main window use `egui`. Annotations are drawn with `tiny-skia` and `ab_glyph`.

<p align="center"><img src=".github/wiz-mark.svg" width="96" height="96" alt=""></p>
<h1 align="center">FileWiz</h1>
<p align="center">Open folders in tabs, preview files, and stay on the keyboard in this file manager for Windows and Linux.</p>

## Install

**[Download the universal installer for FileWiz (.ewz)](https://github.com/BatchRouter/StartWiz/releases/latest/download/StartWiz-Setup.ewz)**

The download is for Windows 11 x64. For Linux, see [Linux](#linux).

Open the file with [ExeWiz](https://batchrouter.github.io/ExeWiz/). In StartWiz, select FileWiz and choose **Install**. The download requires an internet connection. [Installer SHA-256 checksums](https://github.com/BatchRouter/StartWiz/releases/latest/download/SHA256SUMS)


---

**Windows 11 x64 · v0.1.5 preview**

Run in PowerShell from the folder where you want the preview files.

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $folder = (New-Item -ItemType Directory ('FileWiz-v0.1.5-' + [guid]::NewGuid().ToString('N').Substring(0, 8))).FullName
    $zip = Join-Path $folder 'FileWiz-windows-x64.zip'
    $sums = Join-Path $folder 'SHA256SUMS'
    $release = 'https://github.com/BatchRouter/FileWiz/releases/download/v0.1.5'
    Invoke-WebRequest "$release/FileWiz-windows-x64.zip" -UseBasicParsing -OutFile $zip
    Invoke-WebRequest "$release/SHA256SUMS" -UseBasicParsing -OutFile $sums
    $expected = -split (Select-String -LiteralPath $sums -Pattern 'FileWiz-windows-x64.zip' -SimpleMatch).Line
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected[0]) { throw 'ZIP checksum mismatch' }
    Expand-Archive -LiteralPath $zip -DestinationPath $folder
    & (Join-Path $folder 'FileWiz.exe')
}
```

This is the portable preview. Open FileWiz.exe again from the extracted folder. Double-clicking it starts in your home folder. Favorites and view preferences live in %LOCALAPPDATA%\FileWiz. [Download ZIP](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.5/FileWiz-windows-x64.zip) · [SHA-256 manifest](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.5/SHA256SUMS)

[Website](https://batchrouter.github.io/FileWiz/) · [Downloads](https://github.com/BatchRouter/FileWiz/releases) · [Docs](https://batchrouter.github.io/FileWiz/#quick-start) · [Contribute](CONTRIBUTING.md)

![FileWiz with two open tabs and a selected image in the preview pane](docs/assets/app-preview.png)

Previewing an image in a sample folder.

<a id="run-the-portable-release"></a>

## Quick start

From the extracted folder, open your Downloads directly.

```powershell
.\FileWiz.exe "$env:USERPROFILE\Downloads"
```

Open another tab with **Ctrl+T**. Press **Alt+P** to preview a selected file.

<a id="browse-and-manage-files"></a>

## Features

- Open several folders in tabs with independent Back and Forward history.
- Jump to system places, drives, and pinned folders. Name filters apply to the current folder.
- Sort by name, type, modified date, or size. Use the View menu to show hidden items, use compact rows, or open the preview pane.
- Copy with [CopyWiz](https://github.com/BatchRouter/CopyWiz). A copy that takes a moment shows how far it is, a graph of its speed, the time that is left and the current file, with buttons to pause and stop it. On Windows, the system still does moves, and copies where it has to ask something.
- Preview supported text and image formats. Use cut, paste, rename, and properties through Windows file operations. Moving files to the Recycle Bin and copying dropped items require confirmation.

| Shortcut | Action |
| --- | --- |
| Ctrl+T / Ctrl+W | Open or close a tab |
| Ctrl+N | Open a new FileWiz window |
| Alt+Left / Alt+Right / Alt+Up | Go Back, Forward, or Up |
| Ctrl+L / Ctrl+F | Focus the address bar or filename filter |
| Alt+P | Toggle the preview pane |
| F5 | Refresh the current folder |
| F2 / Ctrl+Shift+N | Rename a selected item or create a folder |
| Delete | Confirm moving the selection to the Recycle Bin |

## Linux

FileWiz builds from the same code on Linux. There is no release download yet, so build it from source.

```sh
cargo build --release --locked
./target/release/filewiz ~/Downloads
```

- **Delete** moves items to the Trash. FileWiz uses `gio trash` when it is installed; without it, only the Trash in your home folder is used. It never deletes permanently.
- A paste or move never replaces a file. A taken name gets a new one.
- Copy, cut and paste work with Nemo, Nautilus and Thunar on X11 and XWayland. In a native Wayland window the file clipboard works only inside that window.
- Files open with their default app through `gio open` or `xdg-open`. A script or program is not run because it is executable.
- Favorites and view preferences live in `~/.config/FileWiz`.

`packaging/linux` holds a desktop entry and icon for packagers.

## Research and benchmarks

The [file operations check](src/ops_probe.rs) exercises names with accented characters, Japanese text and emoji in a temporary directory. It checks that file contents survive the operations. For timing comparisons, use the same source files and destination drive and verify the resulting bytes.

## Build from source

Use Rust 1.92 or newer. On Windows you also need a Windows toolchain and resource compiler.

```powershell
cargo build --release --locked
```

Run `target\release\filewiz.exe` after building.

## The Wiz family

FileWiz browses and manages files. [CopyWiz](https://github.com/BatchRouter/CopyWiz) does the copying, [ShellWiz](https://github.com/BatchRouter/ShellWiz) is the taskbar and the desktop, and [ZipWiz](https://github.com/BatchRouter/ZipWiz) handles archives. Explore the suite on [StartWiz](https://batchrouter.github.io/StartWiz/), read its [DocWiz documentation](https://batchrouter.github.io/DocWiz/), or set up a development workspace with [CoreWiz](https://github.com/BatchRouter/CoreWiz).

## License

FileWiz is an Apache-2.0 project from [BatchRouter](https://batchrouter.com). See [LICENSE](LICENSE) and [NOTICE](NOTICE).

### Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the branch and checks. Use [SECURITY.md](SECURITY.md) for private vulnerability reports.

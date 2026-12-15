<h1><img src=".github/wiz-mark.svg" width="42" height="42" alt=""> FileWiz</h1>

Open folders in tabs, preview files, and stay on the keyboard in this Windows file manager.

## Install

**Windows 11 x64 · v0.1.1 preview**

Run in PowerShell from the folder where you want the preview files.

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $folder = (New-Item -ItemType Directory ('FileWiz-v0.1.1-' + [guid]::NewGuid().ToString('N').Substring(0, 8))).FullName
    $zip = Join-Path $folder 'FileWiz-windows-x64.zip'
    Invoke-WebRequest 'https://github.com/BatchRouter/FileWiz/releases/download/v0.1.1/FileWiz-windows-x64.zip' -UseBasicParsing -OutFile $zip
    $expected = '6c828f9e4d874861aff15696e0f6f8d96fa3225eb56f17645bb3eefa077335e7'
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) { throw 'ZIP checksum mismatch' }
    Expand-Archive -LiteralPath $zip -DestinationPath $folder
    & (Join-Path $folder 'FileWiz.exe')
}
```

This is the portable preview. Open FileWiz.exe again from the extracted folder. Double-clicking it starts in your home folder. Favorites and view preferences live in %LOCALAPPDATA%\FileWiz. [Download ZIP](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.1/FileWiz-windows-x64.zip) · [SHA-256 manifest](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.1/SHA256SUMS)

[Website](https://batchrouter.github.io/FileWiz/) · [Downloads](https://github.com/BatchRouter/FileWiz/releases) · [Docs](https://batchrouter.github.io/FileWiz/#quick-start) · [Contribute](CONTRIBUTING.md)

![Tabbed folders with a sortable file list and a document preview](docs/assets/app-preview.svg)

Illustrated preview of FileWiz’s tabs and preview pane.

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
- Jump to Windows places, drives, and pinned folders. Name filters apply to the current folder.
- Sort by name, type, modified date, or size. Use the View menu to show hidden items, use compact rows, or open the preview pane.
- Preview supported text and image formats. Use copy, cut, paste, rename, and properties through Windows file operations. Moving files to the Recycle Bin and copying dropped items require confirmation.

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

## Build from source

Use Rust 1.92 or newer with a Windows toolchain and resource compiler.

```powershell
cargo build --release --locked
```

Run `target\release\filewiz.exe` after building.

FileWiz is an Apache-2.0 project from [BatchRouter](https://batchrouter.com). See [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the branch and checks. Use [SECURITY.md](SECURITY.md) for private vulnerability reports.

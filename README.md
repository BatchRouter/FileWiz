<p align="center"><img src=".github/wiz-mark.svg" width="96" height="96" alt=""></p>
<h1 align="center">FileWiz</h1>
<p align="center">Open folders in tabs, preview files, and stay on the keyboard in this Windows file manager.</p>

## Install

**[Download the universal installer for FileWiz (.ewz)](https://github.com/BatchRouter/StartWiz/releases/latest/download/FileWiz-Setup.ewz)**

Windows 11 x64 only.

Open the file with [ExeWiz](https://github.com/BatchRouter/ExeWiz). StartWiz opens with FileWiz selected and downloads it over the internet after you confirm. [Installer SHA-256 checksums](https://github.com/BatchRouter/StartWiz/releases/latest/download/SHA256SUMS)

[Download offline app (.ewz)](https://github.com/BatchRouter/StartWiz/releases/download/v0.3.0/FileWiz.ewz). Run the downloaded app with [ExeWiz 0.5.0](https://batchrouter.github.io/ExeWiz/#download). [Offline app SHA-256](https://github.com/BatchRouter/StartWiz/releases/download/v0.3.0/SHA256SUMS)

---

**Windows 11 x64 · v0.1.3 preview**

Run in PowerShell from the folder where you want the preview files.

```powershell
& {
    $ErrorActionPreference = 'Stop'
    $folder = (New-Item -ItemType Directory ('FileWiz-v0.1.3-' + [guid]::NewGuid().ToString('N').Substring(0, 8))).FullName
    $zip = Join-Path $folder 'FileWiz-windows-x64.zip'
    Invoke-WebRequest 'https://github.com/BatchRouter/FileWiz/releases/download/v0.1.3/FileWiz-windows-x64.zip' -UseBasicParsing -OutFile $zip
    $expected = 'daabdf2a3b86cc2f9bf72ae900a0b8cf927aee90c7ffc27399b0708c7f4f69a4'
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) { throw 'ZIP checksum mismatch' }
    Expand-Archive -LiteralPath $zip -DestinationPath $folder
    & (Join-Path $folder 'FileWiz.exe')
}
```

This is the portable preview. Open FileWiz.exe again from the extracted folder. Double-clicking it starts in your home folder. Favorites and view preferences live in %LOCALAPPDATA%\FileWiz. [Download ZIP](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.3/FileWiz-windows-x64.zip) · [SHA-256 manifest](https://github.com/BatchRouter/FileWiz/releases/download/v0.1.3/SHA256SUMS)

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

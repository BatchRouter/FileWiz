<p align="center"><img src=".github/wiz-mark.svg" width="96" height="96" alt=""></p>
<h1 align="center">FileWiz</h1>
<p align="center">Open folders in tabs, preview files, and stay on the keyboard in this file manager for Windows and Linux.</p>

## Install

**[Download the universal installer for FileWiz (.ewz)](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/FileWiz-Setup.ewz)**

FileWiz runs on Windows 11 (x64 and ARM64) and [Linux x64](#linux).

Open the file with [ExeWiz](https://batchrouter.github.io/ExeWiz/) and choose **Install**. You can also find FileWiz in [StoreWiz](https://batchrouter.github.io/StoreWiz/).

Or run this in PowerShell. It checks the setup against the list of checksums and installs FileWiz for your account.

```powershell
irm https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/install.ps1 | iex
```

### Downloads

| System | Installer | Without installing |
| --- | --- | --- |
| Windows 11 x64 and ARM64, Linux x64, with [ExeWiz](https://github.com/BatchRouter/ExeWiz) | [FileWiz-Setup.ewz](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/FileWiz-Setup.ewz) |  |
| Windows x64 | [Setup](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/filewiz-windows-x64-setup.exe) | [ZIP](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/FileWiz-windows-x64.zip) |
| Windows ARM64 | [Setup](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/filewiz-windows-arm64-setup.exe) | [ZIP](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/FileWiz-windows-arm64.zip) |

The ZIP runs without installing. Extract all files and open `filewiz.exe`. Compare a file with [SHA256SUMS](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/SHA256SUMS) before you open it. The programs are not signed by Microsoft, so SmartScreen can warn about them.

Double-clicking FileWiz starts in your home folder. Favorites and view preferences live in %LOCALAPPDATA%\FileWiz.

For Linux packages and portable downloads, see [Linux](#linux).

[Website](https://batchrouter.github.io/FileWiz/) · [Downloads](https://github.com/BatchRouter/FileWiz/releases) · [Docs](https://batchrouter.github.io/FileWiz/#quick-start) · [Contribute](CONTRIBUTING.md)

![FileWiz with two open tabs and a selected image in the preview pane](docs/assets/app-preview.png)

Previewing an image in a sample folder.

<a id="run-the-portable-release"></a>

## Quick start

Open FileWiz from the Start menu. From PowerShell, you can open a folder directly.

```powershell
& "$env:LOCALAPPDATA\Programs\FileWiz\filewiz.exe" "$env:USERPROFILE\Downloads"
```

Open another tab with **Ctrl+T**. Press **Alt+P** to preview a selected file.

<a id="browse-and-manage-files"></a>

## Browsing folders

FileWiz includes [ContextWiz 0.2.3](https://github.com/BatchRouter/ContextWiz/tree/5dcff3f244f187f0c169101965073183ebe2a810). You can use FileWiz on its own or save a menu profile in ContextWiz Studio to customize available file actions. Right-click a real file or folder to see FileWiz commands and the native actions available to that selection. On Windows choose **More actions** for Shell extensions. On Linux the menu discovers GIO applications and compatible KDE service actions.

- Click a breadcrumb to jump up, or click the current folder to edit its path. Drag the sidebar divider to resize it and double-click to reset. Expand folders with the arrows. Drive bars show used space, with free space alongside. Right-click favorites to reorder, rename or color them.
- Use **Network folders** to browse an SMB host or connect to a share. FileWiz uses your desktop session and keeps recently used paths locally. Pause or clear the recent list from its menu. Eject a removable drive through its menu and wait for the OS to confirm.
- In **View**, enable dual panes, thumbnail view, column customization, startup tab restoration or per-folder layouts. Drag a column edge to resize it. Drag on empty space to select a group. Ctrl+wheel changes thumbnail size. JPEG and PNG thumbnails are limited to bounded image sizes.
- Drag files to folders, tabs, breadcrumbs or the other pane. Check the destination before confirming the copy. Up to four independent drop copies can run at once. Windows also supports dragging selected paths to other apps as copies.
- Search this folder recursively or query an existing SearchWiz or FindWiz index. Folder sizes are logical totals and can skip inaccessible items and links. The tools menu can open SpaceWiz and TermWiz when available.
- Assign a color and label to a selection, then filter with `#label` or `#label invoice`. Tags are stored by path in the FileWiz profile. Renames outside FileWiz can leave tags behind.

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+P | Search commands and recent locations |
| Ctrl+Shift+S / F6 | Toggle dual panes or change focus |
| Ctrl+L / Alt+D | Edit the path, then Enter to navigate or Esc to cancel |
| F3 | Search files |
| Ctrl+Shift+T | Tag selection |
| F2 with several items | Preview a batch rename |
| Ctrl+Z | Review undo for a tracked rename or a new empty folder |
| Ctrl+J | Review transfers in this window |

## Features

- To hide or restore the outlines around settings groups in FileWiz, change **Show settings borders** in [ShellWiz](https://batchrouter.github.io/ShellWiz/) under **Themes**.

- Open several folders in tabs with independent Back and Forward history.
- Jump to system places, drives, and pinned folders. Name filters apply to the current folder.
- Sort by name, type, modified date, or size. Open the preview pane from the View menu, and show hidden items or compact rows in Settings.
- Press **Space** for quick look, a large view of the selected item over the list. The arrow keys go to the next and the previous item, or through the selected ones. **Enter** opens the item, and **Space** or **Esc** closes the view. It shows PNG and JPEG pictures, text, how many items a folder holds, and the name, type, size and date of everything else.
- Copy with [CopyWiz](https://github.com/BatchRouter/CopyWiz). A copy that takes a moment shows how far it is, a graph of its speed, the time that is left and the current file, with buttons to pause and stop it. On Windows, the system still does moves, and copies where it has to ask something. Stopping a copy in FileWiz keeps the files already copied and cancels pending items before Windows takes over.
- With [ZipWiz](https://github.com/BatchRouter/ZipWiz) installed, archives open like folders. See [Archives](#archives).
- **Used by…** names the programs that have a file or a folder open, and can ask one of them to close.
- Preview supported text and image formats. Use cut, paste, rename, and properties through Windows file operations. Moving files to the Recycle Bin and copying dropped items require confirmation.

| Shortcut | Action |
| --- | --- |
| Ctrl+T / Ctrl+W | Open or close a tab |
| Ctrl+N | Open a new FileWiz window |
| Alt+Left / Alt+Right / Alt+Up | Go Back, Forward, or Up |
| Ctrl+L / Ctrl+F | Focus the address bar or filename filter |
| Alt+P | Toggle the preview pane |
| Space | Open or close quick look |
| Page Up / Page Down | Scroll text or turn PDF pages in quick look |
| Ctrl+Enter | Open a picture or PDF in the viewer |
| F5 | Refresh the current folder |
| F2 / Ctrl+Shift+N | Rename a selected item or create a folder |
| Delete | Confirm moving the selection to the Recycle Bin |

## Viewer

A window of its own for pictures and PDF files. It opens from **View** in the menu of a file, with **Ctrl+Enter**, or from a command line. **Enter** and a double click still open the app you chose.

```sh
filewiz --view ~/Pictures/photo.jpg
```

It shows PNG and JPEG pictures, turned the way the camera was held, and PDF pages where quick look can show them. The arrows go to the other pictures and PDF files of the folder, in name order. A file deleted or changed by another program is noticed. Turning changes only what you see, never the file.

A picture can be 64 million pixels and 64 MB. At most 4096 pixels of its longer side are kept, for it and for the one before and after, so zooming further than that shows no more detail.

| Shortcut | Action |
| --- | --- |
| Right or Space / Left or Shift+Space | The next or the previous file |
| Home / End | The first or the last file |
| + / - or Ctrl and the wheel | Zoom |
| 0 / 1 | Fit the window, or the real size. A double click changes between them |
| Up / Down, Ctrl+Left / Ctrl+Right, or drag | Move a picture larger than the window |
| Page Up / Page Down | Turn PDF pages |
| R / Shift+R | Turn right or left |
| F or F11 / Esc | Full screen. Esc leaves it, then closes the window |
| Ctrl+E | Show the folder |
| Delete | Move to the Trash, after a question |

## Archives

FileWiz uses the `zwz` command of [ZipWiz](https://github.com/BatchRouter/ZipWiz) when it is on `PATH`, and on Windows also where the ZipWiz setup puts it. Without it, archives open in their own app as before.

- **Enter** or a double click opens a ZIP, 7z, TAR, RAR or ZWZ archive like a folder. **Back** and **Up** leave it. You can look and take out, and nothing in the archive can be changed. RAR also needs 7-Zip, as in ZipWiz.
- A file inside opens from a private read-only copy, which is removed when FileWiz closes. Quick look shows pictures and text the same way.
- The menu of an archive has **Extract here**, **Extract to** a folder named like it and **Extract to…**. The menu of any selection has **Compress to a ZIP**. A long job shows how far it is and has a button to stop it.
- Nothing is written over. A taken name gets a new one.
- A locked archive asks for its password, which goes to `zwz` through its standard input and is only kept in memory.
- An archive with names that lead out of it, or with links, is not opened.

## Which program is using a file

**Used by…** in the menu of one item, and a refusal from the system because something is in use, name the programs that have the item or anything in it open. **Ask it to close** is a polite request, after a question, and never ends a program by force. Programs of other people cannot be seen. On Windows, a program that only has a folder as its current folder is not found.

## Linux

Version 0.3.3 includes packages for Linux x64.

| System | Installer | Without installing |
| --- | --- | --- |
| Linux x64 | [DEB](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/filewiz-linux-x64.deb), [RPM](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/filewiz-linux-x64.rpm) | [AppImage](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/filewiz-linux-x64.AppImage), [tar.gz](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/FileWiz-linux-x64.tar.gz) |

The [Linux installer script](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/install.sh) checks the download against [SHA256SUMS](https://github.com/BatchRouter/FileWiz/releases/download/v0.3.3/SHA256SUMS) before installing it for your account.

To build FileWiz from source on Linux, run these commands.

```sh
cargo build --release --locked
./target/release/filewiz ~/Downloads
```

- **Delete** moves items to the Trash. FileWiz uses `gio trash` when it is installed; without it, only the Trash in your home folder is used.
- **Trash** in the sidebar lists what was deleted from your home folder and from other drives, where each item was, and when it was deleted. **Put back** returns an item, makes its old folder again if needed, and never replaces a file.
- Nothing is deleted permanently except with **Delete forever** or **Empty the trash** in the Trash. Both ask first.
- `filewiz trash:///` opens the Trash, so programs that show it can open FileWiz.
- Quick look shows PDF pages with `pdftoppm` and a picture of a video with `ffmpegthumbnailer` or `totem-video-thumbnailer`, if they are installed. It shows the length of WAV and FLAC files. Nothing plays by itself.
- A paste or move never replaces a file. A taken name gets a new one.
- Copy, cut and paste work with Nemo, Nautilus and Thunar on X11 and XWayland. In a native Wayland window the file clipboard works only inside that window.
- Files open with their default app through `gio open` or `xdg-open`. A script or program is not run because it is executable.
- Favorites and view preferences live in `~/.config/FileWiz`.

`packaging/linux/share/applications` holds both desktop entries. BuildWiz installs the icon from `assets/filewiz.svg`. `filewiz-view.desktop` offers the viewer for pictures and PDF files without showing it in the app menu or making it the default. Install it next to `com.batchrouter.FileWiz.desktop`.

### Open and save window for other apps

`filewiz --choose` reads one request as a line of JSON from standard input, shows a window to open or save files and writes the answer as JSON to standard output, `null` when it was cancelled. [ShellWiz](https://github.com/BatchRouter/ShellWiz) shows it for other apps through the desktop portal. The request and the answer are in `src/choose/request.rs`.

## Research and benchmarks

The [file operations check](src/ops_probe.rs) exercises names with accented characters, Japanese text and emoji in a temporary directory. It checks that file contents survive the operations. For timing comparisons, use the same source files and destination drive and verify the resulting bytes.

## Build from source

Use Rust 1.92 or newer. On Windows you also need a Windows toolchain and resource compiler.

```powershell
cargo build --release --locked
```

Run `target\release\filewiz.exe` after building.

To see changes in the window while you write them, use [live mode](https://github.com/BatchRouter/CoreWiz/blob/dev/AI/instructions/live.md) from CoreWiz.

## The Wiz family

FileWiz browses and manages files. [CopyWiz](https://github.com/BatchRouter/CopyWiz) does the copying, [ShellWiz](https://github.com/BatchRouter/ShellWiz) is the taskbar and the desktop, and [ZipWiz](https://github.com/BatchRouter/ZipWiz) handles archives. Explore the suite on [StartWiz](https://batchrouter.github.io/StartWiz/), read its [DocWiz documentation](https://batchrouter.github.io/DocWiz/), or set up a development workspace with [CoreWiz](https://github.com/BatchRouter/CoreWiz).

## License

FileWiz is an Apache-2.0 project from [BatchRouter](https://batchrouter.com). See [LICENSE](LICENSE) and [NOTICE](NOTICE).

### Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for the branch and checks. Use [SECURITY.md](SECURITY.md) for private vulnerability reports.

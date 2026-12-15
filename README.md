# FileWiz

FileWiz is a native Windows file manager with tabs, file previews, and familiar keyboard shortcuts. It runs on its own and can also open folders from the ShellWiz desktop.

## Run the portable release

Download a Windows ZIP from [Releases](https://github.com/BatchRouter/FileWiz/releases), extract it, and open `FileWiz.exe`. Double-clicking the executable opens your home folder. To start in a different folder, pass it on the command line.

```powershell
.\FileWiz.exe "$env:USERPROFILE\Downloads"
```

Favorites and view preferences are stored under `%LOCALAPPDATA%\FileWiz`.

## Browse and manage files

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

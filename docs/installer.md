# Setup file

**English** | [한국어](installer.ko.md) | [日本語](installer.ja.md)

This document describes how to build and use the file that installs zacosh on another Windows computer, and what the installation touches on the computer.

## Building

```console
cargo installer
```

It does what `cargo dist` does (`build/zacosh.exe`, `build/bin/`) and creates the setup file `build/zacosh-<version>-setup.exe`. This one file is all you need to move. Its size is the same as `zacosh.exe` (about 5MB).

The setup file is a copy of `zacosh.exe` under a different name. When `zacosh.exe` has `setup` in its own name, it runs as the setup program instead of the shell. The only thing to install is `zacosh.exe` (the tool names are hard links to the same file), and `zacosh.exe` can do that job itself, so no separate bundling or compression tool is needed. It still recognizes itself when a download changes the name to something like `zacosh-0.1.0-setup (1).exe`.

On GitHub, pushing a tag such as `v0.1.9` makes the workflow (`.github/workflows/release.yml`) build the setup file with the same command and attach it, with a SHA-256 file, to that tag's release. It fails if the tag and the version in `Cargo.toml` differ. It runs the tests before building and makes no release if any of them fails. Another workflow (`.github/workflows/ci.yml`) runs format, lint and tests for every commit pushed to `master` and every pull request. GitHub's runners have administrator rights, where the shell starts as `root`, so the tests are run by a standard user created for the run (`.github/scripts/test-as-user.ps1`).

## Installing

Double-click the setup file or run it from a terminal. Administrator rights are not needed.

```
███████╗ █████╗  ██████╗ ██████╗ 
╚══███╔╝██╔══██╗██╔════╝██╔═══██╗
  ███╔╝ ███████║██║     ██║   ██║
 ███╔╝  ██╔══██║██║     ██║   ██║
███████╗██║  ██║╚██████╗╚██████╔╝
╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚═════╝ 
Shell v0.1.28 · setup

  Install to:        C:\Users\name\AppData\Local\Programs\zacosh
  Add to user PATH:  yes
  Windows Terminal:  add a "ZacoShell" profile
  Start menu:        add a shortcut

Press Enter to install, or type n to cancel:
```

If it is already installed, it only updates, without asking: the files in the installed folder are replaced with the new version and the recorded version number is changed. `PATH`, the Windows Terminal profile and the Start menu shortcut stay as chosen at the first installation. The accounts, passwords and installed packages in the root folder (`%LOCALAPPDATA%\zacosh`) stay as well. To install afresh into another folder, give `--dir FOLDER`.

Press Enter to install. When it finishes, type `zacosh` in a new terminal, or choose ZacoShell from the Windows Terminal profile list or the Start menu.

| Option | Meaning |
|---|---|
| `--dir folder` | Folder to install into (default: `%LOCALAPPDATA%\Programs\zacosh`) |
| `--no-path` | Do not add to the user's `PATH` |
| `--no-terminal` | Do not add a profile to Windows Terminal |
| `--no-shortcut` | Do not create a Start menu shortcut |
| `--no-wait` | Do not wait for running programs of the installed version to end |
| `-y`, `--yes` | Install without asking (for use in scripts) |
| `-h`, `--help` | Help |

A `zacosh.exe` you already have does the same thing: `zacosh --install [options]`.

Running the setup file of a new version again installs over the existing one in place (an upgrade). If programs are running from the install folder (open shells, tools, services), setup lists them and waits until all of them have ended before it replaces the files. Pressing Enter while it waits goes on without waiting, and `--no-wait` does not wait at all. It waits with `--yes` too. When there is no one to press Enter (standard input is closed) it waits one minute and then goes on; a script that wants to go on at once adds `--no-wait`. The shell that started the setup file, and what that shell started along with it (`setup | tee`), are not waited for, because they cannot end before setup does. Only processes running from the files setup installs (`zacosh.exe` and those in `bin`) are looked at, and another user's processes cannot be seen and are not waited for. When setup goes on without waiting, a file that is in use is moved aside as something like `zacosh.exe.old0` and the new file is put in its place, and the file moved aside is deleted at the next install or uninstall. A zacosh that was running then keeps running the old version until it exits.

If you install again into a different folder, the previously installed folder is left as it is (it is removed from `PATH`). Delete that folder yourself.

When it starts, the setup file ends a running `sudo` helper (because the helper holds `zacosh.exe` open and the file cannot be replaced). The first `sudo` after installation goes through the Windows elevation prompt again.

## Uninstalling

```console
zacosh --uninstall
```

Or uninstall zacosh from "Installed apps" in Windows Settings. Type `y` to delete (with `--yes` it does not ask).

Only what the installation placed is deleted. If the install folder contains other files that the user put there, those files and the folder remain. The user data the shell uses (`%LOCALAPPDATA%\zacosh`: Linux packages installed with `dnf` and so on) also remains. Delete it yourself if you do not need it.

`zacosh --uninstall` works only when called through the installed file itself. If called through a `zacosh.exe` in a build folder or a download folder, it says "this copy is not the installed one" and deletes nothing.

## What the installation touches

Everything belongs to the current user. Machine-wide settings (`HKEY_LOCAL_MACHINE`, `Program Files`) are not touched.

| Place | Install | Uninstall |
|---|---|---|
| `<install folder>\zacosh.exe` | A copy of the setup file itself | Deleted (even the running copy of itself) |
| `<install folder>\bin\<tool>.exe`, 66 files | Hard links to `zacosh.exe` (copies on a disk where that is not possible). 64 tools plus `sh` and `bash` | Deleted |
| Registry: `Path` in `HKCU\Environment` | The install folder is appended at the end. Left as is if already present. The type of the value (`REG_EXPAND_SZ`) and the other entries are left unchanged | Only the install folder is removed |
| Registry: `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\zacosh` | Listed in "Installed apps" (name, version, folder, uninstall command) | Deleted |
| `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\zacosh\zacosh.json` | Windows Terminal profile fragment. The user's `settings.json` is not touched | Deleted |
| `%LOCALAPPDATA%\Microsoft\Windows Terminal\Fragments\zacosh\zacosh.ico` | Icon of the Windows Terminal profile. Written next to the profile fragment | Deleted |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\ZacoShell.lnk` | Shortcut | Deleted |

The `bin` folder is not put in `PATH`, because the `find.exe` and `sort.exe` there would shadow the Windows commands of the same names. When zacosh starts, it puts that folder at the front of `PATH` only for the programs it launches itself.

When `PATH` is changed, open programs are notified (`WM_SETTINGCHANGE`). Explorer listens for this and gives the new `PATH` to terminals launched afterwards. Terminals that are already open must be reopened.

## How it is made

- The source is in `crates/zacosh-setup`: `domain` (options, editing `PATH`, the shortcut file, the terminal fragment), `application` (install, uninstall), `infrastructure` (files and the registry).
- The shortcut (`.lnk`) is built directly according to the published format (MS-SHLLINK): the header, the shell item list, the link target information, the strings, and the environment variable path block. It was confirmed that Explorer reads and runs the target even with a path that contains Korean characters.
- A running executable cannot simply be deleted. If the file's contents are moved to a stream with a different name and then "delete on close" is set, the name disappears right away and the process runs to the end (`zacosh_win32::io::delete_running`).
- The icon is `crates/zacosh/zacosh.ico` (a green Z and a white cursor on a dark terminal background; seven sizes from 16 to 64 pixels, and 256 pixels). Because it is embedded in `zacosh.exe`, the setup file, the installed `zacosh.exe`, the Start menu shortcut and the "Installed apps" list all show the same icon. The build script (`crates/zacosh/build.rs`) converts the icon file into a resource file (`.res`) and passes it to the linker, so the resource compiler (`rc.exe`) is not needed. To change the image, edit `xtask/icon.py` and regenerate it with `python xtask/icon.py` (it uses only the standard library; it does not run during the build).
- The file is not signed. When a setup file downloaded from the internet is double-clicked, Windows may show an "Unknown publisher" warning (SmartScreen). Removing it requires a code signing certificate.

## What was verified

`crates/zacosh/tests/setup.rs` actually runs the setup file. Folders and the registry are redirected to test locations (`LOCALAPPDATA`, `APPDATA`, `ZACOSH_SETUP_REGISTRY`), so the user's real settings are not touched.

- With no one to ask, it does nothing without `--yes`.
- After install: the file, the tool names, `Path` (appended after the existing entries), the uninstall information, the terminal fragment, the shortcut. The installed copy runs both as the shell and as a tool (`basename.exe`).
- Installing again does not put the folder in `Path` twice.
- `--uninstall` from a copy that is not the installed one is refused.
- After uninstall: everything the installation placed is gone, and files the user put there and the other entries of `Path` are unchanged.
- Install into and uninstall from a folder (`--dir`) whose name contains Korean characters and spaces.

Verified by hand: installing over the existing copy while zacosh and tools are running, and launching the shortcut through the shell (including a Korean path).

Verified against real user settings (2026-12-28, installed on this computer and then uninstalled):

- The "Installed apps" information (name, version, size, uninstall command) is registered, and ZacoShell appears in the Start menu app list (`Get-StartApps`).
- The folder is added to the user `PATH`, and `zacosh.exe` is found and run through the new `PATH`.
- Windows Terminal reads the fragment file: `wt -p ZacoShell` launched the installed `zacosh.exe`.
- After uninstall, the user `PATH` does not differ from before the install by a single character, and the install folder, the shortcut, the fragment file and the registration are gone.

One thing remains after uninstall: Windows Terminal records a profile it read from a fragment as one line (the profile ID and `"source"`) in its own `settings.json`. Windows Terminal wrote this, so uninstall does not touch it. When the fragment file is absent, that profile does not appear in the list.

The profile ID is paired with the name of the fragment folder (`zacosh`). Windows Terminal remembers an ID it has seen once in `state.json`, and if a line with that ID remains in `settings.json` with a different `"source"`, it does not add the new profile to the list. For this reason, on a computer where an installation had been made under the old name (`zbsh`), the profile of versions up to 0.1.4 was not shown. From 0.1.5 a new ID is used (`{a1d78ced-4879-4313-838b-39778bec828d}`). If the name of the fragment folder is ever changed, the ID is changed with it.

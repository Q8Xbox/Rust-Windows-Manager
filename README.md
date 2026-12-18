<p align="center">
  <img src="crates/rwm-app/assets/app-256.png" width="96" alt="">
</p>

<h1 align="center">Rust Windows Manager</h1>

<p align="center">
  A lightweight tool to tune, clean and protect Windows, in a single exe.<br>
  Nothing changes until you review it, and every change is recorded so you can undo it.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20x64-0078D4" alt="Platform: Windows 10 | 11 x64">
  <img src="https://img.shields.io/badge/made%20with-Rust-B7410E" alt="Made with Rust">
  <img src="https://img.shields.io/badge/UI-Slint-2379F4" alt="UI: Slint">
  <img src="https://img.shields.io/badge/version-0.7.4-2E7D32" alt="Version 0.7.4">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-yellow" alt="License: MIT"></a>
  <a href="https://github.com/Q8Xbox/Rust-Windows-Manager/actions/workflows/ci.yml"><img src="https://github.com/Q8Xbox/Rust-Windows-Manager/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

<p align="center">
  <a href="https://github.com/Q8Xbox/Rust-Windows-Manager/releases/latest/download/RustWindowsManager.exe"><b>Download the latest version</b></a>
  &nbsp;·&nbsp; <a href="https://github.com/Q8Xbox/Rust-Windows-Manager/releases">All releases</a>
  &nbsp;·&nbsp; <a href="CHANGELOG.md">Changelog</a>
  &nbsp;·&nbsp; English · <a href="README.ar.md">العربية</a>
</p>

<p align="center">
  <img src="docs/screenshots/en/tweaks.png" width="860" alt="The Speed page with two changes waiting to be applied, and the floating tray at the bottom">
</p>

---

## Why this app

- **No surprises.** Switches don't change anything right away. Changes collect in a floating tray, where you can review each value before and after, then apply them all at once.
- **Everything can be undone.** Each apply is saved in History, and Undo puts the previous values back exactly as they were.
- **Light.** One 16 MB file that opens in under a tenth of a second and uses about 19 MB of its own memory. No background services, no .NET, no installer required. See [Size and speed](#size-and-speed).
- **Doesn't send your data.** No usage tracking and no ads. The only connection is the check for a newer version, and you can turn it off. If the app ever stops on an error, it keeps a short report on your PC, and Home offers to copy it for you to share if you choose.
- **English and Arabic.** The interface starts in English. The button at the top of the sidebar switches the whole app to Arabic, laid out right to left and written for Arabic readers rather than machine-translated. The app remembers your choice.
- **Plain language.** Every tweak says what it does and what it affects.
- **For everyone.** Every control works with the keyboard and is read by Narrator. With a Windows contrast theme on, the app uses its colours. The window fits small screens at 125% and 150% scaling.

## Features

### Tune Windows
101 tweaks in seven categories: speed, File Explorer, taskbar and Start, appearance, privacy, security, and updates. Each tweak shows:

- **A safety level:** safe, advanced, or expert.
- **When it takes effect:** right away, after reopening File Explorer, after signing out, or after a restart.
- **Its current state:** on, at the Windows default, or set to some other value.

### Ready-made profiles
Four profiles that each apply what you need for one goal in a single click:

- **Quieter Windows:** no ads or suggestions.
- **Privacy.**
- **Performance and gaming.**
- **Laptop.**

The first time it opens, the app offers to create a restore point and suggests the profile that suits the PC: Laptop when it has a battery, Performance when it has a dedicated graphics card, and Quieter Windows otherwise. The profile's changes wait in the tray for you to review; nothing is applied until you choose to.

You can export your own settings to a small file and import it on another PC: your tweaks, plus the services and startup apps you turned off, blocked apps, hidden drives and Settings pages, your DNS choice, the Game and Work modes and the weekly cleanup. If a Windows update turns one of your tweaks back, Home tells you and offers to apply it again.

<p align="center">
  <img src="docs/screenshots/en/profiles.png" width="860" alt="Ready-made profiles on Home">
</p>

### Full scan and security check
- **Full scan** on Home, in one press: security, unneeded files, startup programs, system drive space, and tweaks that changed back after you applied them. Each area gets one line and one button. "Fix all" gets the changes ready for review and asks before deleting any file.
- **Security check:**
  - Reads **antivirus**, **firewall**, **updates**, **User Account Control** and **SmartScreen** as Windows Security Center sees them, including protection products from other companies.
  - Checks **memory integrity**, **Secure Boot**, **SMB1**, **password storage**, the **Guest account** and **remote access**.
  - If every registered antivirus is turned off, it names them. Leftovers of a removed product can keep Microsoft Defender from turning back on.
- **Fixing:** fixes go through review and History like any other change. What only Windows itself can change opens on its page in Windows Security or Settings. Reading changes nothing and needs no administrator permission.

### System tools
- **System:** processor, memory, drives and graphics card.
- **Processes:** what is running and what it uses, with a way to end a program that stopped responding.
- **Startup apps:** turn off programs that start with Windows without deleting them.
- **Services:** choose when each service starts. Services Windows depends on are locked to protect you.
- **Scheduled tasks:** turn other programs' tasks off or on.
- **Events:** errors and warnings from the last seven days, grouped by source.
- **Disk health and boot time:** each disk's health as Windows reports it. With administrator permission it also shows temperature, wear, hours on and read errors, how long each recent boot took, and which apps, drivers or services slowed it down. Read only. The full scan on Home warns about a disk that needs attention.
- **Devices and drivers:** the devices Device Manager would mark with a problem, what each error code means in plain words and what to try, and drivers from other makers that are more than three years old. Shortcuts open Device Manager and Windows Update's optional updates, and the list can be copied to share. A device turned off in Device Manager has a "Turn on" button (administrator permission), and History can turn it off again. Nothing else on a device is changed. The full scan on Home warns about a device that isn't working.
- **Game and work modes:** one click switches to the power plan you choose and stops the services you pick. Services Windows depends on are never offered. Another click puts the plan back and starts the services again. If the app closes or the PC restarts while a mode is on, Home offers to restore everything. Each mode is saved in History like any other change.

### Cleanup and disk space
- **Cleanup:** temporary files, browser and thumbnail caches, the caches of known apps (VS Code, Discord, Slack, Teams, Steam), update files, Delivery Optimization files, old update and setup logs, error reports and the Recycle Bin, with the size of each category before deleting. An app or browser that is open is skipped.
- **Disk space:** what fills each folder, and the largest files.
- **Duplicate files:** matched byte by byte, not just by name.
- **Uninstall programs and Store apps,** then find what they left behind.
- **Program updates:** the installed programs that have a newer version in winget, Windows' package manager. Update one, or all of them in turn.
- **Windows component store (WinSxS):** analyze and clean it up.
- **Weekly cleanup:** off until you turn it on. A Task Scheduler task runs once a week, only while the PC is idle and not on battery, and cleans temporary files, thumbnails, and shader and browser caches. It never touches the Recycle Bin or memory dumps. "Windows files too" adds Windows' temporary files, old update logs and error reports. That part asks for administrator permission once, and it runs from a copy in Program Files that only administrators can change. Uninstalling the app removes both tasks.

What you delete from Disk space and Duplicate files goes to the Recycle Bin. Personal files and system folders are never touched.

### Repair
- **System file check (SFC)** and **Windows image repair (DISM)**, with progress and what each check found.
- **Disk check (CHKDSK)** while you work, or a full check at the next restart if the disk needs it.
- **Network reset**, **DNS cache flush**, **File Explorer restart** and **icon cache rebuild**.
- **A restore point** in one click, or automatically before applying changes that need administrator permission.

All of these are Windows' own tools with fixed commands, and one repair runs at a time.

### Menus and shortcuts
- The right-click menu, the Win+X menu, the New menu and Send to.
- Start menu shortcuts and Run commands.

You can undo any hide or delete from History.

### Network
- Network adapters and their traffic.
- DNS servers in one click: Cloudflare, Google, Quad9 or AdGuard.
- The HOSTS file and saved Wi-Fi networks.
- The programs connected to the internet right now.

### Protection
- **Activity traces:** recent files, programs you ran, jump lists and folders you opened. See what Windows records, then clear it.
- **Block specific programs** from running.
- **Hide drives** or block opening them.
- **Hide pages** in the Settings app.
- **Find which program** is stopping you from deleting a file.
- **Lock folders and files with a PIN** of 4 to 8 digits. File Explorer and every app are refused until you type the PIN, and nothing in the item is changed or encrypted. A strong lock also asks for administrator permission to open. Right-click a folder or file to lock or open it.
- **Lock a whole drive with a PIN:** File Explorer hides it and won't open it until you type the PIN. A drive encrypted with BitLocker can be locked again with one button, and then it opens only with its BitLocker password or recovery key.

<p align="center">
  <img src="docs/screenshots/en/protection.png" width="860" alt="The Protection page: activity traces (sample data)">
</p>

## How it keeps your PC safe

<p align="center">
  <img src="docs/screenshots/en/review.png" width="860" alt="Reviewing changes before applying them">
</p>

- **Review before writing.** The review window shows each change's registry key, its current value and its new value.
- **History and undo.** Every write keeps the value that was there before, even "not present", and undo puts it back exactly.
- **Administrator rights only when needed.**
  - The app runs with your normal user rights.
  - Anything that needs administrator rights goes through a small helper that starts with a single Windows permission prompt.
  - The helper accepts only targets in the app's built-in catalog, so nothing can ask it to write anything else.
- **One file, several roles.** The window, the command line and the elevated helper are all the same `rwm.exe`, with no extra files.
- **Signed updates.** The app is digitally signed, and it checks every new release before installing it:
  - the release manifest's signature, against the key built into the app,
  - the downloaded file's size and SHA-256 hash,
  - that the version is newer than the copy you have.

  Any file that doesn't match is refused, and your current copy stays as it is.

## Size and speed

Measured with version 0.7.3 on Windows 11 (build 26300), Intel Core i9-12900K. Each figure is the median of five runs after a first, cold one.

| | |
|---|---|
| File size | 16.0 MB, one file |
| From launch to the window on screen | 82 ms (first run 236 ms) |
| Memory of its own (private) | 19 MB |
| Working set, including shared Windows libraries | 54 MB |

Memory stays the same after 20 seconds. Most of the file is the Slint interface toolkit and its text engine, which lays out Arabic and English text itself. To measure on your PC, run `tools\measure\startup.ps1`. It opens the app on a hidden desktop with a temporary data folder, so nothing appears on screen and your settings aren't touched.

## Download and run

1. Download [`RustWindowsManager.exe`](https://github.com/Q8Xbox/Rust-Windows-Manager/releases/latest/download/RustWindowsManager.exe) from the [latest release](https://github.com/Q8Xbox/Rust-Windows-Manager/releases/latest) and run it. No installation is needed. The release lists its SHA-256 in `SHA256SUMS.txt`.
2. **To install:** run `rwm.exe install` once. The app copies itself to `%LOCALAPPDATA%\Programs\Rust Windows Manager`, adds Start menu and desktop shortcuts, and appears in Settings > Installed apps. No administrator rights are needed.
3. **To uninstall:** use Installed apps in Settings. The app asks before removing itself. Changes you applied to Windows stay, and so does their History unless you choose to delete it.
4. History is kept in `%LOCALAPPDATA%\RustWindowsManager`, and crash reports in its `crashes` folder.
5. **Portable copy:** put an empty file named `portable` next to `rwm.exe`. History is then kept in a folder beside it and travels with it on a USB drive.
6. **Updates:** use "Update the app" on the About page, or let the app check once a day.

> The app is signed with the developer's own certificate, not one issued by a commercial authority, so SmartScreen may show a warning the first time you run it. Update security doesn't depend on that: the app trusts only its built-in key.

## Command line

```text
rwm list                          every tweak and its state
rwm apply <id>... / revert <id>   turn tweaks on, or back to the default
rwm history / undo [session]      History and undo
rwm profile apply quiet --dry-run show what a profile would change, without writing
rwm changed                       tweaks something turned back after you applied them
rwm update [check|install]        check for and install updates
rwm install / uninstall           install for your account, and remove
rwm help                          every command
```

## Build from source

Requirements: Windows 10 or 11, [Rust](https://rustup.rs) 1.100 or later, and [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (the C++ workload).

```powershell
git clone https://github.com/Q8Xbox/Rust-Windows-Manager.git
cd Rust-Windows-Manager
cargo build --release -p rwm-app      # target\release\rwm.exe
cargo test --workspace
```

- **Test every tweak:** `tools\sandbox\verify.ps1` runs `rwm verify` inside Windows Sandbox. It applies each tweak, checks it, undoes it, and compares the values with what they were before. It needs the Windows Sandbox feature and doesn't touch your PC.
- **Test on Windows 10:** run `tools\vm\win10.ps1 -Iso <ISO file>` from an elevated PowerShell. It creates a temporary Hyper-V machine with no window and no setup screens, runs `rwm verify` there under a signed-in user, then brings back the report and deletes the machine.
- **Screenshots without opening a window:** `cargo run -p rwm-app --features shots -- --shots <folder> [en]`.
- **Catch layout changes:** `tools\shots\compare.ps1` renders every screen in Arabic and English and compares it with the last accepted set. Changed areas are marked in red in `target\shots\report\report.html`; `-Accept` makes the new set the base. Screens with live data (processes, connections, disks) are listed apart. The pictures show your own PC, so they stay in `target` and aren't committed.

### Repository layout

| Folder | Contents |
|---|---|
| `crates/rwm-core` | Shared types: registry targets, the change journal, the helper protocol, the policy for what may be written, and the update manifest format |
| `crates/rwm-win` | Everything Windows-specific: registry, services, tasks, processes, drives, network, Security Center, downloads and signature checks |
| `crates/rwm-tweaks` | The tweak catalog (`catalog/core.toml`), profiles, and the engine that plans, applies and undoes |
| `crates/rwm-app` | The app: the interface (Slint), the command line, the elevated helper, and updates |
| `docs/` | The design guide and screenshots |
| `tools/` | Windows Sandbox and Windows 10 tests, and the release script |

**Built with:**
- [Rust](https://www.rust-lang.org).
- [Slint](https://slint.dev), drawn natively, with no WebView or browser.
- Microsoft's [`windows`](https://github.com/microsoft/windows-rs) crate for the system APIs.
- The [IBM Plex Sans Arabic](https://github.com/IBM/plex) font.

## Developer

**Fahad S. Aldhafeeri** ([@fahadsaldaferi](https://www.instagram.com/fahadsaldaferi/) on Instagram).

## License

Licensed under the [MIT License](LICENSE). © 2026 Fahad S. Aldhafeeri.

- You may use, copy, change, publish and sell the code, as long as the license text and the copyright holder's name stay with every copy.
- The software is provided "as is", without any warranty.
- The IBM Plex Sans Arabic font is licensed under the [SIL Open Font License](crates/rwm-app/ui/fonts/OFL.txt).
- Windows is a trademark of Microsoft. This app is not affiliated with Microsoft.
- Change your system settings at your own risk. The app records what it changes so you can undo it, but it is not a substitute for a backup.

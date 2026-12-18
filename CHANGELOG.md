# Changelog

Every release of Rust Windows Manager. Downloads are on the [Releases](https://github.com/Q8Xbox/Rust-Windows-Manager/releases) page.

## 0.7.5 (2026-12-18)

### Added
- **Turn on a device:** on the Devices page, a device turned off in Device Manager (code 22) has a "Turn on" button. It asks for administrator permission once, and the change is kept in History, where undoing it turns the device off again.

### Fixed
- After an update, the copy it set aside (`rwm.exe.old`) is deleted the next time the app opens, instead of staying until the following update.

## 0.7.4 (2026-12-18)

### Added
- **Devices and drivers:** a new page lists the devices Device Manager would mark with a problem, says what each error code means (10, 28, 43 and the rest) and what to try, and lists drivers from other makers for graphics, network, sound, Bluetooth, cameras and storage that are more than three years old. It opens Device Manager or the optional updates in Windows Update, and copies the list to share. Read only. The full scan on Home now has a Devices row, and `rwm devices [all]` prints the same list.
- **Welcome screen:** the first time the app opens, it offers a restore point now and before each apply that needs administrator permission, and suggests a ready-made profile for the PC: Laptop battery when it has a battery, Performance and games when it has a dedicated graphics card, and A quieter Windows otherwise. The profile's changes wait in the tray for review; nothing is applied from this screen.
- **Accessibility:**
  - Every control can be reached and used with the keyboard (Tab, Space and Enter): the sidebar, category cards, filters, column headings, list rows, choices and icon buttons, with a visible focus ring.
  - Narrator reads each control's role, name and state, including the description of each switch, the selected row and whether an event is expanded. Messages in the tray are announced as they appear.
  - Contrast themes: with one on in Windows, the app uses its colours, and follows the change while open.
  - Small screens: the window opens to fit the screen's work area (a 1366×768 screen at 125% or a 1080p screen at 150%), and can be made smaller than before.
- **Crash reports:** if the app stops on an error, it saves a short report on your PC. The next time it opens, Home tells you and offers "Copy report". Nothing is sent anywhere. The last 10 reports are kept in `%LOCALAPPDATA%\RustWindowsManager\crashes`.

### Changed
- **Settings file:** exporting now also saves the services and startup apps you turned off, blocked apps, hidden drives and Settings pages, your DNS choice, the Game and Work modes and the weekly cleanup. Importing stages them on their pages so you can review them before applying. Older files still import.
- Windows Wi-Fi and Security Center libraries load only when a page needs them.
- The README lists measured startup time and memory, and `tools/measure/startup.ps1` measures them on your PC.

### Fixed
- The tests now pass on GitHub's Windows Server runners.
- Release builds name dependency source files by crate instead of by the folders of the PC that built them.

## 0.7.3 (2026-12-18)

### Added
- **Folder lock:** lock folders and files with a PIN of 4 to 8 digits, from the app or by right-clicking them. File Explorer and every app are refused until you type the PIN. Nothing in the item is changed or encrypted.
- **Strong lock:** Administrators become the item's owner, so opening it also asks for administrator permission.
- **Hide it too:** a locked item can also be hidden from File Explorer.
- **Drive lock:** File Explorer hides a whole drive and won't open it until you type the PIN.
- **BitLocker:** lock an encrypted drive again with one button, and open it with its BitLocker password.
- **Forgot your PIN?** confirm it's you with Windows Hello or administrator permission, then choose a new PIN.

### Changed
- The Protection page leaves drives locked with a PIN alone.
- Uninstalling is refused while something is still locked, so nothing stays locked with no app to open it.

## 0.7.2 (2026-12-18)

### Added
- **Disk health and boot time:** each disk's health, and with administrator permission its temperature and wear, plus how long boots take and what slowed them.
- **Program updates through winget** on the Apps page: update one program or all of them.
- **New cleanup categories:** known app caches, Delivery Optimization files and old update logs.

### Changed
- The full scan warns about a disk that needs attention.

## 0.7.1 (2026-12-18)

### Added
- **Security check:** antivirus, firewall, updates, UAC, SmartScreen and more, with fixes you review before they're applied.
- **Full scan on Home:** security, unneeded files, startup apps, disk space and your tweaks, with Fix all.
- **Game and work modes:** switch the power plan and stop the services you choose, then put everything back with one click.
- **Weekly cleanup** (optional) through Task Scheduler while the PC is idle.

### Changed
- The interface starts in English, and the language button remembers your choice.
- The sidebar and every page show when there is more below.

## 0.7.0 (2026-12-17)

### Added
- **Full English interface**, with a button at the top of the sidebar to switch between English and Arabic.
- **Repair page:** check system files, repair the Windows image, check the disk, reset the network, clear the DNS cache, restart File Explorer and rebuild the icon cache.
- **Restore points:** create one with a click, or automatically before applying changes that need administrator permission.
- **One-click cleanup** on Home.

### Fixed
- Long buttons and text no longer run past the edge of the page.

## 0.6.1 (2026-12-17)

### Added
- `rwm install` installs the app for your account, with Start menu and desktop shortcuts.
- The app appears in Settings > Installed apps and can be uninstalled from there. Uninstalling asks first and keeps your changes to Windows and their History unless you choose to delete it.
- "Update the app" button and the developer's name on the About page.

## 0.6.0 (2026-12-17)

First public release.

- 101 tweaks in seven categories, each with a safety level, a plain explanation and the exact values it changes.
- Ready-made profiles: a quieter Windows, privacy, performance and gaming, and laptops.
- Export your settings to a file and import them on another PC.
- Home tells you when something turns one of your tweaks back.
- Signed automatic updates: only a release signed with the app's own key is installed.

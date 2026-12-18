# Security policy

Rust Windows Manager changes Windows settings, and some of its work runs with administrator rights. Security reports are welcome and taken seriously.

## Supported versions

Only the [latest release](https://github.com/Q8Xbox/Rust-Windows-Manager/releases/latest) gets fixes. Update from the About page, or download the latest release.

## Reporting a vulnerability

Please **don't open a public issue** for a security problem.

Report it privately instead: on this repository's **Security** tab, choose **Report a vulnerability**. Only the maintainer can see the report.

Include:
- the app version (About page, or `rwm --version`) and your Windows version (`winver`)
- what an attacker could do, and what they need first (a standard account, physical access, a file they get you to open)
- the steps to reproduce it

You'll get a reply in the report. Once a fix is released, the report can be made public, with credit to you if you want it.

## What matters most

- **The elevated helper.** Work that needs administrator rights runs in a separate helper started through UAC. It accepts only fixed requests over a local pipe and checks each one itself (registry values from the built-in catalog, cleanup categories rather than paths, fixed repair commands). A way to make it write, delete or run something it shouldn't is a vulnerability.
- **Updates.** A downloaded update is installed only if its manifest is signed with the key built into the app and the file matches the manifest's SHA-256. A way around that check is a vulnerability.
- **Folder and drive lock.** The lock is a deny entry in the item's permissions, not encryption, and the app says so. Someone with administrator rights, or with the disk in another PC, getting in is expected. A standard account getting past the lock, or past the PIN's wait after wrong tries, is a vulnerability.

## What isn't a vulnerability

- SmartScreen warning about the download: the app is signed with the developer's own certificate, not one from a commercial authority.
- A tweak doing what its description says, including the tweaks marked "expert".

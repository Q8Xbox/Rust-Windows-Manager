## What and why

<!-- What this changes, and the problem it solves. -->

## Checked

- [ ] `cargo clippy --workspace --all-targets --features rwm-app/shots` has no warnings
- [ ] `cargo test --workspace` passes
- [ ] For changes to Windows settings: `rwm verify` passed in Windows Sandbox (`tools\sandbox\verify.ps1`)
- [ ] For interface changes: screenshots in English and Arabic (`rwm --shots <folder>` and `rwm --shots <folder> en`)

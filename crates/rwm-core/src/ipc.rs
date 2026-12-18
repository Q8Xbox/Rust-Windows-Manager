//! Broker protocol: length-prefixed JSON frames over a byte stream
//! (a named pipe in production, any Read/Write in tests).

use crate::junk::{CleanReport, Junk, JunkSize, StoreReport};
use crate::reg::{RegData, RegTarget};
use crate::repair::{Repair, RepairOutcome, RestorePoint};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u32 = 8;
/// Frames larger than this are rejected (a registry write is a few hundred bytes).
pub const MAX_FRAME: u32 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Hello { version: u32 },
    /// Write (`Some`) or delete (`None`) a value. The broker only accepts
    /// targets that appear in the built-in catalog.
    Write { target: RegTarget, data: Option<RegData> },
    /// Measure machine-wide junk categories (the helper refuses per-user ones).
    Measure { kinds: Vec<Junk> },
    /// Clean machine-wide junk categories. Categories, never paths.
    Clean { kinds: Vec<Junk> },
    /// Analyze the component store with DISM, after cleaning it first when `cleanup`.
    /// Fixed commands: nothing in the request reaches the command line.
    ComponentStore { cleanup: bool },
    /// The password of a saved Wi-Fi network, which Windows reveals to administrators only.
    /// Asked for when the user presses "show password"; never logged or journaled.
    WifiPassword { interface: String, name: String },
    /// Replace the program's own exe with a downloaded release, for a copy in a folder only an
    /// administrator can write. The helper checks the signed manifest, the version and the file
    /// itself again; the path is only read from, never written to.
    InstallUpdate { manifest: String, signature: String, file: String },
    /// Run one repair that needs administrator rights. The helper answers with zero or more
    /// `Progress` frames, then `Repaired`. Fixed commands: nothing in the request reaches the
    /// command line.
    Repair { repair: Repair },
    /// Ask System Restore for a restore point with this description (at most 64 characters).
    RestorePoint { description: String },
    /// Read the disks' health counters and the boot history (read only).
    Health,
    /// Lock a folder or file the user chose: a deny entry for Everyone, and with `strong`
    /// Administrators as its owner. The helper checks the path against `lock::check` itself.
    Lock { path: String, strong: bool, hide: bool },
    /// Take a lock away again: the entry, then the owner (a user's SID) and the attributes.
    Unlock { path: String, kind: crate::lock::Kind, owner: Option<String>, attributes: Option<u32> },
    /// Lock an open BitLocker drive again; `force` takes it from apps that have files open on it.
    /// Never the drive Windows runs from.
    BitLockerLock { letter: char, force: bool },
    Bye,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Response {
    Hello { version: u32, elevated: bool },
    /// The value that was there before the write (`None` = absent).
    Written { before: Option<RegData> },
    Measured { sizes: Vec<(Junk, JunkSize)> },
    Cleaned { report: CleanReport },
    ComponentStore { report: StoreReport },
    /// `None` for an open network.
    Secret { value: Option<String> },
    Updated { version: String },
    /// A long repair is this far along (0–100). More frames follow.
    Progress { percent: u8 },
    Repaired { outcome: RepairOutcome },
    RestorePoint { result: RestorePoint },
    Health { details: crate::health::Details },
    Locked { attributes: u32, owner: Option<String>, volume: u32, file_id: u64 },
    Unlocked,
    /// `Win32_EncryptableVolume.Lock`'s code (0 = locked).
    BitLocker { code: u32 },
    Denied { reason: String },
    Failed { message: String },
}

pub fn write_frame<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    let len = u32::try_from(body.len()).map_err(io::Error::other)?;
    if len > MAX_FRAME {
        return Err(io::Error::other("frame too large"));
    }
    w.write_all(&len.to_le_bytes())?;
    w.write_all(&body)?;
    w.flush()
}

pub fn read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut body = vec![0u8; len as usize];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reg::Hive;

    #[test]
    fn frame_roundtrip() {
        let req = Request::Write {
            target: RegTarget { hive: Hive::LocalMachine, key: "A\\B".into(), value: "C".into() },
            data: Some(RegData::Sz("2000".into())),
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();
        let back: Request = read_frame(&mut buf.as_slice()).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn rejects_huge_frame() {
        let mut buf = (MAX_FRAME + 1).to_le_bytes().to_vec();
        buf.extend_from_slice(b"{}");
        assert!(read_frame::<_, Request>(&mut buf.as_slice()).is_err());
    }
}

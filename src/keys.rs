// Lifted from hushphone (https://github.com/katzenpost/hushphone, src/keys.rs), AGPL-3.0-only,
// with the system keyrings replaced by a passphrase, which a terminal can always ask for.
//! The key that seals the state at rest: 32 random bytes, kept in `state.key` beside the state,
//! wrapped (XChaCha20-Poly1305) with a key derived from the user's passphrase (Argon2id). The
//! state is never kept unsealed: without the key it is not opened.

use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use pigeonhole_protocols::protocols::katzenqt1::client::state_dir::StateDir;
use pigeonhole_protocols::protocols::katzenqt1::client::store::{Options, Store, StoreError};
use pigeonhole_protocols::secret::Secret;
use rand::RngCore;
use zeroize::Zeroizing;

use crate::backend::Keys;

/// Where a key is kept.
pub trait Keeper {
    /// The key kept for the state in `dir`, if there is one.
    fn get(&self, dir: &Path) -> impl Future<Output = Result<Option<Secret>, String>> + Send;
    fn put(&self, dir: &Path, key: &Secret) -> impl Future<Output = Result<(), String>> + Send;
}

/// The key for the state in `dir`, made and kept on first use; or why there is none, for the
/// user. A new key is never made for a state that is already sealed: its key is lost, and the
/// user is told.
pub async fn custody(k: &impl Keeper, dir: &Path) -> Result<Secret, String> {
    // A format from a newer sloth is neither a lost key nor a new state: it is left alone.
    sealed_format(dir)?;
    match k.get(dir).await {
        Ok(Some(key)) => Ok(key),
        Err(e) if is_newer(&e) || is_wrong(&e) => Err(e),
        Ok(None) if sealed(dir) => Err(lost(dir, "there is no state.key for it")),
        Ok(None) => {
            let mut b = Zeroizing::new([0u8; 32]);
            rand::rngs::OsRng.fill_bytes(&mut *b);
            let key = Secret::new(&*b);
            k.put(dir, &key).await.map_err(|e| format!("sloth keeps your chats only encrypted, and no key can be kept for them: {e}."))?;
            Ok(key)
        }
        Err(e) if sealed(dir) => Err(lost(dir, &e)),
        Err(e) => Err(format!("sloth keeps your chats only encrypted, and their key can't be had: {e}.")),
    }
}

/// The key the state in `dir` is sealed with, as `keys` says it is kept; `None` only for tests.
pub async fn open(keys: &Keys, dir: &Path) -> Result<Option<Secret>, String> {
    match keys {
        Keys::None => Ok(None),
        Keys::Given(k) => sealed_format(dir).map(|()| Some(k.clone())),
        Keys::Passphrase(p) => custody(&Passphrase(p.clone()), dir).await.map(Some),
    }
}

/// Why a file in a format from a newer sloth is not opened.
pub fn newer(what: &str) -> String {
    format!("{what} was written by a newer sloth; install that version or a later one to open it. Nothing was changed")
}

pub fn is_newer(why: &str) -> bool {
    why.contains("written by a newer sloth")
}

/// Why the key could not be unwrapped with the passphrase given.
pub const WRONG: &str = "That passphrase does not open your chats";

pub fn is_wrong(why: &str) -> bool {
    why.starts_with(WRONG)
}

/// How pigeonhole_protocols' sealed files start: this, then their format's version, and both are
/// authenticated as associated data. Version 1 is the one known.
const SEALED_PREFIX: &[u8] = b"PHSTATE";

/// Whether sloth knows the format of a sealed file that starts with `kept`; one not sealed
/// at all is from before the state was sealed, and is sealed in place by [`seal_existing`].
pub fn check_sealed(kept: &[u8], what: &str) -> Result<(), String> {
    match kept.strip_prefix(SEALED_PREFIX) {
        Some(rest) if !rest.starts_with(b"1") => Err(newer(what)),
        _ => Ok(()),
    }
}

/// The format of the state's database, `state.sealed`, before any key is asked for.
fn sealed_format(dir: &Path) -> Result<(), String> {
    use std::io::Read;
    let mut head = [0u8; 8];
    let n = match std::fs::File::open(dir.join("state.sealed")) {
        Ok(f) => f.take(8).read(&mut head).map_err(|e| e.to_string())?,
        Err(_) => 0,
    };
    check_sealed(&head[..n], "Your chats' state")
}

fn lost(dir: &Path, why: &str) -> String {
    format!(
        "Your chats are sealed, but their key can't be had: {why}. If it is gone for good, move {} aside to start over without them.",
        dir.display()
    )
}

fn sealed(dir: &Path) -> bool {
    dir.join("state.sealed").exists()
}

/// Whether there is a state in `dir` yet, sealed or kept: on the first start there is none.
pub fn exists(dir: &Path) -> bool {
    sealed(dir) || key_file(dir).exists()
}

/// The state directory `dir`, made if it is not there, open, for pigeonhole_protocols to reach
/// every file of the state through: in a sandbox that refuses paths too, through the
/// directories held for it ([`crate::held`]).
pub fn state_dir(dir: &Path) -> std::io::Result<StateDir> {
    StateDir::from_fd(crate::held::open_dir(dir)?)
}

/// [`open`], with the state directory held open as `held`: its files are read through it, so
/// that it works in a sandbox that refuses paths. `dir` is where it is, for the key file.
pub async fn open_in(keys: &Keys, dir: &Path, held: &StateDir) -> Result<Option<Secret>, String> {
    match keys {
        Keys::Given(k) => {
            use std::io::Read;
            let mut head = [0u8; 8];
            let n = match read_only(held, c"state.sealed") {
                Ok(f) => f.take(8).read(&mut head).map_err(|e| e.to_string())?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e.to_string()),
            };
            check_sealed(&head[..n], "Your chats' state").map(|()| Some(k.clone()))
        }
        _ => open(keys, dir).await,
    }
}

/// The file `name` in the directory `dir`, open to read only; a symlink is refused.
fn read_only(dir: &StateDir, name: &std::ffi::CStr) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsFd, AsRawFd, FromRawFd};
    // SAFETY: a descriptor of the held directory and a NUL-terminated name; the new
    // descriptor is ours.
    let fd = unsafe { libc::openat(dir.as_fd().as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// [`seal_existing`], with the state directory held open.
pub fn seal_existing_in(dir: &StateDir, key: &Secret) -> Result<(), String> {
    match Store::open_dir(dir.clone(), Options { no_sync: false, key: Some(key.clone()) }) {
        Ok(_) => Ok(()),
        Err(StoreError::Unsealed) => Store::reseal_dir(dir, key.clone()).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Seal the state in `dir` with `key` if it is not sealed yet, or not all of it: in place, as
/// one sealed file and each file beside it sealed whole, with the unsealed database wiped.
pub fn seal_existing(dir: &Path, key: &Secret) -> Result<(), String> {
    match Store::open(dir, Options { no_sync: false, key: Some(key.clone()) }) {
        Ok(_) => Ok(()),
        Err(StoreError::Unsealed) => Store::reseal(dir, key.clone()).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// `state.key`, beside the state directory `dir`.
pub fn key_file(dir: &Path) -> PathBuf {
    dir.with_extension("key")
}

/// How `state.key` starts: this and [`KEY_VERSION`], authenticated as associated data; then the
/// Argon2id salt, the nonce and the wrapped key.
const KEY_MAGIC: &[u8; 5] = b"SLKEY";
const KEY_VERSION: u8 = 1;
const SALT: usize = 16;
const NONCE: usize = 24;

/// Argon2id at RFC 9106's second recommended setting: 64 MiB, three passes, one lane.
fn kek(passphrase: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// `key` wrapped with `passphrase`, as `state.key` holds it.
pub fn wrap(passphrase: &str, key: &Secret) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; SALT];
    let mut nonce = [0u8; NONCE];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut out = KEY_MAGIC.to_vec();
    out.push(KEY_VERSION);
    let header = out.clone();
    let aead = XChaCha20Poly1305::new((&*kek(passphrase, &salt)?).into());
    let wrapped = aead
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: key, aad: &header })
        .map_err(|_| "the key could not be wrapped".to_string())?;
    out.extend(salt);
    out.extend(nonce);
    out.extend(wrapped);
    Ok(out)
}

/// The key `kept` holds, unwrapped with `passphrase`.
pub fn unwrap(passphrase: &str, kept: &[u8]) -> Result<Secret, String> {
    let rest = kept.strip_prefix(KEY_MAGIC.as_slice()).ok_or("state.key is not a sloth key")?;
    match rest.first() {
        Some(&KEY_VERSION) => {}
        Some(&v) if v > KEY_VERSION => return Err(newer("The state's key")),
        _ => return Err("state.key is in a format sloth does not know".into()),
    }
    let body = &rest[1..];
    if body.len() < SALT + NONCE + 32 + 16 {
        return Err("state.key is cut short".into());
    }
    let (salt, body) = body.split_at(SALT);
    let (nonce, wrapped) = body.split_at(NONCE);
    let aead = XChaCha20Poly1305::new((&*kek(passphrase, salt)?).into());
    let key = Zeroizing::new(
        aead.decrypt(XNonce::from_slice(nonce), Payload { msg: wrapped, aad: &kept[..KEY_MAGIC.len() + 1] })
            .map_err(|_| format!("{WRONG}, or state.key was changed"))?,
    );
    if key.len() != 32 {
        return Err("the kept key is not 32 bytes".into());
    }
    Ok(Secret::new(&key))
}

/// The key wrapped with a passphrase in `state.key`.
pub struct Passphrase(pub Zeroizing<String>);

impl Keeper for Passphrase {
    async fn get(&self, dir: &Path) -> Result<Option<Secret>, String> {
        match std::fs::read(key_file(dir)) {
            Ok(kept) => unwrap(&self.0, &kept).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn put(&self, dir: &Path, key: &Secret) -> Result<(), String> {
        let kept = wrap(&self.0, key)?;
        let path = key_file(dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        use std::io::Write;
        let mut f = o.open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(&kept).and_then(|()| f.sync_all()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    use pigeonhole_protocols::protocols::katzenqt1::engine::{Changes, Chat, Line, State, StepResult};

    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) keys: Mutex<std::collections::HashMap<PathBuf, Vec<u8>>>,
        pub(crate) broken: bool,
    }

    impl Keeper for Fake {
        async fn get(&self, dir: &Path) -> Result<Option<Secret>, String> {
            if self.broken {
                return Err("no keyring".into());
            }
            Ok(self.keys.lock().unwrap().get(dir).map(|k| Secret::new(k)))
        }

        async fn put(&self, dir: &Path, key: &Secret) -> Result<(), String> {
            if self.broken {
                return Err("no keyring".into());
            }
            self.keys.lock().unwrap().insert(dir.into(), key.to_vec());
            Ok(())
        }
    }

    pub(crate) fn block<T>(f: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    const WORDS: &str = "the words of a message";

    /// A state with one group and one line, sealed with `key` if given.
    fn write_state(dir: &Path, key: Option<Secret>) {
        let mut st = Store::open(dir, Options { no_sync: true, key }).unwrap();
        let state = State {
            me: "alice".into(),
            chats: vec![Chat { id: "g".into(), name: "friends".into(), log: vec![Line { text: WORDS.into(), ..Line::default() }], ..Chat::default() }],
        };
        let changes = Changes {
            chats: BTreeSet::from(["g".to_string()]),
            lines: BTreeMap::from([("g".to_string(), BTreeSet::from([0]))]),
            ..Changes::default()
        };
        st.commit(&state, &StepResult { changes, ..StepResult::default() }).unwrap();
    }

    fn holds(dir: &Path, needle: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            let p = e.path();
            if p.is_dir() { holds(&p, needle) } else { std::fs::read(&p).unwrap().windows(needle.len()).any(|w| w == needle) }
        })
    }

    #[test]
    fn a_wrapped_key_opens_with_its_passphrase_only() {
        let key = Secret::new(&[7; 32]);
        let kept = wrap("correct horse", &key).unwrap();
        assert!(kept.starts_with(b"SLKEY\x01"));
        assert!(!kept.windows(32).any(|w| w == [7; 32]), "the key is not kept in the clear");
        assert_eq!(unwrap("correct horse", &kept).unwrap(), key);
        assert!(is_wrong(&unwrap("battery staple", &kept).unwrap_err()));
        let mut changed = kept.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(is_wrong(&unwrap("correct horse", &changed).unwrap_err()));
        let mut v2 = kept.clone();
        v2[5] = 2;
        assert!(is_newer(&unwrap("correct horse", &v2).unwrap_err()));
        assert!(unwrap("x", b"SLKEY\x01short").is_err() && unwrap("x", b"junk").is_err());
    }

    #[test]
    fn the_passphrase_keeper_makes_a_key_once_and_refuses_another_passphrase() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("state");
        let a = block(open(&Keys::Passphrase(Zeroizing::new("pass".into())), &dir)).unwrap().unwrap();
        assert!(key_file(&dir).exists() && exists(&dir));
        let b = block(open(&Keys::Passphrase(Zeroizing::new("pass".into())), &dir)).unwrap().unwrap();
        assert_eq!(a, b);
        let why = block(open(&Keys::Passphrase(Zeroizing::new("other".into())), &dir)).unwrap_err();
        assert!(is_wrong(&why), "{why}");
        assert_eq!(block(open(&Keys::Passphrase(Zeroizing::new("pass".into())), &dir)).unwrap().unwrap(), a, "a wrong one changes nothing");
    }

    #[test]
    fn a_sealed_file_is_known_by_its_version() {
        assert!(check_sealed(b"PHSTATE1...", "x").is_ok());
        assert!(check_sealed(b"plain redb", "x").is_ok(), "unsealed: sealed in place");
        assert!(is_newer(&check_sealed(b"PHSTATE2...", "x").unwrap_err()));
    }

    /// A state from a newer sloth is not opened, not taken for one whose key is lost, and
    /// nothing in it changes.
    #[test]
    fn a_newer_state_is_left_alone() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("state");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.sealed"), b"PHSTATE2 from the future").unwrap();
        let k = Fake::default();
        let why = block(custody(&k, &dir)).unwrap_err();
        assert!(is_newer(&why) && !why.contains("can't be had"), "{why}");
        assert!(k.keys.lock().unwrap().is_empty(), "no key is made for it");
        assert_eq!(std::fs::read(dir.join("state.sealed")).unwrap(), b"PHSTATE2 from the future");
    }

    #[test]
    fn without_a_keeper_the_state_is_not_opened() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("state");
        let k = Fake { broken: true, ..Fake::default() };
        let why = block(custody(&k, &dir)).unwrap_err();
        assert!(why.contains("only encrypted"), "{why}");
        assert!(!dir.exists());
    }

    #[test]
    fn a_sealed_state_without_its_key_is_lost_and_no_key_is_made() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("state");
        write_state(&dir, Some(Secret::new(&[1; 32])));
        let k = Fake::default();
        assert!(block(custody(&k, &dir)).unwrap_err().contains("sealed, but their key"));
        assert!(k.keys.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unsealed_state_is_sealed_in_place() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("state");
        write_state(&dir, None);
        assert!(holds(&dir, WORDS.as_bytes()));
        let key = Secret::new(&[1; 32]);
        seal_existing(&dir, &key).unwrap();
        assert!(!holds(base.path(), WORDS.as_bytes()));
        let mut st = Store::open(&dir, Options { no_sync: true, key: Some(key.clone()) }).unwrap();
        assert_eq!(st.load("bob").unwrap().chats[0].log[0].text, WORDS);
        drop(st);
        seal_existing(&dir, &key).unwrap();
    }
}

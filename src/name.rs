//! Your name in groups: the name sloth mints into its vouchers and introduces itself with. The
//! engine keeps it in the state, but writes it there only along with a change to a group, and
//! takes the name it is opened with only while none is kept; so sloth keeps it itself, as soon as
//! it is given, rather than giving it on every start.

use std::collections::BTreeSet;
use std::path::Path;

use pigeonhole_protocols::protocols::katzenqt1::client::store::{Options, Store};
use pigeonhole_protocols::protocols::katzenqt1::engine::StepResult;
use pigeonhole_protocols::secret::Secret;

use crate::text::{NAME_MAX, identifier};

/// `name` as a name in groups: one line, without what does not show; empty if nothing is left.
pub fn clean(name: &str) -> String {
    identifier(name.trim(), NAME_MAX)
}

/// The name to start with, for the state in `dir` sealed with `key`, and kept there: `given`
/// (with --name, or asked for on the first start) in place of the one kept; else the one kept;
/// else one asked for with `ask`, again until it is not empty.
pub fn settle(dir: &Path, key: Option<&Secret>, given: Option<&str>, ask: &mut dyn FnMut() -> String) -> Result<String, String> {
    let mut st = open(dir, key)?;
    let mut state = st.load("").map_err(|e| e.to_string())?;
    let name = match given.map(clean).filter(|n| !n.is_empty()) {
        Some(n) => n,
        None if !state.me.is_empty() => return Ok(state.me),
        None => loop {
            let n = clean(&ask());
            if !n.is_empty() {
                break n;
            }
        },
    };
    if state.me != name {
        state.me = name.clone();
        // The store writes the name with a change to a group: here, a change of no lines.
        let mut r = StepResult::default();
        r.changes.lines.insert(String::new(), BTreeSet::new());
        st.commit(&state, &r).map_err(|e| format!("Couldn't keep your name: {e}"))?;
    }
    Ok(name)
}

/// The name kept in the state in `dir`; empty if there is none.
pub fn kept(dir: &Path, key: Option<&Secret>) -> Result<String, String> {
    open(dir, key)?.load("").map(|s| s.me).map_err(|e| e.to_string())
}

fn open(dir: &Path, key: Option<&Secret>) -> Result<Store, String> {
    let held = crate::keys::state_dir(dir).map_err(|e| format!("Couldn't open your chats: {e}"))?;
    Store::open_dir(held, Options { no_sync: false, key: key.cloned() }).map_err(|e| format!("Couldn't open your chats: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> String {
        panic!("asked for a name")
    }

    #[test]
    fn a_name_given_is_kept_before_any_group() {
        let d = tempfile::tempdir().unwrap();
        let key = Secret::new(&[1; 32]);
        assert_eq!(settle(d.path(), Some(&key), Some(" bob "), &mut never).unwrap(), "bob");
        assert_eq!(kept(d.path(), Some(&key)).unwrap(), "bob");
        // A later start gives none, and is not asked.
        assert_eq!(settle(d.path(), Some(&key), None, &mut never).unwrap(), "bob");
    }

    #[test]
    fn an_empty_name_is_asked_for_again() {
        let d = tempfile::tempdir().unwrap();
        let mut answers = vec!["carol", " \t", "\u{200b}", ""].into_iter().map(String::from).collect::<Vec<_>>();
        let mut ask = || answers.pop().unwrap();
        assert_eq!(settle(d.path(), None, Some(""), &mut ask).unwrap(), "carol");
        assert!(answers.is_empty());
        assert_eq!(kept(d.path(), None).unwrap(), "carol");
    }

    #[test]
    fn a_state_kept_without_a_name_takes_one() {
        let d = tempfile::tempdir().unwrap();
        // As an older sloth left it: a group made after a start that gave no name.
        {
            let mut st = open(d.path(), None).unwrap();
            let state = st.load("").unwrap();
            let mut r = StepResult::default();
            r.changes.lines.insert(String::new(), BTreeSet::new());
            st.commit(&state, &r).unwrap();
        }
        assert_eq!(kept(d.path(), None).unwrap(), "");
        assert_eq!(settle(d.path(), None, None, &mut || "dave".into()).unwrap(), "dave");
        // --name changes it.
        assert_eq!(settle(d.path(), None, Some("erin"), &mut never).unwrap(), "erin");
        assert_eq!(settle(d.path(), None, None, &mut never).unwrap(), "erin");
    }
}

//! sloth: a terminal group chat client for Pigeonhole's katzenqt1 group chat, over the
//! Katzenpost mixnet (through kpclientd) or a Reticulum mesh: the terminal sibling of hushphone,
//! in the same groups as hushphone, katzenqt, jam, frank_chat and katzenrns.

pub mod backend;
#[cfg(target_os = "freebsd")]
pub mod connector;
pub mod files;
pub mod held;
pub mod keys;
pub mod mesh;
pub mod name;
pub mod polls;
pub mod qr;
pub mod sandbox;
pub mod shrink;
pub mod sound;
pub mod text;
pub mod theme;
pub mod ui;
pub mod voice;

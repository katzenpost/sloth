# sloth

A terminal group chat client for Pigeonhole (katzenqt1) over the Katzenpost mixnet or a Reticulum
mesh: the terminal sibling of [hushphone](https://github.com/katzenpost/hushphone). Its groups are
the same ones hushphone, katzenqt, jam, frank_chat and katzenrns use. Chats carry inline pictures,
sound clips, files and polls; members join by voucher, handed over as text, as a QR code drawn in
the terminal, or by sound (ggwave, as hushphone and the T-Deck play it).

Polls are katzenqt's: yes/no (approval) or yes/maybe/no (availability), read and written by
pigeonhole_protocols' katzenqt1 tally module. A poll shows in the chat with each option's counts
and who has voted; members change their votes, its maker closes it, and a member who joined after
it was made asks for it, by the module's sync request, once they read a vote in it.

sloth is built on [pigeonhole_protocols](https://github.com/katzenpost/pigeonhole_protocols)'
katzenqt1 client, with UI-free parts of hushphone (the client runtime, sealed state, voice clips,
sound vouchers, picture shrinking) lifted in, each file saying where it came from.

## Build

    cargo build --release

Rust 1.89 or later. Built and tested on FreeBSD (sound through OSS, by hushphone's `cpal-bsd`);
it carries hushphone's arrangements for Linux and OpenBSD (where it builds without the Reticulum
mesh), untried there so far.

## Test

    cargo test

runs the unit tests, and two sloths in one process over pigeonhole_protocols' in-memory
Pigeonhole, driven by their keys and drawn with ratatui's TestBackend: one creates a group, the
other joins by voucher, and they exchange text, a picture, a file and a voice clip, then make,
vote in, revote in and close a poll; and a third who joins late gets the poll by sync request.

The same test runs against a real mixnet through kpclientd, given its thin-client address:

    SLOTH_LIVE_DAEMON=127.0.0.1:33000 cargo test --test sim live -- --ignored --nocapture

Offline, `scripts/local-mixnet.sh` runs a Katzenpost + Pigeonhole mixnet on 127.0.0.1 as
twelve ordinary processes (three directory authorities, three mixes, a gateway, a service node
with the courier, two replicas, and kpclientd with its thin client on TCP 127.0.0.1:33000):

    export REPO=~/src/katzenpost NET=~/local-mixnet   # a katzenpost checkout; where the net lives
    scripts/local-mixnet.sh build    # Go 1.26 or later
    scripts/local-mixnet.sh config
    scripts/local-mixnet.sh start && scripts/local-mixnet.sh wait
    SLOTH_LIVE_DAEMON=127.0.0.1:33000 cargo test --test sim live -- --ignored --nocapture
    scripts/local-mixnet.sh stop

It is ready about two and a half minutes after it starts, and takes about 1.2 GiB of memory then,
less once running. Online, use namenlos: run kpclientd with namenlos's
`client.toml` (katzenpost/kno, `data/networks/namenlos/.generated/configs/client.toml`) and give
its `[Listen]` address. Each write is a mixnet round trip, so the test takes ten minutes or so.

`scripts/interop-hushphone.sh` runs sloth beside the real hushphone (0.3.7, built from
`interop/hushphone`) over pigeonhole-sim, offline: each joins a group the other made, by
voucher, with sloth started once or started again before it makes or joins the group, and
hushphone must show sloth by the name it was given. It needs Go for pigeonhole-sim (or
`PIGEONHOLE_SIM=/path/to/pigeonhole-sim`); hushphone's first build takes a while.

## Run

On the mixnet, through the client daemon kpclientd, as hushphone does:

    kpclientd -c client.toml &          # namenlos's client.toml, from katzenpost/kno
    sloth --daemon /path/to/kpclientd.sock

The daemon's address is its `[Listen]` one: a socket path, `@name` (Linux), or `host:port`; the
default is `@katzenpost`. On a Reticulum mesh, through a replica's TCP interface:

    sloth --transport reticulum --replica 162.220.11.225:4242

The first start asks for your name, the one others in your groups see, and a passphrase.
`--name` gives the name instead, or changes it on a later start for the groups you make or join
from then on; a state an earlier sloth left without a name asks for one. Your
chats are kept sealed under `$XDG_DATA_HOME/sloth/state`, with a random key wrapped by one
derived from the passphrase (Argon2id) in `state.key`; nothing is kept unsealed. `sloth --help`
lists every flag.

Received files are saved, when you ask, into `~/sloth/received/` (`--files` moves it).

## Keys

| Key | Does |
| --- | --- |
| Tab / Shift+Tab | move between groups, messages and the editor |
| ↑ ↓ (k j) | pick a group, or a message |
| Enter | open the group; send the message; open the picked message's attachment |
| Alt+Enter, Shift+Enter | a new line in the message |
| PgUp / PgDn | scroll the messages |
| Esc | leave the editor for the messages; close what is open |
| Ctrl+N | create a group |
| Ctrl+O | join a group: makes a voucher for a member to add you with |
| Ctrl+A | add a member by their voucher: typed, pasted, heard (Ctrl+L) or a QR picture's path |
| Ctrl+F | send a file; pictures are scaled down, without their metadata |
| Ctrl+T | push to talk: hold it (kitty keyboard), or press to start and again to send |
| Ctrl+P | make a poll: `Lunch? \| Monday \| Tuesday`; Tab switches yes/no and yes/maybe/no |
| Space / Enter | on a sound: play or stop it; on a picture: show it large; on a file: save it |
| s | on a file: save it |
| 1-9, c | on a poll: cycle your vote for that option (unmarked, yes, maybe, no); close it if yours |
| Enter | on a poll: vote: ↑↓ pick an option, y n m set it, Space cycles, u unmarks, c closes |
| p | on a joining group: play the voucher by sound |
| y | on a joining group: copy the voucher to the terminal's clipboard (OSC 52) |
| x | on a joining group: stop joining; while adding a member: stop adding |
| r, Delete / L | rename, leave the group (groups pane) |
| F1 / ? | help |
| Ctrl+Q / Ctrl+C | quit |

## Terminal

Pictures show inline through the kitty graphics protocol, and holding Ctrl+T to talk needs the
kitty keyboard protocol's key-release events. [Ghostty](https://ghostty.org) has both and is the
terminal sloth is made for; kitty and WezTerm have them too. Elsewhere pictures are drawn in half
blocks, and Ctrl+T is pressed once to start recording and once more to send. sloth asks the
terminal what it supports at start; F1 says what it found.

## Receipts

sloth adds no automatic messages of its own, and neither does pigeonhole_protocols' engine: what
you have read is acknowledged in the next message you send, and in nothing else. Reading and then
staying quiet writes nothing, however long. A receipt sent on its own would let a writer, or on a
mesh anyone watching the link, post to the group and watch for it to learn whether you are online.
So a line of yours shows as read only once a member has said something since reading it.

## License

AGPL-3.0-only, as hushphone and pigeonhole_protocols are.

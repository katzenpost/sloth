//! The real hushphone app on Slint's testing backend, driven through the actions its buttons
//! fire, in one group with a sloth over pigeonhole-sim; sloth's side is sloth's tests/interop.rs.
//! scripts/interop-hushphone.sh builds and runs the two. They meet through files in $IX:
//!   host:  make the group; wait for $IX/guest.voucher; add that member.
//!   guest: join; write the voucher to $IX/guest.voucher; wait to be added.
//! Then each sends a line, and reads the other's: the name hushphone shows on sloth's line, as
//! the user sees it ("~" and the name the member gave), must be "~$IX_SLOTH_NAME", and so must
//! sloth's in the members list. Events go to stderr as `IX <what>`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hushphone::backend::Source;
use hushphone::{Actions, AppState, AppWindow, Connection, LineItem, Setup};
use pigeonhole_protocols::secret::Secret;
use slint::{ComponentHandle, Model};

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set; scripts/interop-hushphone.sh sets it"))
}

async fn sleep(ms: u64) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    slint::Timer::single_shot(Duration::from_millis(ms), move || {
        let _ = tx.send(());
    });
    let _ = rx.await;
}

async fn until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) -> Result<(), String> {
    let started = Instant::now();
    while !ok() {
        if started.elapsed() > Duration::from_secs(secs) {
            return Err(format!("waited {secs} s for {what}"));
        }
        sleep(100).await;
    }
    eprintln!("IX OK {what} after {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

fn lines(ui: &AppWindow) -> Vec<LineItem> {
    ui.global::<AppState>().get_lines().iter().collect()
}

#[test]
#[ignore = "run by scripts/interop-hushphone.sh, beside a sloth and pigeonhole-sim"]
fn ix() {
    let dir = PathBuf::from(env("IX"));
    let role = env("IX_ROLE");
    let sim = env("IX_SIM");
    let group = env("IX_GROUP");
    let expect = format!("~{}", env("IX_SLOTH_NAME"));
    let wait: u64 = std::env::var("IX_WAIT").ok().and_then(|w| w.parse().ok()).unwrap_or(120);

    i_slint_backend_testing::init_integration_test_with_system_time();
    let data = dir.join("hush");
    let ui = AppWindow::new().unwrap();
    hushphone::bridge::start(
        &ui,
        Setup {
            cache_dir: data.join("cache"),
            files_dir: data.join("files"),
            data_dir: data.clone(),
            source: Source::SimSocket(sim.into()),
            default_daemon: String::new(),
            name: Some("hush".into()),
            wire_version: None,
            old_defaults: Vec::new(),
            keys: hushphone::backend::Keys::Given(Secret::new(&[9; 32])),
            camera: None,
        },
    );
    ui.show().unwrap();
    eprintln!("IX START hushphone {role} of {group}");
    let outcome: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let out = outcome.clone();
    let weak = ui.as_weak();
    slint::spawn_local(async move {
        let ui = weak.upgrade().unwrap();
        let st = ui.global::<AppState>();
        let act = ui.global::<Actions>();
        let run = async {
            until("online", wait, || st.get_connection() == Connection::Online).await?;
            if role == "host" {
                act.invoke_create_group(group.as_str().into());
                until("the group made", wait, || st.get_current_name() == group.as_str() && st.get_current_joined()).await?;
                let v = dir.join("guest.voucher");
                until("sloth's voucher", wait, || v.exists()).await?;
                act.invoke_invite(std::fs::read_to_string(&v).unwrap().trim().into());
                until("sloth added", wait, || st.get_current_members() >= 1 && !st.get_adding()).await?;
            } else {
                act.invoke_join_group(group.as_str().into());
                until("a voucher", wait, || !st.get_code().is_empty() && !st.get_minting()).await?;
                std::fs::write(dir.join("guest.voucher.tmp"), st.get_code().as_str()).unwrap();
                std::fs::rename(dir.join("guest.voucher.tmp"), dir.join("guest.voucher")).unwrap();
                until("added by sloth", wait, || st.get_current_joined()).await?;
            }
            act.invoke_send_text("hello from hushphone".into());
            let theirs = || lines(&ui).into_iter().find(|l| !l.mine && l.text == "hello from sloth");
            until("sloth's line", wait, || theirs().is_some()).await?;
            let l = theirs().unwrap();
            let shown = format!("{}{}", if l.unverified { "~" } else { "" }, l.from);
            let members: Vec<String> = st.get_members().iter().filter(|m| !m.me).map(|m| format!("~{}", m.name)).collect();
            eprintln!("IX SHOWN line from {shown:?}, members {members:?}");
            std::fs::write(dir.join("hush.done"), b"").unwrap();
            // Stay until sloth has read this side's line too.
            until("sloth done", wait, || dir.join("sloth.done").exists()).await?;
            if shown != expect || members != [expect.clone()] {
                return Err(format!("hushphone shows sloth as {shown:?} (members {members:?}), not {expect:?}"));
            }
            Ok(shown)
        };
        *out.borrow_mut() = Some(run.await);
        let _ = slint::quit_event_loop();
    })
    .unwrap();
    slint::run_event_loop().unwrap();
    let r = outcome.borrow_mut().take().expect("the run finished");
    match r {
        Ok(shown) => eprintln!("IX PASS hushphone shows sloth as {shown:?}"),
        Err(e) => panic!("{e}"),
    }
}

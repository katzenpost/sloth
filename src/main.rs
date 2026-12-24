use std::path::PathBuf;

use sloth::backend::{Keys, Source};
use zeroize::Zeroizing;

const USAGE: &str = "usage: sloth [--transport mixnet|reticulum] [--daemon ADDRESS] [--replica HOST:PORT]
             [--box-size N] [--data DIR] [--files DIR] [--name NAME] [--wire-version 3|4|5]
             [--passphrase-file FILE] [--theme NAME] [--list-themes] [--sim SOCKET | --memory]

  --transport T     how Pigeonhole is reached: mixnet, the Katzenpost mixnet through kpclientd
                    (default), or reticulum, a Reticulum mesh in pure Rust
  --daemon ADDRESS  mixnet: kpclientd's thin client socket: @name, a path, or host:port
                    (default @katzenpost)
  --replica HOST:PORT  reticulum: a replica's Reticulum TCP interface (namenlos's: 162.220.11.225:4242)
  --box-size N      reticulum: the box plaintext size (default namenlos's, 1549)
  --data DIR        keep the sealed state in DIR (default $XDG_DATA_HOME/sloth)
  --files DIR       save received files in DIR/received (default ~/sloth)
  --name NAME       your name in groups: given on the first start, or changed on a later
                    one (for groups made or joined from then on)
  --wire-version N  the katzenqt1 wire version written and minted: 3, 4 (default) or 5
  --passphrase-file FILE  read the passphrase that seals the state from FILE's first line
                    instead of asking for it
  --theme NAME      the colours: tokyo-night (default), classic, catppuccin-mocha,
                    everforest-dark, gruvbox-dark, kanagawa, nord, or one of yours in
                    ~/.config/sloth/themes; or say theme = \"NAME\" in ~/.config/sloth/config.toml
  --list-themes     list the themes there are
  --sim SOCKET      for testing: pigeonhole-sim at SOCKET instead of a transport
  --memory          for testing: an in-memory Pigeonhole; nothing leaves this process";

fn main() {
    let mut daemon = None;
    let mut source = None;
    let mut data = None;
    let mut files = None;
    let mut name = None;
    let mut wire_version = 4;
    let mut replica: Option<String> = None;
    let mut transport = "mixnet".to_string();
    let mut box_size = sloth::mesh::BOX_SIZE;
    let mut passphrase_file: Option<PathBuf> = None;
    let mut theme: Option<String> = None;
    let mut seen = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || {
            args.next().unwrap_or_else(|| {
                eprintln!("{a} needs a value\n{USAGE}");
                std::process::exit(2)
            })
        };
        seen.push(a.clone());
        match a.as_str() {
            "--transport" => transport = value(),
            "--daemon" => daemon = Some(value()),
            "--sim" => source = Some(Source::SimSocket(value().into())),
            "--memory" => source = Some(Source::Memory(Default::default())),
            "--data" => data = Some(PathBuf::from(value())),
            "--files" => files = Some(PathBuf::from(value())),
            "--name" => {
                let n = sloth::name::clean(&value());
                if n.is_empty() {
                    fail("--name needs a name that shows");
                }
                name = Some(n);
            }
            "--passphrase-file" => passphrase_file = Some(PathBuf::from(value())),
            "--theme" => theme = Some(value()),
            "--list-themes" => {
                print!("{}", sloth::theme::list(sloth::theme::config_dir().as_deref()));
                return;
            }
            "--wire-version" => match value().as_str() {
                "3" => wire_version = 3,
                "4" => wire_version = 4,
                "5" => wire_version = 5,
                v => fail(&format!("--wire-version is 3, 4 or 5, not {v}")),
            },
            "--replica" => replica = Some(value()),
            "--box-size" => {
                let v = value();
                box_size = v.parse().unwrap_or_else(|_| fail(&format!("--box-size is a number of bytes, not {v}")));
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            _ => fail(&format!("unknown argument {a}")),
        }
    }
    if let Err(e) = check(&transport, &seen) {
        fail(&e);
    }
    // Picked before the passphrase is asked for, so that a wrong theme is told at once.
    let theme = sloth::theme::pick(theme.as_deref(), sloth::theme::config_dir().as_deref(), sloth::theme::Depth::from_env()).unwrap_or_else(|e| {
        eprintln!("sloth: {e}");
        std::process::exit(2)
    });
    if transport == "reticulum" {
        let r = replica.expect("checked");
        if let Err(e) = sloth::mesh::host_port(&r) {
            fail(&e);
        }
        source = Some(mesh_source(r, box_size).unwrap_or_else(|e| fail(&e)));
    }
    let source = source.unwrap_or_else(|| Source::Daemon(daemon.unwrap_or_else(|| "@katzenpost".into())));
    // FreeBSD's sandbox, set up while sloth has one thread and no secret: see capsicum().
    #[cfg(target_os = "freebsd")]
    let (source, helper) = capsicum(source);
    let data_dir = data.unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("sloth"));
    let state_dir = data_dir.join("state");
    let first = !sloth::keys::exists(&state_dir);
    // Asked for before the passphrase on the first start; on a later one only if the state has
    // no name, once it is open. settle keeps the name in the state at once.
    let name = match name {
        Some(n) => Some(n),
        None if first => Some(ask_name()),
        None => None,
    };
    let key = match unlock(&state_dir, first, passphrase_file.as_deref()) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("sloth: {e}");
            std::process::exit(1);
        }
    };
    let name = sloth::name::settle(&state_dir, Some(&key), name.as_deref(), &mut ask_name).unwrap_or_else(|e| {
        eprintln!("sloth: {e}");
        std::process::exit(1)
    });
    let cache_dir = data_dir.join("cache");
    let files_dir = files.unwrap_or_else(|| dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join("sloth"));
    #[allow(unused_mut)]
    let mut sandbox = policy(&source, &[&state_dir, &cache_dir, &files_dir]);
    #[cfg(target_os = "freebsd")]
    {
        sandbox.helper = helper;
    }
    let setup = sloth::ui::Setup {
        source,
        state_dir,
        cache_dir,
        files_dir,
        name,
        keys: Keys::Given(key),
        wire_version,
        theme,
        sandbox,
    };
    if let Err(e) = sloth::ui::run(setup) {
        eprintln!("sloth: {e}");
        std::process::exit(1);
    }
}

/// What sloth's sandbox leaves it, reaching Pigeonhole through `source` and keeping its files
/// in `dirs`: those directories, the home directory to read files to send from, and the
/// transport's socket or the network.
fn policy(source: &Source, dirs: &[&std::path::Path]) -> sloth::sandbox::Policy {
    let mut p = sloth::sandbox::Policy {
        write: dirs.iter().map(|d| d.to_path_buf()).collect(),
        read: dirs::home_dir().into_iter().collect(),
        ..Default::default()
    };
    match source {
        Source::Memory(_) => {}
        Source::SimSocket(s) => p.sockets.push(s.clone()),
        // As pigeonhole_protocols' dial_config reads it: @name and /path are Unix sockets.
        Source::Daemon(a) if a.starts_with('@') => {}
        Source::Daemon(a) if a.starts_with('/') => p.sockets.push(a.into()),
        _ => p.inet = true,
    }
    p
}

/// FreeBSD: what Capsicum's capability mode needs done before it, while sloth has one thread and
/// holds no secret. The time zone, loaded; the transport's host name, resolved, as there is no
/// DNS in capability mode; and the connect helper, forked, allowed to connect only to the
/// transport. Returns the source, its address resolved, and the helper's descriptor.
#[cfg(target_os = "freebsd")]
fn capsicum(source: Source) -> (Source, Option<i32>) {
    time_zone();
    let resolve = |a: &str| -> std::net::SocketAddr {
        use std::net::ToSocketAddrs;
        a.to_socket_addrs()
            .ok()
            .and_then(|mut i| i.next())
            .unwrap_or_else(|| fail(&format!("can't resolve {a}: sloth resolves it once, at the start, on FreeBSD")))
    };
    let mut allowed = sloth::connector::Allowed::default();
    let source = match source {
        Source::Daemon(a) if a.starts_with('/') => {
            allowed.unix.push(a.clone().into());
            Source::Daemon(a)
        }
        Source::Daemon(a) if !a.starts_with('@') => {
            let r = resolve(&a);
            allowed.tcp.push(r);
            Source::Daemon(r.to_string())
        }
        Source::SimSocket(s) => {
            allowed.unix.push(s.clone());
            Source::SimSocket(s)
        }
        Source::Mesh(a, n) => {
            let r = resolve(&a);
            allowed.tcp.push(r);
            Source::Mesh(r.to_string(), n)
        }
        s => return (s, None),
    };
    match sloth::connector::spawn(allowed) {
        Ok(fd) => (source, Some(fd)),
        Err(e) => fail(&format!("couldn't start the connect helper: {e}")),
    }
}

/// FreeBSD: TZ set to the zone /etc/localtime holds, as its rule, which chrono reads without
/// opening anything: in capability mode it cannot open /etc/localtime, and would show times in
/// UTC. TZif files from version 2 on end with that rule, between two newlines.
#[cfg(target_os = "freebsd")]
fn time_zone() {
    if std::env::var_os("TZ").is_some() {
        return;
    }
    let Ok(b) = std::fs::read("/etc/localtime") else { return };
    let Some(body) = b.strip_suffix(b"\n") else { return };
    let Some(i) = body.iter().rposition(|&c| c == b'\n') else { return };
    let rule = &body[i + 1..];
    if rule.is_empty() || !rule.iter().all(|c| c.is_ascii_graphic()) {
        return;
    }
    // SAFETY: sloth has one thread yet.
    unsafe { std::env::set_var("TZ", String::from_utf8_lossy(rule).as_ref()) };
}

fn fail(e: &str) -> ! {
    eprintln!("{e}\n{USAGE}");
    std::process::exit(2)
}

#[cfg(not(target_os = "openbsd"))]
fn mesh_source(replica: String, box_size: usize) -> Result<Source, String> {
    Ok(Source::Mesh(replica, box_size))
}

#[cfg(target_os = "openbsd")]
fn mesh_source(_: String, _: usize) -> Result<Source, String> {
    Err("this sloth was built without the Rust Reticulum, which does not build on OpenBSD; use the mixnet".into())
}

fn ask_name() -> String {
    use std::io::Write;
    loop {
        print!("Your name in groups: ");
        let _ = std::io::stdout().flush();
        let mut s = String::new();
        if std::io::stdin().read_line(&mut s).unwrap_or(0) == 0 {
            std::process::exit(1);
        }
        let n = sloth::name::clean(&s);
        if !n.is_empty() {
            return n;
        }
    }
}

/// The key that seals the state, unwrapped with the passphrase: asked for (twice on the first
/// start), or read from `file`.
fn unlock(state_dir: &std::path::Path, first: bool, file: Option<&std::path::Path>) -> Result<pigeonhole_protocols::secret::Secret, String> {
    let rt = tokio::runtime::Builder::new_current_thread().build().map_err(|e| e.to_string())?;
    for _ in 0..3 {
        let pass = match file {
            Some(f) => {
                let s = Zeroizing::new(std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?);
                Zeroizing::new(s.lines().next().unwrap_or_default().to_string())
            }
            None if first => {
                println!("sloth keeps your chats sealed with a key that this passphrase unlocks.");
                let a = Zeroizing::new(rpassword::prompt_password("New passphrase: ").map_err(|e| e.to_string())?);
                let b = Zeroizing::new(rpassword::prompt_password("Again: ").map_err(|e| e.to_string())?);
                if *a != *b {
                    eprintln!("The two differ; once more.");
                    continue;
                }
                a
            }
            None => Zeroizing::new(rpassword::prompt_password("Passphrase: ").map_err(|e| e.to_string())?),
        };
        if pass.is_empty() {
            eprintln!("The passphrase can't be empty.");
            if file.is_some() {
                break;
            }
            continue;
        }
        match rt.block_on(sloth::keys::open(&Keys::Passphrase(pass), state_dir)) {
            Ok(Some(k)) => return Ok(k),
            Ok(None) => unreachable!("a passphrase gives a key"),
            Err(e) if sloth::keys::is_wrong(&e) && file.is_none() => eprintln!("{e}."),
            Err(e) => return Err(e),
        }
    }
    Err("no passphrase that opens your chats was given".into())
}

/// Refuses flags that do not go with `transport` or with each other, `seen` being every flag given.
fn check(transport: &str, seen: &[String]) -> Result<(), String> {
    let has = |f: &str| seen.iter().any(|s| s == f);
    let refused: &[&str] = match transport {
        "mixnet" => &["--replica", "--box-size"],
        "reticulum" => &["--daemon"],
        t => return Err(format!("--transport is mixnet or reticulum, not {t}")),
    };
    if let Some(f) = refused.iter().find(|f| has(f)) {
        return Err(format!("{f} does not go with --transport {transport}"));
    }
    if (has("--sim") || has("--memory")) && has("--transport") {
        return Err("--sim and --memory take the place of a transport; give no --transport".into());
    }
    if has("--sim") && has("--memory") {
        return Err("--sim and --memory are two test sources; give one".into());
    }
    if transport == "reticulum" && !has("--replica") {
        return Err("--transport reticulum needs --replica HOST:PORT".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check;

    fn ok(t: &str, flags: &[&str]) -> bool {
        check(t, &flags.iter().map(|f| f.to_string()).collect::<Vec<_>>()).is_ok()
    }

    #[test]
    fn refuses_flags_that_do_not_go_together() {
        assert!(ok("mixnet", &[]) && ok("mixnet", &["--daemon"]) && ok("mixnet", &["--sim"]));
        assert!(ok("reticulum", &["--transport", "--replica", "--box-size"]));
        assert!(!ok("mixnet", &["--replica"]) && !ok("mixnet", &["--box-size"]));
        assert!(!ok("mixnet", &["--transport", "--memory"]) && !ok("mixnet", &["--sim", "--memory"]));
        assert!(!ok("reticulum", &["--transport"]) && !ok("reticulum", &["--transport", "--replica", "--daemon"]));
        assert!(!ok("tor", &["--transport"]));
    }
}

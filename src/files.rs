// Partly lifted from hushphone (https://github.com/katzenpost/hushphone, src/effects.rs),
// AGPL-3.0-only: saving a received file, and telling what a file is from its bytes.
//! Files the user sends and saves. A file to send is one the user names at the prompt; a received
//! file is saved, only when the user asks, into `received/` under the files directory
//! (`~/sloth` unless `--files` says otherwise), never over another file.

use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

/// A file the user picked to send.
pub struct Picked {
    pub name: String,
    pub bytes: Zeroizing<Vec<u8>>,
}

/// The most a file sent through a group can hold.
pub const FILE_MAX: u64 = 16 * 1024 * 1024;

/// Where received files are saved, under the files directory.
pub const RECEIVED: &str = "received";

/// A received file's name as one file in a directory of ours: no path separators, not hidden.
pub fn file_name(name: &str) -> String {
    let n = name.replace(['/', '\\'], "_");
    if n.is_empty() || n.starts_with('.') { format!("file{n}") } else { n }
}

/// `name`, or `name (2)`, `name (3)`… as the first that is not yet in `dir`, created there with
/// mode 0600 and never over another file.
fn create_fresh(dir: &Path, name: &str) -> std::io::Result<(std::fs::File, PathBuf)> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    for n in 1.. {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let path = dir.join(&candidate);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        match o.open(&path) {
            Ok(f) => return Ok((f, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// `~` and `~/…` as the home directory.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            dirs::home_dir().unwrap_or_default().join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

/// Read the file at `path`, which must be a regular file of at most [`FILE_MAX`].
pub fn pick(path: &str) -> Result<Picked, String> {
    use std::io::Read;
    let p = expand(path.trim());
    let f = std::fs::File::open(&p).map_err(|e| format!("Can't read {}: {e}", p.display()))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file.", p.display()));
    }
    if meta.len() > FILE_MAX {
        return Err(format!("{} is too large to send: 16 MiB at most.", p.display()));
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    f.take(FILE_MAX + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > FILE_MAX {
        return Err(format!("{} is too large to send: 16 MiB at most.", p.display()));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    Ok(Picked { name: crate::text::identifier(&name, 200), bytes })
}

/// Write a received file into `dir/received` under its name, never over another file. Returns
/// where it went.
pub fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    let received = dir.join(RECEIVED);
    std::fs::create_dir_all(&received).map_err(|e| e.to_string())?;
    let (mut f, path) = create_fresh(&received, &file_name(name)).map_err(|e| e.to_string())?;
    f.write_all(bytes).and_then(|()| f.sync_all()).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Tab completion of a path being typed: the longest common completion, and the names that
/// match, for showing.
pub fn complete(typed: &str) -> (String, Vec<String>) {
    let (dir_part, stem) = match typed.rfind('/') {
        Some(i) => (&typed[..=i], &typed[i + 1..]),
        None => ("", typed),
    };
    let dir = if dir_part.is_empty() { PathBuf::from(".") } else { expand(dir_part) };
    let Ok(rd) = std::fs::read_dir(&dir) else { return (typed.to_string(), Vec::new()) };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            if !n.starts_with(stem) || (n.starts_with('.') && !stem.starts_with('.')) {
                return None;
            }
            Some(if e.path().is_dir() { format!("{n}/") } else { n })
        })
        .collect();
    names.sort();
    let Some(first) = names.first() else { return (typed.to_string(), names) };
    let mut common = first.clone();
    for n in &names[1..] {
        while !n.starts_with(&common) {
            common.pop();
        }
    }
    (format!("{dir_part}{common}"), names)
}

/// What a file's bytes say it is, never what its name or sender claims.
pub fn sniff(bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(512)];
    let n = head.len();
    match infer::get(head) {
        Some(t) if t.mime_type() == "audio/ogg" || t.mime_type() == "audio/opus" => "Ogg audio".into(),
        Some(t) => describe(t.mime_type(), t.extension()),
        None if n > 0 && std::str::from_utf8(head).is_ok() => "text".into(),
        None => "file".into(),
    }
}

fn describe(mime: &str, ext: &str) -> String {
    match mime {
        "application/pdf" => "PDF document".into(),
        m if m.starts_with("image/") => format!("{} image", ext.to_uppercase()),
        m if m.starts_with("audio/") => format!("{} audio", ext.to_uppercase()),
        m if m.starts_with("video/") => format!("{} video", ext.to_uppercase()),
        "application/zip" => "ZIP archive".into(),
        "application/x-executable" | "application/vnd.microsoft.portable-executable" | "application/x-mach-binary" => {
            "program".into()
        }
        _ => format!("{} file", ext.to_uppercase()),
    }
}

/// Whether a sniffed kind is a still picture sloth shows inline.
pub fn is_picture(kind: &str) -> bool {
    matches!(kind, "PNG image" | "JPG image" | "WEBP image" | "GIF image")
}

/// Whether a sniffed kind is a sound sloth can play: Ogg Opus through rustic_audio, or a WAV.
pub fn is_sound(kind: &str) -> bool {
    matches!(kind, "Ogg audio" | "WAV audio")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_come_from_the_bytes() {
        assert_eq!(sniff(b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff\x00\x00"), "program");
        assert_eq!(sniff(b"%PDF-1.7\n"), "PDF document");
        assert_eq!(sniff(b"hello"), "text");
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), "PNG image");
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), "WAV audio");
        assert!(is_picture("PNG image") && is_sound("WAV audio") && !is_picture("PDF document"));
    }

    #[test]
    fn saved_files_stay_in_their_directory() {
        assert_eq!(file_name("a.pdf"), "a.pdf");
        assert_eq!(file_name("../../.bashrc"), "file.._.._.bashrc");
        assert_eq!(file_name(".."), "file..");
        assert_eq!(file_name(""), "file");
    }

    #[test]
    fn saving_never_overwrites_and_keeps_to_received() {
        let d = tempfile::tempdir().unwrap();
        let a = save(d.path(), "../.bashrc", b"one").unwrap();
        assert_eq!(a, d.path().join(RECEIVED).join("file.._.bashrc"));
        let b = save(d.path(), "notes.txt", b"one").unwrap();
        let c = save(d.path(), "notes.txt", b"two").unwrap();
        assert_eq!(b.file_name().unwrap(), "notes.txt");
        assert_eq!(c.file_name().unwrap(), "notes (2).txt");
        assert_eq!(std::fs::read(&b).unwrap(), b"one");
        assert_eq!(std::fs::read(&c).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&c).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn picking_reads_regular_files_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("report.pdf"), b"%PDF").unwrap();
        let p = pick(d.path().join("report.pdf").to_str().unwrap()).unwrap();
        assert_eq!((p.name.as_str(), &p.bytes[..]), ("report.pdf", &b"%PDF"[..]));
        assert!(pick(d.path().to_str().unwrap()).is_err());
        assert!(pick(d.path().join("missing").to_str().unwrap()).is_err());
    }

    #[test]
    fn paths_complete() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("photo-1.png"), b"").unwrap();
        std::fs::write(d.path().join("photo-2.png"), b"").unwrap();
        std::fs::create_dir(d.path().join("pics")).unwrap();
        let base = format!("{}/", d.path().display());
        let (c, names) = complete(&format!("{base}ph"));
        assert_eq!(c, format!("{base}photo-"));
        assert_eq!(names.len(), 2);
        assert_eq!(complete(&format!("{base}pi")).0, format!("{base}pics/"));
        assert_eq!(complete(&format!("{base}zz")).1.len(), 0);
    }
}

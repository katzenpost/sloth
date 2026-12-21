//! Themes: what colour each part of the screen is drawn in.
//!
//! A theme is a small TOML file. Its `[roles]` table names a colour for each part of the screen
//! (each role); a colour is `#rrggbb`, one of the terminal's own sixteen (`cyan`, `lightred`,
//! `darkgray`, …), `default` for the terminal's own, or a name from the theme's `[palette]`.
//! The palette is there so that a theme can be written by copying another program's palette
//! as it stands and then saying which of its colours goes where.
//!
//! sloth comes with the themes in `themes/`; more are read from `~/.config/sloth/themes/*.toml`,
//! each named by its file name.

use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier, Style};

/// The theme used when none is chosen.
pub const DEFAULT: &str = "tokyo-night";

/// The themes sloth comes with, by name.
pub const BUILT_IN: &[(&str, &str)] = &[
    ("tokyo-night", include_str!("../themes/tokyo-night.toml")),
    ("classic", include_str!("../themes/classic.toml")),
    ("catppuccin-mocha", include_str!("../themes/catppuccin-mocha.toml")),
    ("everforest-dark", include_str!("../themes/everforest-dark.toml")),
    ("gruvbox-dark", include_str!("../themes/gruvbox-dark.toml")),
    ("kanagawa", include_str!("../themes/kanagawa.toml")),
    ("nord", include_str!("../themes/nord.toml")),
];

macro_rules! roles {
    ($($(#[$doc:meta])* $role:ident),* $(,)?) => {
        /// A theme, its colours read.
        #[derive(Clone, Debug, PartialEq)]
        pub struct Theme {
            pub name: String,
            /// The theme's background is left to the terminal.
            pub transparent_background: bool,
            $($(#[$doc])* pub $role: Color,)*
            /// Members' names, each member's picked from these by their key.
            pub senders: Vec<Color>,
        }

        /// Every role a theme names a colour for, `senders` (a list) apart.
        pub const ROLES: &[&str] = &[$(stringify!($role)),*];

        impl Theme {
            fn read_roles(name: &str, roles: &dyn Fn(&str) -> Result<Color, String>, senders: Vec<Color>, transparent_background: bool) -> Result<Theme, String> {
                Ok(Theme { name: name.into(), transparent_background, $($role: roles(stringify!($role))?,)* senders })
            }

            fn map(&self, f: impl Fn(Color) -> Color) -> Theme {
                Theme {
                    name: self.name.clone(),
                    transparent_background: self.transparent_background,
                    $($role: f(self.$role),)*
                    senders: self.senders.iter().map(|c| f(*c)).collect(),
                }
            }
        }
    };
}

roles! {
    /// Behind everything; `default` leaves the terminal's.
    background,
    /// Behind what opens over the rest: help, prompts, a poll.
    surface,
    /// Text not otherwise coloured.
    text,
    /// Hints and help text; `default` is the terminal's faint text.
    dim,
    /// Text of less weight: system lines, sizes, who is in the group.
    muted,
    /// Text between `text` and `muted`: our own name, counts, notices.
    secondary,
    timestamp,
    border,
    border_focused,
    /// Marks what is picked, and the keys in the help.
    accent,
    /// Behind the picked group or poll option.
    selection,
    /// A group with unread messages.
    unread,
    /// Unread counts, groups being joined, a voucher code.
    warning,
    /// A notice of trouble.
    error,
    /// The editor's border while recording a voice clip.
    recording,
    picture,
    sound,
    file,
    poll,
    /// The sent and acknowledged marks on our own messages.
    mark,
    vote_yes,
    vote_maybe,
    vote_no,
    online,
    connecting,
    offline,
    unreachable,
}

/// How many colours the terminal draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Any 24-bit colour.
    TrueColor,
    /// The 256 of xterm.
    Indexed,
    /// None: NO_COLOR is set.
    None,
}

impl Depth {
    /// What the environment says: NO_COLOR for none, COLORTERM=truecolor or 24bit for any, and
    /// otherwise 256.
    pub fn from_env() -> Depth {
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return Depth::None;
        }
        match std::env::var("COLORTERM").as_deref() {
            Ok("truecolor") | Ok("24bit") => Depth::TrueColor,
            _ => Depth::Indexed,
        }
    }
}

impl Theme {
    /// A built-in theme. Panics on a name not in [`BUILT_IN`]: they are all tested.
    pub fn built_in(name: &str) -> Theme {
        let (_, src) = BUILT_IN.iter().find(|(n, _)| *n == name).expect("a built-in theme");
        parse(name, src).expect("built-in themes parse")
    }

    /// The colours this terminal can draw: each 24-bit colour made the nearest of xterm's 256, or
    /// none at all.
    pub fn for_depth(&self, depth: Depth) -> Theme {
        match depth {
            Depth::TrueColor => self.clone(),
            Depth::Indexed => self.map(|c| match c {
                Color::Rgb(r, g, b) => Color::Indexed(nearest_256(r, g, b)),
                c => c,
            }),
            Depth::None => self.map(|_| Color::Reset),
        }
    }

    pub fn fg(&self, c: Color) -> Style {
        Style::default().fg(c)
    }

    /// Hints: the `dim` colour, or the terminal's faint text if it is `default`.
    pub fn hint(&self) -> Style {
        if self.dim == Color::Reset { Style::default().add_modifier(Modifier::DIM) } else { Style::default().fg(self.dim) }
    }

    /// What is under everything: the text and background colours, unless they are the terminal's.
    pub fn base(&self) -> Option<Style> {
        let bg = if self.transparent_background { Color::Reset } else { self.background };
        (bg != Color::Reset || self.text != Color::Reset).then(|| Style::default().fg(self.text).bg(bg))
    }

    /// What is under what opens over the rest.
    pub fn popup(&self) -> Option<Style> {
        if self.surface == Color::Reset || self.transparent_background {
            return self.base();
        }
        Some(Style::default().fg(self.text).bg(self.surface))
    }

    /// The colour of a member's name, picked by `tint` (from their key).
    pub fn sender(&self, tint: usize) -> Color {
        self.senders.get(tint % self.senders.len().max(1)).copied().unwrap_or(Color::Reset)
    }
}

/// A theme from its TOML. Errors name the key that is wrong.
pub fn parse(name: &str, src: &str) -> Result<Theme, String> {
    let doc: toml::Table = src.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
    for k in doc.keys() {
        if !["palette", "roles", "transparent_background", "description"].contains(&k.as_str()) {
            return Err(format!("{k}: not a theme key (palette, roles, transparent_background, description)"));
        }
    }
    let empty = toml::Table::new();
    let table = |k: &str| match doc.get(k) {
        None => Ok(&empty),
        Some(toml::Value::Table(t)) => Ok(t),
        Some(_) => Err(format!("{k}: should be a table, [{k}]")),
    };
    let palette = table("palette")?;
    let roles = table("roles")?;
    let transparent_background = match doc.get("transparent_background") {
        None => false,
        Some(toml::Value::Boolean(b)) => *b,
        Some(_) => return Err("transparent_background: should be true or false".into()),
    };
    for (k, v) in palette {
        let toml::Value::String(s) = v else { return Err(format!("palette.{k}: should be a colour in quotes")) };
        color(s, &toml::Table::new()).map_err(|e| format!("palette.{k}: {e}"))?;
    }
    for k in roles.keys() {
        if k != "senders" && !ROLES.contains(&k.as_str()) {
            return Err(format!("roles.{k}: not a role; the roles are {}, senders", ROLES.join(", ")));
        }
    }
    let role = |k: &str| -> Result<Color, String> {
        match roles.get(k) {
            None => Err(format!("roles.{k}: missing")),
            Some(toml::Value::String(s)) => color(s, palette).map_err(|e| format!("roles.{k}: {e}")),
            Some(_) => Err(format!("roles.{k}: should be a colour in quotes")),
        }
    };
    for r in ROLES {
        role(r)?;
    }
    let senders = match roles.get("senders") {
        None => return Err("roles.senders: missing".into()),
        Some(toml::Value::Array(a)) if !a.is_empty() => a
            .iter()
            .enumerate()
            .map(|(i, v)| match v {
                toml::Value::String(s) => color(s, palette).map_err(|e| format!("roles.senders[{i}]: {e}")),
                _ => Err(format!("roles.senders[{i}]: should be a colour in quotes")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("roles.senders: should be a list of colours, [\"…\", \"…\"]".into()),
    };
    Theme::read_roles(name, &role, senders, transparent_background)
}

/// A colour: a palette name, `#rrggbb`, one of the terminal's sixteen by name, or `default`.
fn color(s: &str, palette: &toml::Table) -> Result<Color, String> {
    if let Some(toml::Value::String(p)) = palette.get(s) {
        return color(p, &toml::Table::new());
    }
    if let Some(hex) = s.strip_prefix('#') {
        let v = (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten();
        return v.map(|v| Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)).ok_or_else(|| format!("\"{s}\" is not #rrggbb"));
    }
    Ok(match s.to_ascii_lowercase().as_str() {
        "default" | "reset" => Color::Reset,
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" => Color::DarkGray,
        "lightred" => Color::LightRed,
        "lightgreen" => Color::LightGreen,
        "lightyellow" => Color::LightYellow,
        "lightblue" => Color::LightBlue,
        "lightmagenta" => Color::LightMagenta,
        "lightcyan" => Color::LightCyan,
        "white" => Color::White,
        _ => return Err(format!("\"{s}\" is not #rrggbb, a terminal colour's name, default, or in the palette")),
    })
}

/// The xterm colour nearest to `r g b`: of its 6×6×6 cube or its 24 greys.
pub fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let dist = |c: [u8; 3]| -> u32 { [r, g, b].iter().zip(c).map(|(a, b)| (*a as i32 - b as i32).pow(2) as u32).sum() };
    let level = |v: u8| -> usize { (0..6).min_by_key(|i| (LEVELS[*i] as i32 - v as i32).abs()).unwrap_or(0) };
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = [LEVELS[ri], LEVELS[gi], LEVELS[bi]];
    let avg = (r as u32 + g as u32 + b as u32) / 3;
    let gi_ = ((avg.saturating_sub(8)) / 10).min(23) as u8;
    let grey = 8 + 10 * gi_;
    if dist([grey; 3]) < dist(cube) { 232 + gi_ } else { 16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8 }
}

/// Where the user's own themes are: `$XDG_CONFIG_HOME/sloth/themes`, or `~/.config/sloth/themes`.
pub fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("sloth"))
}

/// The user's theme files, by name.
pub fn user_themes(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p)))
        .collect();
    out.sort();
    out
}

/// The theme called `name`: the user's own of that name first, then a built-in one.
pub fn load(name: &str, config: Option<&Path>) -> Result<Theme, String> {
    if let Some(dir) = config {
        let path = dir.join("themes").join(format!("{name}.toml"));
        if path.exists() {
            let src = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            return parse(name, &src).map_err(|e| format!("{}: {e}", path.display()));
        }
    }
    match BUILT_IN.iter().find(|(n, _)| *n == name) {
        Some((n, src)) => parse(n, src),
        None => Err(format!("no theme called {name}; --list-themes lists them")),
    }
}

/// What `config.toml` says: the theme's name, and whether to leave the background to the terminal.
#[derive(Debug, Default, PartialEq)]
pub struct Config {
    pub theme: Option<String>,
    pub transparent_background: Option<bool>,
}

/// `config.toml`, read: nothing if there is none.
pub fn read_config(path: &Path) -> Result<Config, String> {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let doc: toml::Table = src.parse().map_err(|e: toml::de::Error| format!("{}: {}", path.display(), e.message()))?;
    let mut c = Config::default();
    match doc.get("theme") {
        None => {}
        Some(toml::Value::String(s)) => c.theme = Some(s.clone()),
        Some(_) => return Err(format!("{}: theme: should be a theme's name in quotes", path.display())),
    }
    match doc.get("transparent_background") {
        None => {}
        Some(toml::Value::Boolean(b)) => c.transparent_background = Some(*b),
        Some(_) => return Err(format!("{}: transparent_background: should be true or false", path.display())),
    }
    Ok(c)
}

/// The theme to draw with: `chosen` (--theme), else the config's, else [`DEFAULT`]; made what the
/// terminal can draw.
pub fn pick(chosen: Option<&str>, config: Option<&Path>, depth: Depth) -> Result<Theme, String> {
    let cfg = match config {
        Some(dir) => read_config(&dir.join("config.toml"))?,
        None => Config::default(),
    };
    let name = chosen.map(str::to_string).or(cfg.theme).unwrap_or_else(|| DEFAULT.to_string());
    let mut theme = load(&name, config)?;
    if let Some(t) = cfg.transparent_background {
        theme.transparent_background = t;
    }
    Ok(theme.for_depth(depth))
}

/// The themes there are, for --list-themes: each name and where it comes from.
pub fn list(config: Option<&Path>) -> String {
    let description = |src: &str| {
        let doc: Option<toml::Table> = src.parse().ok();
        doc.and_then(|d| d.get("description").and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_default()
    };
    let users = config.map(|d| user_themes(&d.join("themes"))).unwrap_or_default();
    let mut rows = Vec::new();
    for (n, src) in BUILT_IN {
        let mut note = description(src);
        if *n == DEFAULT {
            note.push_str(" (the default)");
        }
        if users.iter().any(|(u, _)| u == n) {
            note.push_str(" (replaced by yours)");
        }
        rows.push((n.to_string(), note));
    }
    for (n, p) in &users {
        let note = match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| parse(n, &s).map(|_| s)) {
            Ok(s) => format!("{} ({})", description(&s), p.display()),
            Err(e) => format!("broken: {}: {e}", p.display()),
        };
        rows.push((n.clone(), note.trim_start().to_string()));
    }
    let w = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    rows.iter().map(|(n, note)| format!("{n:<w$}  {note}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_theme_parses_and_names_every_role() {
        for (name, src) in BUILT_IN {
            let t = parse(name, src).unwrap_or_else(|e| panic!("{name}: {e}"));
            let doc: toml::Table = src.parse().unwrap();
            let roles = doc["roles"].as_table().unwrap();
            for r in ROLES.iter().chain(&["senders"]) {
                assert!(roles.contains_key(*r), "{name} has no {r}");
            }
            assert!(t.senders.len() >= 6, "{name} has too few sender colours");
        }
        assert!(BUILT_IN.iter().any(|(n, _)| *n == DEFAULT));
    }

    /// WCAG's contrast ratio between two colours.
    fn contrast(a: Color, b: Color) -> f64 {
        let lum = |c: Color| {
            let Color::Rgb(r, g, b) = c else { panic!("{c:?} is not 24-bit") };
            let ch = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn built_in_themes_are_readable() {
        let mut bad = Vec::new();
        for (name, _) in BUILT_IN.iter().filter(|(n, _)| *n != "classic") {
            let t = Theme::built_in(name);
            for (role, c, min) in [
                ("text", t.text, 7.0),
                ("secondary", t.secondary, 4.5),
                ("muted", t.muted, 4.0),
                ("dim", t.dim, 4.0),
                ("timestamp", t.timestamp, 4.0),
                ("mark", t.mark, 4.0),
                ("accent", t.accent, 3.0),
                ("warning", t.warning, 3.0),
                ("error", t.error, 3.0),
                ("picture", t.picture, 3.0),
                ("sound", t.sound, 3.0),
                ("file", t.file, 3.0),
                ("poll", t.poll, 3.0),
                ("border", t.border, 1.5),
                ("border_focused", t.border_focused, 3.0),
            ] {
                let r = contrast(c, t.background);
                if r < min {
                    bad.push(format!("{name}: {role} on the background is {r:.2}:1, under {min}:1"));
                }
            }
            for (i, c) in t.senders.iter().enumerate() {
                let r = contrast(*c, t.background);
                if r < 3.0 {
                    bad.push(format!("{name}: sender {i} on the background is {r:.2}:1"));
                }
            }
            let r = contrast(t.text, t.selection);
            if r < 4.5 {
                bad.push(format!("{name}: text on the selection is {r:.2}:1"));
            }
            let r = contrast(t.text, t.surface);
            if r < 4.5 {
                bad.push(format!("{name}: text on the surface is {r:.2}:1"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn errors_name_the_key() {
        let good = BUILT_IN.iter().find(|(n, _)| *n == "nord").unwrap().1;
        let e = parse("x", &good.replace("accent = ", "accnt = ")).unwrap_err();
        assert!(e.starts_with("roles.accnt: not a role"), "{e}");
        let e = parse("x", &good.replace("border_focused = \"nord8\"", "border_focused = \"nord88\"")).unwrap_err();
        assert!(e.starts_with("roles.border_focused: \"nord88\" is not"), "{e}");
        let e = parse("x", &good.replace("vote_no = ", "# vote_no = ")).unwrap_err();
        assert_eq!(e, "roles.vote_no: missing");
        let e = parse("x", &good.replace("nord0 = \"#2e3440\"", "nord0 = \"#2e344\"")).unwrap_err();
        assert!(e.starts_with("palette.nord0: \"#2e344\" is not #rrggbb"), "{e}");
        assert!(parse("x", "roles = 3").unwrap_err().starts_with("roles: should be a table"));
        assert!(parse("x", "[roles\n").is_err());
    }

    #[test]
    fn a_bad_user_theme_is_named_by_its_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("themes")).unwrap();
        let path = dir.path().join("themes/mine.toml");
        let nord = BUILT_IN.iter().find(|(n, _)| *n == "nord").unwrap().1;
        std::fs::write(&path, nord.replace("text = \"nord6\"", "text = \"#zzzzzz\"")).unwrap();
        let e = load("mine", Some(dir.path())).unwrap_err();
        assert_eq!(e, format!("{}: roles.text: \"#zzzzzz\" is not #rrggbb", path.display()));
        assert!(list(Some(dir.path())).contains("mine  "));
        assert!(load("nothing", Some(dir.path())).unwrap_err().contains("no theme called nothing"));
    }

    #[test]
    fn a_user_theme_replaces_a_built_in_one_and_config_picks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("themes")).unwrap();
        let nord = BUILT_IN.iter().find(|(n, _)| *n == "nord").unwrap().1;
        std::fs::write(dir.path().join("themes/classic.toml"), nord).unwrap();
        assert_eq!(load("classic", Some(dir.path())).unwrap().background, Theme::built_in("nord").background);
        std::fs::write(dir.path().join("config.toml"), "theme = \"gruvbox-dark\"\ntransparent_background = true\n").unwrap();
        let t = pick(None, Some(dir.path()), Depth::TrueColor).unwrap();
        assert_eq!(t.name, "gruvbox-dark");
        assert!(t.transparent_background && t.base().unwrap().bg == Some(Color::Reset));
        assert_eq!(pick(Some("kanagawa"), Some(dir.path()), Depth::TrueColor).unwrap().name, "kanagawa");
        assert_eq!(pick(None, None, Depth::TrueColor).unwrap().name, DEFAULT);
    }

    #[test]
    fn depths() {
        assert_eq!(nearest_256(0, 0, 0), 16);
        assert_eq!(nearest_256(255, 255, 255), 231);
        assert_eq!(nearest_256(255, 0, 0), 196);
        assert_eq!(nearest_256(0x1a, 0x1b, 0x26), 234);
        assert_eq!(nearest_256(128, 128, 128), 244);
        let t = Theme::built_in(DEFAULT);
        let i = t.for_depth(Depth::Indexed);
        assert!(matches!(i.background, Color::Indexed(_)) && i.senders.iter().all(|c| matches!(c, Color::Indexed(_))));
        let n = t.for_depth(Depth::None);
        assert!(n.background == Color::Reset && n.accent == Color::Reset && n.base().is_none());
        assert_eq!(Theme::built_in("classic").for_depth(Depth::Indexed).accent, Color::Cyan);
    }
}

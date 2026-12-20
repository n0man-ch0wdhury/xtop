//! `~/.xtop/config`: one `key = value` per line, `#` starts a comment.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq)]
pub struct Config {
    pub theme: Option<String>,
    pub delay: Option<u64>,
    pub tree: Option<bool>,
    pub mouse: Option<bool>,
}

pub fn path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(Path::new(&home).join(".xtop/config"))
}

/// Read the file. A missing file is an empty config; bad lines are skipped and reported.
pub fn load(path: &Path) -> (Config, Vec<String>) {
    match fs::read_to_string(path) {
        Ok(s) => parse(&s),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(e) => (Config::default(), vec![format!("cannot read {}: {e}", path.display())]),
    }
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split('#').next()?.split_once('=')?;
    Some((k.trim(), v.trim().trim_matches('"')))
}

fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut warnings = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.split('#').next().unwrap_or_default().trim().is_empty() {
            continue;
        }
        let ok = match key_value(line) {
            Some(("theme", v)) => {
                c.theme = Some(v.to_string());
                true
            }
            Some(("delay", v)) => v.parse().map(|d| c.delay = Some(d)).is_ok(),
            Some(("tree", v)) => v.parse().map(|b| c.tree = Some(b)).is_ok(),
            Some(("mouse", v)) => v.parse().map(|b| c.mouse = Some(b)).is_ok(),
            _ => false,
        };
        if !ok {
            warnings.push(format!("config line {}: cannot use '{}'", n + 1, line.trim()));
        }
    }
    (c, warnings)
}

/// Replace the theme setting and leave every other line as it is.
fn with_theme(text: &str, theme: &str) -> String {
    let new = format!("theme = {theme}");
    let is_theme = |l: &str| key_value(l).is_some_and(|(k, _)| k == "theme");
    let mut lines: Vec<&str> = text.lines().collect();
    // the last one wins when reading, so that is the one to change
    match lines.iter().rposition(|l| is_theme(l)) {
        Some(i) => lines[i] = &new,
        None => lines.push(&new),
    }
    lines.join("\n") + "\n"
}

pub fn save_theme(path: &Path, theme: &str) -> io::Result<()> {
    let old = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            "# xtop settings. Command-line options override them.\n# delay = 1000    # milliseconds\n# tree = false\n# mouse = true\n".into()
        }
        Err(e) => return Err(e),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // follow a symlinked config, then swap the file in one step so a crash cannot truncate it
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let tmp = target.with_extension(format!("tmp{}", std::process::id()));
    let res = fs::write(&tmp, with_theme(&old, theme)).and_then(|_| fs::rename(&tmp, &target));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_settings_and_reports_bad_lines() {
        let (c, w) = parse("# hi\n\ntheme = \"nord\" # blue\ndelay=500\ntree = true\nmouse = false\ndelay = fast\ncolour = red\n");
        assert_eq!(c, Config { theme: Some("nord".into()), delay: Some(500), tree: Some(true), mouse: Some(false) });
        assert_eq!(w.len(), 2);
        assert!(w[0].contains("line 7") && w[1].contains("line 8"));
    }

    #[test]
    fn changing_the_theme_keeps_other_lines() {
        assert_eq!(with_theme("# mine\ntheme = a\ndelay = 500\n", "b"), "# mine\ntheme = b\ndelay = 500\n");
        assert_eq!(with_theme("# theme = a\ntree = true", "b"), "# theme = a\ntree = true\ntheme = b\n");
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("xtop-config-test-{}", std::process::id()));
        let p = dir.join(".xtop/config");
        assert_eq!(load(&p), (Config::default(), vec![]));
        for t in ["dracula", "nord"] {
            save_theme(&p, t).unwrap();
            let (c, w) = load(&p);
            assert_eq!((c.theme.as_deref(), w.len()), (Some(t), 0));
        }
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "temporary file left behind");
        fs::remove_dir_all(&dir).unwrap();
    }
}

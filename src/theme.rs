use crate::term::Color;
use std::sync::OnceLock;

type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Theme {
    pub name: &'static str,
    /// Painted behind everything; `None` keeps the terminal's own background.
    pub bg: Option<Color>,
    pub fg: Color,
    pub dim: Color,
    pub faint: Color,
    pub border: Color,
    pub title: Color,
    pub accent: Color,
    pub sel_bg: Color,
    pub badge_fg: Color,
    pub grad: [Rgb; 3],
    pub rx: Rgb,
    pub tx: Rgb,
    pub mem: Rgb,
    pub cache: Rgb,
}

const fn c(r: u8, g: u8, b: u8) -> Color {
    Color::Rgb(r, g, b)
}

const BUILTIN: [Theme; 5] = [
    Theme {
        name: "xtop",
        bg: None,
        fg: c(205, 214, 244),
        dim: c(127, 132, 156),
        faint: c(62, 64, 84),
        border: c(88, 91, 112),
        title: c(203, 166, 247),
        accent: c(137, 180, 250),
        sel_bg: c(49, 50, 68),
        badge_fg: c(24, 24, 37),
        grad: [(166, 227, 161), (249, 226, 175), (243, 139, 168)],
        rx: (137, 220, 235),
        tx: (245, 194, 231),
        mem: (137, 180, 250),
        cache: (180, 190, 254),
    },
    Theme {
        name: "tokyo",
        bg: None,
        fg: c(192, 202, 245),
        dim: c(86, 95, 137),
        faint: c(41, 46, 66),
        border: c(59, 66, 97),
        title: c(187, 154, 247),
        accent: c(122, 162, 247),
        sel_bg: c(41, 46, 66),
        badge_fg: c(26, 27, 38),
        grad: [(158, 206, 106), (224, 175, 104), (247, 118, 142)],
        rx: (125, 207, 255),
        tx: (255, 158, 100),
        mem: (122, 162, 247),
        cache: (187, 154, 247),
    },
    Theme {
        name: "gruvbox",
        bg: None,
        fg: c(235, 219, 178),
        dim: c(146, 131, 116),
        faint: c(80, 73, 69),
        border: c(102, 92, 84),
        title: c(250, 189, 47),
        accent: c(131, 165, 152),
        sel_bg: c(60, 56, 54),
        badge_fg: c(40, 40, 40),
        grad: [(184, 187, 38), (250, 189, 47), (251, 73, 52)],
        rx: (142, 192, 124),
        tx: (211, 134, 155),
        mem: (131, 165, 152),
        cache: (211, 134, 155),
    },
    Theme {
        name: "nord",
        bg: None,
        fg: c(216, 222, 233),
        dim: c(97, 110, 136),
        faint: c(59, 66, 82),
        border: c(76, 86, 106),
        title: c(180, 142, 173),
        accent: c(136, 192, 208),
        sel_bg: c(59, 66, 82),
        badge_fg: c(46, 52, 64),
        grad: [(163, 190, 140), (235, 203, 139), (191, 97, 106)],
        rx: (136, 192, 208),
        tx: (180, 142, 173),
        mem: (129, 161, 193),
        cache: (143, 188, 187),
    },
    Theme {
        name: "mono",
        bg: None,
        fg: c(220, 220, 220),
        dim: c(130, 130, 130),
        faint: c(60, 60, 60),
        border: c(90, 90, 90),
        title: c(255, 255, 255),
        accent: c(200, 200, 200),
        sel_bg: c(50, 50, 50),
        badge_fg: c(20, 20, 20),
        grad: [(120, 120, 120), (180, 180, 180), (255, 255, 255)],
        rx: (200, 200, 200),
        tx: (150, 150, 150),
        mem: (200, 200, 200),
        cache: (140, 140, 140),
    },
];

/// Terminal palettes collected by theme.sh, one per line: name, background, foreground, 16 colours.
const PALETTES: &[u8] = include_bytes!("../themes/theme-sh.txt");

/// Bytes of one packed palette after the name and its length: background, foreground and
/// ANSI colours 1 to 6, the ones `from_palette` uses, 3 bytes each.
const COLOURS: usize = 8 * 3;

/// Field of a palette line, after the name, that packed colour `slot` comes from:
/// colour 0 (black) is skipped, and so are the bright colours 7 to 15.
const fn field(slot: usize) -> usize {
    if slot < 2 { slot } else { slot + 1 }
}

/// Whether the line starting at `i` holds a palette, and where it ends.
const fn line_at(s: &[u8], i: usize) -> (bool, usize) {
    let mut e = i;
    while e < s.len() && s[e] != b'\n' {
        e += 1;
    }
    (e > i && s[i] != b'#', e)
}

const fn packed_len(s: &[u8]) -> usize {
    let (mut i, mut n) = (0, 0);
    while i < s.len() {
        let (palette, e) = line_at(s, i);
        if palette {
            let mut j = i;
            while s[j] != b' ' {
                j += 1;
            }
            n += 1 + (j - i) + COLOURS;
        }
        i = e + 1;
    }
    n
}

const fn hex(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => 0,
    }
}

/// The palettes as bytes, worked out while compiling: per palette the length of its name,
/// the name, then 8 colours as red, green, blue. A fifth of the size of the text.
const fn pack<const N: usize>(s: &[u8]) -> [u8; N] {
    let mut out = [0u8; N];
    let (mut i, mut o) = (0, 0);
    while i < s.len() {
        let (palette, e) = line_at(s, i);
        if palette {
            let start = o;
            o += 1;
            let mut j = i;
            while s[j] != b' ' {
                out[o] = s[j];
                (o, j) = (o + 1, j + 1);
            }
            out[start] = (o - start - 1) as u8;
            let mut k = 0;
            while k < COLOURS {
                // fields are " rrggbb"; each pair of hex digits is one byte
                let at = j + 1 + field(k / 3) * 7 + (k % 3) * 2;
                out[o + k] = if at + 1 < e { hex(s[at]) << 4 | hex(s[at + 1]) } else { 0 };
                k += 1;
            }
            o += COLOURS;
        }
        i = e + 1;
    }
    out
}

static PACKED: [u8; packed_len(PALETTES)] = pack(PALETTES);

/// Name and colours of each palette.
fn palettes() -> &'static [(&'static str, &'static [u8])] {
    static INDEX: OnceLock<Vec<(&'static str, &'static [u8])>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let (mut v, mut i) = (Vec::new(), 0);
        while i < PACKED.len() {
            let n = PACKED[i] as usize;
            let name = std::str::from_utf8(&PACKED[i + 1..i + 1 + n]).unwrap_or_default();
            v.push((name, &PACKED[i + 1 + n..i + 1 + n + COLOURS]));
            i += 1 + n + COLOURS;
        }
        v
    })
}

pub fn count() -> usize {
    BUILTIN.len() + palettes().len()
}

pub fn name(i: usize) -> &'static str {
    match BUILTIN.get(i) {
        Some(t) => t.name,
        None => palettes()[i - BUILTIN.len()].0,
    }
}

pub fn get(i: usize) -> Theme {
    BUILTIN.get(i).copied().unwrap_or_else(|| {
        let (name, colours) = palettes()[i - BUILTIN.len()];
        from_palette(name, colours)
    })
}

pub fn theme_by_name(n: &str) -> Option<usize> {
    (0..count()).find(|&i| name(i).eq_ignore_ascii_case(n))
}

/// Indices of the themes whose name contains every word of `query`.
pub fn search(query: &str) -> Vec<usize> {
    let q = query.to_ascii_lowercase();
    (0..count()).filter(|&i| q.split_whitespace().all(|w| name(i).contains(w))).collect()
}

/// `x` to the power 2.4, for `x` in 0.04 to 1: the fifth root of `x`^12 by Newton's method.
/// Correctly rounded, and small: `powf` brings libm's tables into the binary.
fn pow_2_4(x: f32) -> f32 {
    #[cfg(test)]
    if tests::USE_POWF.get() {
        return x.powf(2.4);
    }
    let x = x as f64;
    let a = x.powi(12);
    let mut y = x * x;
    for _ in 0..12 {
        y = (4.0 * y + a / y.powi(4)) / 5.0;
    }
    y as f32
}

fn luminance((r, g, b): Rgb) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { pow_2_4((v + 0.055) / 1.055) }
    };
    0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
}

/// WCAG contrast ratio, 1.0 to 21.0.
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Move `col` towards black or white until it is readable on `bg`.
fn readable(col: Rgb, bg: Rgb, min: f32) -> Rgb {
    let (white, black) = ((255, 255, 255), (0, 0, 0));
    let end = if contrast(white, bg) > contrast(black, bg) { white } else { black };
    (0..=20).map(|i| lerp(col, end, i as f32 / 20.0)).find(|&c| contrast(c, bg) >= min).unwrap_or(end)
}

/// Map a terminal palette (background, foreground, ANSI colours 1 to 6) to the roles xtop draws with.
fn from_palette(name: &'static str, colours: &[u8]) -> Theme {
    let mut p = [(0, 0, 0); 8];
    for (slot, &[r, g, b]) in p.iter_mut().zip(colours.as_chunks::<3>().0) {
        *slot = (r, g, b);
    }
    let bg = p[0];
    let fg = readable(p[1], bg, 4.5);
    let ansi = |i: usize| readable(p[i + 1], bg, 3.0);
    let rgb = |c: Rgb| Color::Rgb(c.0, c.1, c.2);
    Theme {
        name,
        bg: Some(rgb(bg)),
        fg: rgb(fg),
        dim: rgb(readable(lerp(fg, bg, 0.4), bg, 3.0)),
        faint: rgb(lerp(bg, fg, 0.2)),
        border: rgb(lerp(bg, fg, 0.35)),
        title: rgb(ansi(5)),
        accent: rgb(ansi(4)),
        sel_bg: rgb(lerp(bg, fg, 0.13)),
        badge_fg: rgb(bg),
        grad: [ansi(2), ansi(3), ansi(1)],
        rx: ansi(6),
        tx: ansi(5),
        mem: ansi(4),
        cache: ansi(6),
    }
}

#[inline]
fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

impl Theme {
    /// Low -> mid -> high colour ramp for t in 0..=1.
    #[inline]
    pub fn ramp(&self, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let (r, g, b) = if t < 0.5 {
            lerp(self.grad[0], self.grad[1], t * 2.0)
        } else {
            lerp(self.grad[1], self.grad[2], (t - 0.5) * 2.0)
        };
        Color::Rgb(r, g, b)
    }

    /// Single-hue ramp from faint to `base`, used for network graphs.
    #[inline]
    pub fn hue(&self, base: Rgb, t: f32) -> Color {
        let f = match self.faint {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => (40, 40, 40),
        };
        let (r, g, b) = lerp(f, base, 0.35 + 0.65 * t.clamp(0.0, 1.0));
        Color::Rgb(r, g, b)
    }

    pub fn rgb(&self, c: Rgb) -> Color {
        Color::Rgb(c.0, c.1, c.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(c: Color) -> Rgb {
        match c {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => panic!("not an RGB colour"),
        }
    }

    #[test]
    fn palettes_are_well_formed_and_packed_exactly() {
        let text = std::str::from_utf8(PALETTES).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        assert!(lines.len() > 400);
        assert_eq!(lines.len(), palettes().len());
        for (l, (name, colours)) in lines.iter().zip(palettes()) {
            let f: Vec<&str> = l.split(' ').collect();
            assert_eq!(f.len(), 19, "{l}");
            assert!(f[1..].iter().all(|h| h.len() == 6 && u32::from_str_radix(h, 16).is_ok()), "{l}");
            assert_eq!(f[0], *name);
            let bytes: Vec<u8> = (0..8).flat_map(|k| u32::from_str_radix(f[1 + field(k)], 16).unwrap().to_be_bytes()[1..].to_vec()).collect();
            assert_eq!(&bytes, colours, "{l}");
        }
    }

    thread_local! {
        /// Makes `pow_2_4` use `powf`, on this test thread only.
        pub static USE_POWF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn power_is_close_to_powf_and_themes_come_out_the_same() {
        for v in 11..=255u8 {
            let x = (v as f32 / 255.0 + 0.055) / 1.055;
            let (a, b) = (pow_2_4(x), x.powf(2.4));
            assert!((a - b).abs() <= b * 1e-6, "{v}: {a} {b}");
        }
        for i in 0..count() {
            let ours = get(i);
            USE_POWF.set(true);
            let reference = get(i);
            USE_POWF.set(false);
            assert!(ours == reference, "{}", name(i));
        }
    }

    #[test]
    fn names_are_unique_and_resolve() {
        for i in 0..count() {
            assert_eq!(theme_by_name(&name(i).to_uppercase()), Some(i), "{}", name(i));
            assert_eq!(get(i).name, name(i));
        }
        assert_eq!(theme_by_name("no-such-theme"), None);
    }

    #[test]
    fn palette_themes_are_readable() {
        for i in BUILTIN.len()..count() {
            let t = get(i);
            let bg = raw(t.bg.unwrap());
            assert!(contrast(raw(t.fg), bg) >= 4.5, "{}", t.name);
            for c in [raw(t.dim), raw(t.title), raw(t.accent), t.grad[0], t.grad[1], t.grad[2], t.rx, t.tx, t.mem, t.cache] {
                assert!(contrast(c, bg) >= 3.0, "{} {c:?}", t.name);
            }
        }
    }

    #[test]
    fn search_matches_every_word() {
        assert_eq!(search("").len(), count());
        assert!(search("Light gruvbox").iter().all(|&i| name(i).contains("gruvbox") && name(i).contains("light")));
        assert!(!search("gruvbox light").is_empty());
        assert!(search("zzzz").is_empty());
    }
}

use ratatui::style::Color;

type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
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

pub const THEMES: [Theme; 5] = [
    Theme {
        name: "nova",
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

pub fn theme_by_name(name: &str) -> Option<usize> {
    THEMES.iter().position(|t| t.name.eq_ignore_ascii_case(name))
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

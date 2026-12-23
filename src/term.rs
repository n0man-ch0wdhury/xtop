//! The terminal layer: a grid of styled cells, text and boxes drawn into it, and a
//! terminal that shows a grid by sending only the cells that changed. Also raw mode and
//! the parsing of keys and mouse clicks. This replaces ratatui and crossterm in a few
//! hundred lines, which keeps the binary small.

use std::borrow::Cow;
use std::io::{self, Write};
use std::ops::{Index, IndexMut};
use std::time::Duration;

// --------------------------------------------------------------------- style

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Color {
    /// The terminal's own colour.
    #[default]
    Reset,
    Rgb(u8, u8, u8),
}

/// Colours and weight. A colour left as `None` keeps what the cell already has.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
}

impl Style {
    pub const fn new() -> Self {
        Style { fg: None, bg: None, bold: false }
    }
    pub const fn fg(mut self, c: Color) -> Self {
        self.fg = Some(c);
        self
    }
    pub const fn bg(mut self, c: Color) -> Self {
        self.bg = Some(c);
        self
    }
    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }
    /// This style with `o` laid over it.
    pub fn patch(self, o: Style) -> Self {
        Style { fg: o.fg.or(self.fg), bg: o.bg.or(self.bg), bold: self.bold || o.bold }
    }
}

// ---------------------------------------------------------------------- rect

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Rect { x, y, width, height }
    }
    pub fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }
    pub fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }
    /// The inside of a one-cell border.
    pub fn inner(self) -> Rect {
        if self.width < 2 || self.height < 2 {
            return Rect::new(self.x, self.y, 0, 0);
        }
        Rect::new(self.x + 1, self.y + 1, self.width - 2, self.height - 2)
    }
    /// Split into a left part `pct` percent wide, rounded, and the rest.
    pub fn split_x(self, pct: u16) -> (Rect, Rect) {
        self.split_w(self.pct(pct))
    }
    /// `pct` percent of the width, rounded.
    pub fn pct(self, pct: u16) -> u16 {
        ((self.width as u32 * pct as u32 + 50) / 100) as u16
    }
    /// The left `w` columns and the rest.
    pub fn split_w(self, w: u16) -> (Rect, Rect) {
        let w = w.min(self.width);
        (Rect { width: w, ..self }, Rect { x: self.x + w, width: self.width - w, ..self })
    }
    /// The top `h` rows and the rest.
    pub fn split_y(self, h: u16) -> (Rect, Rect) {
        let h = h.min(self.height);
        (Rect { height: h, ..self }, Rect { y: self.y + h, height: self.height - h, ..self })
    }
}

// ---------------------------------------------------------------------- text

/// Columns a character takes in a terminal: 0 for control and combining characters,
/// 2 for East Asian wide characters and emoji, 1 otherwise.
pub fn char_width(c: char) -> usize {
    let u = c as u32;
    if u < 0x20 || (0x7f..0xa0).contains(&u) {
        return 0;
    }
    if u < 0x300 {
        return 1;
    }
    let inside = |t: &[(u32, u32)]| t.iter().any(|&(a, b)| (a..=b).contains(&u));
    if inside(ZERO) {
        0
    } else if inside(WIDE) {
        2
    } else {
        1
    }
}

const ZERO: &[(u32, u32)] = &[
    (0x300, 0x36f), (0x483, 0x489), (0x591, 0x5bd), (0x610, 0x61a), (0x64b, 0x65f), (0x200b, 0x200f),
    (0x2028, 0x202e), (0x2060, 0x2064), (0x20d0, 0x20ff), (0xfe00, 0xfe0f), (0xfe20, 0xfe2f), (0xfeff, 0xfeff),
    (0xe0000, 0xe0fff),
];

const WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115f), (0x231a, 0x231b), (0x2329, 0x232a), (0x23e9, 0x23ec), (0x23f0, 0x23f0), (0x23f3, 0x23f3),
    (0x25fd, 0x25fe), (0x2614, 0x2615), (0x2648, 0x2653), (0x267f, 0x267f), (0x2693, 0x2693), (0x26a1, 0x26a1),
    (0x26aa, 0x26ab), (0x26bd, 0x26be), (0x26c4, 0x26c5), (0x26ce, 0x26ce), (0x26d4, 0x26d4), (0x26ea, 0x26ea),
    (0x26f2, 0x26f3), (0x26f5, 0x26f5), (0x26fa, 0x26fa), (0x26fd, 0x26fd), (0x2705, 0x2705), (0x270a, 0x270b),
    (0x2728, 0x2728), (0x274c, 0x274c), (0x274e, 0x274e), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27b0, 0x27b0), (0x27bf, 0x27bf), (0x2b1b, 0x2b1c), (0x2b50, 0x2b50), (0x2b55, 0x2b55), (0x2e80, 0x303e),
    (0x3041, 0x33ff), (0x3400, 0x4dbf), (0x4e00, 0x9fff), (0xa000, 0xa4cf), (0xa960, 0xa97f), (0xac00, 0xd7a3),
    (0xf900, 0xfaff), (0xfe10, 0xfe19), (0xfe30, 0xfe6f), (0xff00, 0xff60), (0xffe0, 0xffe6), (0x16fe0, 0x16fe4),
    (0x17000, 0x18aff), (0x1b000, 0x1b2ff), (0x1f004, 0x1f004), (0x1f0cf, 0x1f0cf), (0x1f18e, 0x1f18e),
    (0x1f191, 0x1f19a), (0x1f200, 0x1f251), (0x1f300, 0x1f64f), (0x1f680, 0x1f6ff), (0x1f7e0, 0x1f7eb),
    (0x1f90c, 0x1f9ff), (0x1fa70, 0x1faff), (0x20000, 0x3fffd),
];

pub fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// A run of text in one style.
#[derive(Clone, Debug)]
pub struct Span<'a> {
    pub content: Cow<'a, str>,
    pub style: Style,
}

impl<'a> Span<'a> {
    pub fn styled(content: impl Into<Cow<'a, str>>, style: Style) -> Self {
        Span { content: content.into(), style }
    }
    pub fn raw(content: impl Into<Cow<'a, str>>) -> Self {
        Span::styled(content, Style::new())
    }
    pub fn width(&self) -> usize {
        str_width(&self.content)
    }
}

/// One line of spans.
#[derive(Clone, Debug, Default)]
pub struct Line<'a> {
    pub spans: Vec<Span<'a>>,
}

impl<'a> Line<'a> {
    pub fn raw(s: &'a str) -> Self {
        Line { spans: vec![Span::raw(s)] }
    }
    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }
}

impl<'a> From<Vec<Span<'a>>> for Line<'a> {
    fn from(spans: Vec<Span<'a>>) -> Self {
        Line { spans }
    }
}

impl<'a> From<Span<'a>> for Line<'a> {
    fn from(s: Span<'a>) -> Self {
        Line { spans: vec![s] }
    }
}

// -------------------------------------------------------------------- buffer

/// One screen cell. A wide character is followed by a cell holding `'\0'`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { ch: ' ', fg: Color::Reset, bg: Color::Reset, bold: false }
    }
}

impl Cell {
    pub fn set_char(&mut self, c: char) -> &mut Self {
        self.ch = c;
        self
    }
    pub fn set_fg(&mut self, c: Color) -> &mut Self {
        self.fg = c;
        self
    }
    pub fn set_style(&mut self, s: Style) {
        if let Some(c) = s.fg {
            self.fg = c;
        }
        if let Some(c) = s.bg {
            self.bg = c;
        }
        self.bold |= s.bold;
    }
}

/// A grid of cells covering `area`. Indexed by absolute `(x, y)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub area: Rect,
    cells: Vec<Cell>,
}

impl Index<(u16, u16)> for Buffer {
    type Output = Cell;
    fn index(&self, (x, y): (u16, u16)) -> &Cell {
        &self.cells[self.offset(x, y)]
    }
}

impl IndexMut<(u16, u16)> for Buffer {
    fn index_mut(&mut self, (x, y): (u16, u16)) -> &mut Cell {
        let i = self.offset(x, y);
        &mut self.cells[i]
    }
}

impl Buffer {
    pub fn empty(area: Rect) -> Self {
        Buffer { area, cells: vec![Cell::default(); area.width as usize * area.height as usize] }
    }

    fn offset(&self, x: u16, y: u16) -> usize {
        assert!(x >= self.area.x && x < self.area.right() && y >= self.area.y && y < self.area.bottom(), "cell outside the buffer");
        (y - self.area.y) as usize * self.area.width as usize + (x - self.area.x) as usize
    }

    fn clip(&self, a: Rect) -> Rect {
        let b = self.area;
        let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
        let (x1, y1) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
        Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    /// Apply a style to every cell of `a`.
    pub fn set_style(&mut self, a: Rect, s: Style) {
        let a = self.clip(a);
        for y in a.y..a.bottom() {
            for x in a.x..a.right() {
                self[(x, y)].set_style(s);
            }
        }
    }

    /// Blank every cell of `a`.
    pub fn clear(&mut self, a: Rect) {
        let a = self.clip(a);
        for y in a.y..a.bottom() {
            for x in a.x..a.right() {
                self[(x, y)] = Cell::default();
            }
        }
    }

    /// Write at most `max_w` columns of `s`. Returns the column after the last one written.
    pub fn set_stringn(&mut self, x: u16, y: u16, s: &str, max_w: usize, style: Style) -> (u16, u16) {
        if y < self.area.y || y >= self.area.bottom() || x < self.area.x {
            return (x, y);
        }
        let end = (x as usize + max_w).min(self.area.right() as usize) as u16;
        let mut cx = x;
        for c in s.chars() {
            let w = char_width(c) as u16;
            if w == 0 {
                continue;
            }
            if cx + w > end {
                break;
            }
            let cell = &mut self[(cx, y)];
            cell.ch = c;
            cell.set_style(style);
            if w == 2 {
                let next = &mut self[(cx + 1, y)];
                next.ch = '\0';
                next.set_style(style);
            }
            cx += w;
        }
        (cx, y)
    }

    /// Write a line, cut at `max_w` columns. Returns the column after it.
    pub fn set_line(&mut self, x: u16, y: u16, line: &Line, max_w: u16) -> u16 {
        let end = x.saturating_add(max_w);
        let mut cx = x;
        for sp in &line.spans {
            cx = self.set_stringn(cx, y, &sp.content, end.saturating_sub(cx) as usize, sp.style).0;
        }
        cx
    }

    /// Lines from the top of `a`, one per row, left or right aligned.
    pub fn text(&mut self, a: Rect, lines: &[Line], right: bool) {
        for (i, l) in lines.iter().take(a.height as usize).enumerate() {
            let x = if right { a.right().saturating_sub(l.width() as u16).max(a.x) } else { a.x };
            self.set_line(x, a.y + i as u16, l, a.right() - x);
        }
    }

    /// Lines from the top of `a`, a long line carried on over the following rows.
    pub fn text_wrapped(&mut self, a: Rect, lines: &[Line]) {
        let (mut x, mut y) = (a.x, a.y);
        for l in lines {
            if y >= a.bottom() {
                return;
            }
            for sp in &l.spans {
                for c in sp.content.chars() {
                    let w = char_width(c) as u16;
                    if x + w > a.right() {
                        (x, y) = (a.x, y + 1);
                        if y >= a.bottom() {
                            return;
                        }
                    }
                    let mut b = [0; 4];
                    x = self.set_stringn(x, y, c.encode_utf8(&mut b), w as usize, sp.style).0;
                }
            }
            (x, y) = (a.x, y + 1);
        }
    }

    /// A rounded box with a title on the left of its top edge, and another on the right.
    /// Returns the inside.
    pub fn frame(&mut self, a: Rect, border: Style, left: &Line, right: Option<&Line>) -> Rect {
        let a = self.clip(a);
        if a.width < 2 || a.height < 2 {
            return a.inner();
        }
        let (x1, y1) = (a.right() - 1, a.bottom() - 1);
        for x in a.x + 1..x1 {
            self.set_stringn(x, a.y, "─", 1, border);
            self.set_stringn(x, y1, "─", 1, border);
        }
        for y in a.y + 1..y1 {
            self.set_stringn(a.x, y, "│", 1, border);
            self.set_stringn(x1, y, "│", 1, border);
        }
        for (x, y, c) in [(a.x, a.y, "╭"), (x1, a.y, "╮"), (a.x, y1, "╰"), (x1, y1, "╯")] {
            self.set_stringn(x, y, c, 1, border);
        }
        let left_end = self.set_line(a.x + 1, a.y, left, a.width - 2);
        if let Some(r) = right {
            let x = x1.saturating_sub(r.width() as u16).max(left_end);
            self.set_line(x, a.y, r, x1 - x);
        }
        a.inner()
    }

    /// A scrollbar thumb in column `x` from row `y`, `h` rows tall, for a list of `total`
    /// rows scrolled down by `pos`.
    pub fn scrollbar(&mut self, x: u16, y: u16, h: u16, total: usize, pos: usize, style: Style) {
        let (h_, total) = (h as usize, total.max(1));
        if total <= h_ || h == 0 {
            return;
        }
        let len = (h_ * h_ / total).max(1);
        let start = pos.min(total - h_) * (h_ - len) / (total - h_);
        for i in start..start + len {
            self.set_stringn(x, y + i as u16, "┃", 1, style);
        }
    }
}

// --------------------------------------------------------------------- input

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    F(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: Self = KeyModifiers(0);
    pub const CONTROL: Self = KeyModifiers(1);
    pub const ALT: Self = KeyModifiers(2);
    pub fn contains(self, o: Self) -> bool {
        self.0 & o.0 == o.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyEvent {
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        KeyEvent { code, modifiers }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseEventKind {
    Down(MouseButton),
    ScrollUp,
    ScrollDown,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MouseEvent {
    pub kind: MouseEventKind,
    pub column: u16,
    pub row: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    /// The terminal changed size, or a signal woke the wait: draw again.
    Resize,
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Decode what the terminal sent: characters, escape sequences for special keys, and SGR
/// mouse reports (`ESC [ < b ; x ; y M`).
pub fn parse(mut b: &[u8], out: &mut Vec<Event>) {
    while let Some(&c) = b.first() {
        let used = match c {
            0x1b => parse_escape(b, out),
            b'\r' | b'\n' => {
                out.push(key(KeyCode::Enter));
                1
            }
            b'\t' => {
                out.push(key(KeyCode::Tab));
                1
            }
            0x7f | 0x08 => {
                out.push(key(KeyCode::Backspace));
                1
            }
            1..=26 => {
                out.push(Event::Key(KeyEvent::new(KeyCode::Char((b'a' + c - 1) as char), KeyModifiers::CONTROL)));
                1
            }
            _ => {
                let n = match c {
                    0xc0..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf7 => 4,
                    _ => 1,
                }
                .min(b.len());
                if let Some(ch) = std::str::from_utf8(&b[..n]).ok().and_then(|s| s.chars().next()) {
                    out.push(key(KeyCode::Char(ch)));
                }
                n
            }
        };
        b = &b[used..];
    }
}

/// One escape sequence at the start of `b`. Returns how many bytes it took.
fn parse_escape(b: &[u8], out: &mut Vec<Event>) -> usize {
    match b.get(1) {
        None | Some(0x1b) => {
            out.push(key(KeyCode::Esc));
            1
        }
        Some(b'O') if b.len() > 2 => {
            let code = match b[2] {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                c @ b'P'..=b'S' => KeyCode::F(c - b'P' + 1),
                _ => return 3,
            };
            out.push(key(code));
            3
        }
        Some(b'[') => parse_csi(b, out),
        Some(&c) => {
            // Alt + key arrives as ESC and the key
            if c.is_ascii_graphic() || c == b' ' {
                out.push(Event::Key(KeyEvent::new(KeyCode::Char(c as char), KeyModifiers::ALT)));
                2
            } else {
                out.push(key(KeyCode::Esc));
                1
            }
        }
    }
}

fn parse_csi(b: &[u8], out: &mut Vec<Event>) -> usize {
    // parameters run until a final byte in @..~
    let Some(end) = b.iter().skip(2).position(|c| (0x40..=0x7e).contains(c)).map(|p| p + 2) else {
        return b.len();
    };
    let params = &b[2..end];
    let nums = || params.split(|&c| c == b';').map(|p| p.iter().filter(|c| c.is_ascii_digit()).fold(0u32, |n, &d| n * 10 + (d - b'0') as u32));
    let first = nums().next().unwrap_or(0);
    let code = match b[end] {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'Z' => KeyCode::BackTab,
        b'P'..=b'S' => KeyCode::F(b[end] - b'P' + 1),
        b'M' | b'm' if params.first() == Some(&b'<') => {
            let v: Vec<u32> = nums().collect();
            if let [btn, x, y] = v[..] {
                let kind = match (btn & !0x1c, b[end]) {
                    (64, _) => MouseEventKind::ScrollUp,
                    (65, _) => MouseEventKind::ScrollDown,
                    (0, b'M') if btn & 32 == 0 => MouseEventKind::Down(MouseButton::Left),
                    (1, b'M') if btn & 32 == 0 => MouseEventKind::Down(MouseButton::Middle),
                    (2, b'M') if btn & 32 == 0 => MouseEventKind::Down(MouseButton::Right),
                    _ => MouseEventKind::Other,
                };
                let at = |v: u32| v.saturating_sub(1).min(u16::MAX as u32) as u16;
                out.push(Event::Mouse(MouseEvent { kind, column: at(x), row: at(y) }));
            }
            return end + 1;
        }
        b'~' => match first {
            1 | 7 => KeyCode::Home,
            2 => KeyCode::Insert,
            3 => KeyCode::Delete,
            4 | 8 => KeyCode::End,
            5 => KeyCode::PageUp,
            6 => KeyCode::PageDown,
            11..=15 => KeyCode::F((first - 10) as u8),
            17..=21 => KeyCode::F((first - 11) as u8),
            23 | 24 => KeyCode::F((first - 12) as u8),
            _ => return end + 1,
        },
        _ => return end + 1,
    };
    out.push(key(code));
    end + 1
}

// ------------------------------------------------------------------ terminal

static SAVED: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

const ENTER: &str = "\x1b[?1049h\x1b[?25l\x1b[2J";
const LEAVE: &str = "\x1b[0m\x1b[?25h\x1b[?1049l";
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1006h";
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1002l\x1b[?1000l";

extern "C" fn on_winch(_: libc::c_int) {}

/// Put the terminal back the way it was. Safe to call more than once.
pub fn restore() {
    let mut out = io::stdout();
    let _ = out.write_all(MOUSE_OFF.as_bytes());
    let _ = out.write_all(LEAVE.as_bytes());
    let _ = out.flush();
    if let Some(t) = SAVED.get() {
        // SAFETY: t is the attribute set read from this same descriptor at start-up
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t) };
    }
}

/// Columns and rows of the terminal on stdout.
pub fn size() -> (u16, u16) {
    // SAFETY: TIOCGWINSZ fills a winsize, which is plain data
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 {
        (ws.ws_col, ws.ws_row)
    } else {
        (80, 24)
    }
}

/// The full-screen terminal. Leaving raw mode and the alternate screen happens on drop.
pub struct Terminal {
    shown: Buffer,
    out: Vec<u8>,
    input: Vec<u8>,
}

impl Terminal {
    pub fn open(mouse: bool) -> io::Result<Terminal> {
        // SAFETY: plain libc calls on stdin with a termios read from it
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            let _ = SAVED.set(t);
            libc::cfmakeraw(&mut t);
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t) != 0 {
                return Err(io::Error::last_os_error());
            }
            // a handler, so a resize interrupts the wait for input
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_winch as *const () as usize;
            libc::sigaction(libc::SIGWINCH, &sa, std::ptr::null_mut());
        }
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            prev(info);
        }));
        let mut out = io::stdout();
        out.write_all(ENTER.as_bytes())?;
        if mouse {
            out.write_all(MOUSE_ON.as_bytes())?;
        }
        out.flush()?;
        Ok(Terminal { shown: Buffer::empty(Rect::default()), out: Vec::new(), input: vec![0; 4096] })
    }

    /// A blank buffer the size of the terminal.
    pub fn frame(&self) -> Buffer {
        let (w, h) = size();
        Buffer::empty(Rect::new(0, 0, w, h))
    }

    /// Show `buf`, sending only the cells that differ from what is on screen.
    pub fn draw(&mut self, buf: Buffer) -> io::Result<()> {
        let o = &mut self.out;
        o.clear();
        let full = buf.area != self.shown.area;
        if full {
            o.extend_from_slice(b"\x1b[0m\x1b[2J");
        }
        let mut pen: Option<(Color, Color, bool)> = None;
        let mut at = None;
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let c = buf[(x, y)];
                if c.ch == '\0' || (!full && c == self.shown[(x, y)]) {
                    continue;
                }
                if at != Some((x, y)) {
                    let _ = write!(o, "\x1b[{};{}H", y + 1, x + 1);
                }
                if pen != Some((c.fg, c.bg, c.bold)) {
                    o.extend_from_slice(b"\x1b[0");
                    if c.bold {
                        o.extend_from_slice(b";1");
                    }
                    if let Color::Rgb(r, g, b) = c.fg {
                        let _ = write!(o, ";38;2;{r};{g};{b}");
                    }
                    if let Color::Rgb(r, g, b) = c.bg {
                        let _ = write!(o, ";48;2;{r};{g};{b}");
                    }
                    o.push(b'm');
                    pen = Some((c.fg, c.bg, c.bold));
                }
                let mut b = [0; 4];
                o.extend_from_slice(c.ch.encode_utf8(&mut b).as_bytes());
                at = Some((x + char_width(c.ch).max(1) as u16, y));
            }
        }
        self.shown = buf;
        let mut stdout = io::stdout().lock();
        stdout.write_all(o)?;
        stdout.flush()
    }

    /// Wait up to `timeout` for input. Returns what arrived, or a `Resize` when a signal
    /// cut the wait short.
    pub fn poll(&mut self, timeout: Duration) -> io::Result<Vec<Event>> {
        let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: one valid pollfd
        let r = unsafe { libc::poll(&mut fd, 1, ms) };
        let mut ev = Vec::new();
        if r < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(vec![Event::Resize]) } else { Err(e) };
        }
        if r > 0 {
            // SAFETY: reads into our own buffer, at most its length
            let n = unsafe { libc::read(libc::STDIN_FILENO, self.input.as_mut_ptr().cast(), self.input.len()) };
            match n {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n if n < 0 => {
                    let e = io::Error::last_os_error();
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
                n => parse(&self.input[..n as usize], &mut ev),
            }
        }
        Ok(ev)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(b: &[u8]) -> Vec<Event> {
        let mut v = Vec::new();
        parse(b, &mut v);
        v
    }

    #[test]
    fn keys_and_escape_sequences() {
        let k = |c| key(c);
        assert_eq!(keys(b"q\x1b[A\x1bOB\x1b[5~\x1b[6~\x1b[3~"), [k(KeyCode::Char('q')), k(KeyCode::Up), k(KeyCode::Down), k(KeyCode::PageUp), k(KeyCode::PageDown), k(KeyCode::Delete)]);
        assert_eq!(keys(b"\x1b"), [k(KeyCode::Esc)]);
        assert_eq!(keys(b"\x1bOP\x1b[15~\x1b[20~\x1b[1;5C"), [k(KeyCode::F(1)), k(KeyCode::F(5)), k(KeyCode::F(9)), k(KeyCode::Right)]);
        assert_eq!(keys(b"\x03"), [Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))]);
        assert_eq!(keys("é\r\x7f".as_bytes()), [k(KeyCode::Char('é')), k(KeyCode::Enter), k(KeyCode::Backspace)]);
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(
            keys(b"\x1b[<0;10;5M\x1b[<0;10;5m\x1b[<65;1;1M"),
            [
                Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 9, row: 4 }),
                Event::Mouse(MouseEvent { kind: MouseEventKind::Other, column: 9, row: 4 }),
                Event::Mouse(MouseEvent { kind: MouseEventKind::ScrollDown, column: 0, row: 0 }),
            ]
        );
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut b = Buffer::empty(Rect::new(0, 0, 6, 1));
        let (end, _) = b.set_stringn(0, 0, "a中\u{301}bcdef", 5, Style::new());
        assert_eq!(end, 5);
        assert_eq!([b[(0, 0)].ch, b[(1, 0)].ch, b[(2, 0)].ch, b[(3, 0)].ch, b[(4, 0)].ch], ['a', '中', '\0', 'b', 'c']);
        // a wide character that does not fit is left out
        assert_eq!(b.set_stringn(0, 0, "ab中", 3, Style::new()).0, 2);
    }

    #[test]
    fn box_titles_and_scrollbar() {
        let mut b = Buffer::empty(Rect::new(0, 0, 12, 4));
        let inner = b.frame(b.area, Style::new(), &Line::raw("ab"), Some(&Line::raw("xy")));
        assert_eq!(inner, Rect::new(1, 1, 10, 2));
        let row: String = (0..12).map(|x| b[(x, 0)].ch).collect();
        assert_eq!(row, "╭ab──────xy╮");
        b.scrollbar(11, 1, 2, 4, 2, Style::new());
        assert_eq!((b[(11, 1)].ch, b[(11, 2)].ch), ('│', '┃'));
    }
}

mod app;
mod collect;
mod config;
mod theme;
mod ui;

use app::App;
use ratatui::Terminal;
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::style::{Color, Modifier};
use std::io::{self, Write};
use std::time::{Duration, Instant};

const HELP: &str = "\
xtop - fast, modern terminal system monitor

USAGE: xtop [OPTIONS]

OPTIONS:
  -d, --delay <ms>       refresh interval in milliseconds (default 1000, 250 to 10000)
      --theme <name>     colour theme (default xtop), press T in xtop to browse them
      --list-themes      print all theme names and exit
      --tree             start in process tree view
      --no-mouse         do not capture the mouse
      --snapshot <WxH>   render a single frame as ANSI text and exit (for docs and tests)
      --keys <list>      with --snapshot or --bench: comma separated keys to press first, e.g. t,down,enter
      --bench <N>        run N refresh+render cycles headless and print timings
  -h, --help             show this help
  -V, --version          show the version

Settings are read from ~/.xtop/config; options given here override them.
";

struct Opts {
    delay: u64,
    theme: usize,
    tree: bool,
    mouse: bool,
    snapshot: Option<(u16, u16)>,
    keys: String,
    bench: Option<u32>,
    warning: Option<String>,
}

/// Keep the refresh interval in the same range the `+` and `-` keys allow. An unbounded
/// value would overflow `Instant + Duration` in the event loop.
fn clamp_delay(ms: u64) -> u64 {
    ms.clamp(250, 10_000)
}

/// Print a usage error and exit with status 2, like other command-line tools.
fn usage_error(msg: &str) -> ! {
    eprintln!("xtop: {msg}\nTry 'xtop --help' for more information.");
    std::process::exit(2);
}

/// The value after an option, or a usage error if it is missing.
fn value(it: &mut impl Iterator<Item = String>, opt: &str) -> String {
    it.next().unwrap_or_else(|| usage_error(&format!("option '{opt}' needs a value")))
}

/// Parse a number given to an option, or exit with a usage error.
fn number<T: std::str::FromStr>(v: &str, opt: &str) -> T {
    v.parse().unwrap_or_else(|_| usage_error(&format!("option '{opt}' needs a number, got '{v}'")))
}

/// Parse `WxH`, each side 1 to 1000.
fn size(v: &str) -> Option<(u16, u16)> {
    let (w, h) = v.split_once('x')?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    ((1..=1000).contains(&w) && (1..=1000).contains(&h)).then_some((w, h))
}

fn parse_args() -> Opts {
    let (cfg, mut warnings) = config::path().map(|p| config::load(&p)).unwrap_or_default();
    let theme = cfg.theme.as_deref().and_then(|n| {
        let i = theme::theme_by_name(n);
        if i.is_none() {
            warnings.push(format!("config: unknown theme '{n}'"));
        }
        i
    });
    let mut o = Opts {
        delay: clamp_delay(cfg.delay.unwrap_or(1000)),
        theme: theme.unwrap_or(0),
        tree: cfg.tree.unwrap_or(false),
        mouse: cfg.mouse.unwrap_or(true),
        snapshot: None,
        keys: String::new(),
        bench: None,
        warning: warnings.into_iter().next(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("xtop {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-d" | "--delay" => o.delay = clamp_delay(number(&value(&mut it, &a), &a)),
            "--theme" => {
                let n = value(&mut it, &a);
                match theme::theme_by_name(&n) {
                    Some(i) => o.theme = i,
                    None => usage_error(&format!("unknown theme '{n}', see xtop --list-themes")),
                }
            }
            "--list-themes" => {
                let names: String = (0..theme::count()).map(|i| format!("{}\n", theme::name(i))).collect();
                let _ = io::stdout().write_all(names.as_bytes()); // a closed pipe is fine here
                std::process::exit(0);
            }
            "--tree" => o.tree = true,
            "--no-mouse" => o.mouse = false,
            "--snapshot" => {
                let v = value(&mut it, &a);
                o.snapshot = Some(size(&v).unwrap_or_else(|| usage_error(&format!("option '--snapshot' needs a size like 160x48, got '{v}'"))));
            }
            "--keys" => o.keys = value(&mut it, &a),
            "--bench" => o.bench = Some(number::<u32>(&value(&mut it, &a), &a).max(1)),
            other => usage_error(&format!("unknown option '{other}'")),
        }
    }
    o
}

fn main() -> io::Result<()> {
    let o = parse_args();
    let mut app = App::new(Duration::from_millis(o.delay), o.theme, o.mouse);
    app.tree = o.tree;
    if let Some(w) = o.warning {
        app.flash(w);
    }
    if let Some(n) = o.bench {
        return bench(&mut app, n, &o.keys);
    }
    match o.snapshot {
        Some((w, h)) => snapshot(&mut app, w, h, &o.keys),
        None => {
            app.config = config::path();
            run_tui(&mut app)
        }
    }
}

fn run_tui(app: &mut App) -> io::Result<()> {
    // ratatui::init panics without a terminal (xtop | less, cron, ssh without -t)
    let tty = unsafe { libc::isatty(libc::STDIN_FILENO) == 1 && libc::isatty(libc::STDOUT_FILENO) == 1 };
    if !tty {
        eprintln!("xtop: needs a terminal; for text output use --snapshot <WxH>");
        std::process::exit(1);
    }
    let mut terminal = ratatui::try_init()?;
    if app.mouse {
        execute!(io::stdout(), EnableMouseCapture)?;
    }
    let res = event_loop(&mut terminal, app);
    if app.mouse {
        let _ = execute!(io::stdout(), DisableMouseCapture);
    }
    ratatui::restore();
    res
}

fn event_loop(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, app: &mut App) -> io::Result<()> {
    let mut dirty = true;
    let mut next = Instant::now() + app.interval;
    while !app.quit {
        if dirty {
            terminal.draw(|f| ui::draw(f, app))?;
            dirty = false;
        }
        let wait = next.saturating_duration_since(Instant::now());
        if event::poll(wait)? {
            loop {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => app.on_key(k),
                    Event::Mouse(m) => app.on_mouse(m),
                    _ => {}
                }
                dirty = true;
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if Instant::now() >= next {
            app.refresh();
            dirty = true;
            next = Instant::now() + app.interval;
        }
    }
    Ok(())
}

/// Press the keys of a comma separated list, as given to `--keys`.
fn press_keys(app: &mut App, keys: &str) {
    for k in keys.split(',').filter(|k| !k.is_empty()) {
        let code = match k {
            "enter" => KeyCode::Enter,
            "esc" => KeyCode::Esc,
            "down" => KeyCode::Down,
            "up" => KeyCode::Up,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pgdn" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "backspace" => KeyCode::Backspace,
            "space" => KeyCode::Char(' '),
            "comma" => KeyCode::Char(','),
            c if c.chars().count() == 1 => KeyCode::Char(c.chars().next().unwrap()),
            _ => continue,
        };
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
}

/// Render one frame into an off-screen buffer and print it with ANSI colours.
fn snapshot(app: &mut App, w: u16, h: u16, keys: &str) -> io::Result<()> {
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(200));
        app.refresh();
    }
    press_keys(app, keys);
    if app.sys.procs.io_on() {
        // a key switched per-process I/O on: rates need a second sample
        std::thread::sleep(Duration::from_millis(500));
        app.refresh();
    }
    if let Some(n) = std::env::var("XTOP_FAKE_CORES").ok().and_then(|v| v.parse::<usize>().ok()) {
        // test hook: pretend the machine has many cores to exercise the CPU panel layout
        let c = &mut app.sys.cpu;
        c.ncpu = n;
        c.cores = (0..n).map(|i| ((i * 37) % 101) as f32).collect();
        c.core_ids = (0..n as u32).collect();
        c.freq_mhz = vec![3200; n];
    }
    let mut term = Terminal::new(TestBackend::new(w, h)).expect("test backend");
    term.draw(|f| ui::draw(f, app)).expect("draw");
    let buf = term.backend().buffer();
    let mut out = String::new();
    for y in 0..h {
        let mut last = (Color::Reset, Color::Reset, Modifier::empty());
        for x in 0..w {
            let c = &buf[(x, y)];
            let cur = (c.fg, c.bg, c.modifier);
            if cur != last {
                out.push_str("\x1b[0m");
                if cur.2.contains(Modifier::BOLD) {
                    out.push_str("\x1b[1m");
                }
                if let Color::Rgb(r, g, b) = cur.0 {
                    out.push_str(&format!("\x1b[38;2;{r};{g};{b}m"));
                }
                if let Color::Rgb(r, g, b) = cur.1 {
                    out.push_str(&format!("\x1b[48;2;{r};{g};{b}m"));
                }
                last = cur;
            }
            out.push_str(c.symbol());
        }
        out.push_str("\x1b[0m\n");
    }
    io::stdout().write_all(out.as_bytes())
}

/// Headless timing of the three stages of one frame: collect, sort/filter, render.
fn bench(app: &mut App, n: u32, keys: &str) -> io::Result<()> {
    press_keys(app, keys);
    let mut term = Terminal::new(TestBackend::new(200, 60)).expect("test backend");
    let (mut t_collect, mut t_rows, mut t_draw) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    for _ in 0..n {
        let t = Instant::now();
        app.sys.refresh();
        t_collect += t.elapsed();
        let t = Instant::now();
        app.rebuild();
        t_rows += t.elapsed();
        let t = Instant::now();
        term.draw(|f| ui::draw(f, app)).expect("draw");
        t_draw += t.elapsed();
        std::thread::sleep(Duration::from_millis(2));
    }
    let us = |d: Duration| d.as_secs_f64() * 1e6 / n as f64;
    println!("processes: {}", app.sys.procs.map.len());
    println!("collect /proc: {:>8.0} us", us(t_collect));
    println!("sort + filter: {:>8.0} us", us(t_rows));
    println!("render frame:  {:>8.0} us", us(t_draw));
    println!("total / frame: {:>8.0} us", us(t_collect + t_rows + t_draw));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_delays() {
        assert_eq!(size("160x48"), Some((160, 48)));
        for bad in ["80x", "x24", "0x10", "10x0", "2000x10", "80*24", ""] {
            assert_eq!(size(bad), None, "{bad}");
        }
        assert_eq!((clamp_delay(0), clamp_delay(500), clamp_delay(u64::MAX)), (250, 500, 10_000));
    }
}

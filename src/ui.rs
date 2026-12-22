use crate::app::{App, Mode, Row, SIGNALS, SortKey};
use crate::collect::{Proc, clk_tck};
use crate::theme::{self, Theme};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap};
use std::collections::VecDeque;

// ------------------------------------------------------------------ helpers

pub fn fmt_bytes(b: u64) -> String {
    const U: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 5 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b}B")
    } else if v < 10.0 {
        format!("{v:.1}{}", U[i])
    } else {
        format!("{v:.0}{}", U[i])
    }
}

fn fmt_rate(r: f64) -> String {
    format!("{}/s", fmt_bytes(r as u64))
}

fn fmt_uptime(s: f64) -> String {
    let s = s as u64;
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h {m:02}m")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m {:02}s", s % 60)
    }
}

fn fmt_cpu_time(ticks: u64, tck: f64) -> String {
    let t = tck as u64;
    let secs = ticks / t;
    let cs = (ticks % t) * 100 / t;
    if secs >= 3600 {
        format!("{}h{:02}m", secs / 3600, secs % 3600 / 60)
    } else {
        format!("{}:{:02}.{:02}", secs / 60, secs % 60, cs)
    }
}

fn put(buf: &mut Buffer, x: u16, y: u16, max_w: u16, s: &str, style: Style) {
    if max_w > 0 {
        buf.set_stringn(x, y, s, max_w as usize, style);
    }
}

fn put_right(buf: &mut Buffer, right: u16, y: u16, s: &str, style: Style) {
    let w = s.chars().count() as u16;
    put(buf, right.saturating_sub(w), y, w, s, style);
}

fn panel<'a>(th: &Theme, title: &'a str, extra: Option<String>, right: Vec<Span<'a>>) -> Block<'a> {
    let mut left = vec![
        Span::styled(" ", Style::new()),
        Span::styled(title, Style::new().fg(th.title).add_modifier(Modifier::BOLD)),
    ];
    if let Some(e) = extra {
        left.push(Span::styled(format!("  {e}"), Style::new().fg(th.dim)));
    }
    left.push(Span::raw(" "));
    let mut b = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(th.border))
        .title_top(Line::from(left));
    if !right.is_empty() {
        let mut r = vec![Span::raw(" ")];
        r.extend(right);
        r.push(Span::raw(" "));
        b = b.title_top(Line::from(r).right_aligned());
    }
    b
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

// ------------------------------------------------------------------ graphics

const DOTS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

/// Braille area graph, two samples per cell column, four dot rows per cell row.
/// `invert` draws from the top edge down (used for the upload half of the network view).
fn braille_graph(buf: &mut Buffer, a: Rect, data: &VecDeque<f32>, max: f32, invert: bool, color: &dyn Fn(f32) -> Color) {
    if a.width == 0 || a.height == 0 {
        return;
    }
    let cols = a.width as usize * 2;
    let n = data.len() as isize;
    let max = max.max(1e-6);
    let dots = a.height as usize * 4;
    for cx in 0..a.width as usize {
        for cy in 0..a.height as usize {
            let mut bits = 0u8;
            for (sub, sub_dots) in DOTS.iter().enumerate() {
                let di = n - cols as isize + (cx * 2 + sub) as isize;
                if di < 0 {
                    continue;
                }
                let v = data[di as usize];
                let h = (((v / max).clamp(0.0, 1.0) * dots as f32).ceil() as usize).max(1);
                for (r, &dot) in sub_dots.iter().enumerate() {
                    let from_base = if invert { cy * 4 + r } else { (a.height as usize - 1 - cy) * 4 + (3 - r) };
                    if from_base < h {
                        bits |= dot;
                    }
                }
            }
            if bits != 0 {
                let rowpos = if invert { cy } else { a.height as usize - 1 - cy };
                let ratio = (rowpos as f32 + 0.5) / a.height as f32;
                let cell = &mut buf[(a.x + cx as u16, a.y + cy as u16)];
                cell.set_char(char::from_u32(0x2800 + bits as u32).unwrap_or(' ')).set_fg(color(ratio));
            }
        }
    }
}

/// Thin gradient meter: `━` for the filled part, `╸` for a half cell, dim `━` for the rest.
fn hbar(buf: &mut Buffer, x: u16, y: u16, w: u16, frac: f32, th: &Theme, color: &dyn Fn(f32) -> Color) {
    if w == 0 {
        return;
    }
    let half = (frac.clamp(0.0, 1.0) * w as f32 * 2.0).round() as u16;
    for i in 0..w {
        let (ch, fg) = if i * 2 + 2 <= half {
            ('━', color((i as f32 + 0.5) / w as f32))
        } else if i * 2 + 1 == half {
            ('╸', color((i as f32 + 0.5) / w as f32))
        } else {
            ('━', th.faint)
        };
        buf[(x + i, y)].set_char(ch).set_fg(fg);
    }
}

#[allow(clippy::too_many_arguments)]
fn meter_line(
    buf: &mut Buffer,
    r: Rect,
    y: u16,
    label: &str,
    label_w: u16,
    frac: f32,
    value: &str,
    th: &Theme,
    color: &dyn Fn(f32) -> Color,
) {
    let vlen = value.chars().count() as u16;
    put(buf, r.x, y, label_w, label, Style::new().fg(th.dim));
    let bar_x = r.x + label_w + 1;
    let bar_w = r.width.saturating_sub(label_w + 2 + vlen).max(3);
    hbar(buf, bar_x, y, bar_w, frac, th, color);
    put_right(buf, r.x + r.width, y, value, Style::new().fg(th.fg));
}

/// Pressure for a panel title: how much of the last 10 seconds tasks spent waiting.
fn stall(pct: Option<f32>, th: &Theme) -> Option<Span<'static>> {
    let pct = pct?;
    let color = if pct < 1.0 { th.dim } else { th.ramp(pct / 40.0) };
    Some(Span::styled(format!("  stall {pct:.0}%"), Style::new().fg(color)))
}

// -------------------------------------------------------------------- layout

fn paint_bg(f: &mut Frame, a: Rect, th: &Theme) {
    if let Some(bg) = th.bg {
        f.buffer_mut().set_style(a, Style::new().bg(bg));
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let th = app.theme();
    let area = f.area();
    paint_bg(f, area, &th);
    let [hdr, body, foot] = Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1)]).areas(area);

    let hb = body.height;
    let ncpu = app.sys.cpu.ncpu as u16;
    let want_top = ncpu.div_ceil(2) + 2;
    let mut top_h = if hb >= 18 { want_top.clamp(8, 14) } else { 0 };
    let mut mid_h = if hb >= 34 { 9 } else if hb >= 28 { 7 } else { 0 };
    while hb.saturating_sub(top_h + mid_h) < 9 && (top_h > 0 || mid_h > 0) {
        if mid_h > 0 { mid_h = 0 } else { top_h = 0 }
    }
    let [top, mid, procs] = Layout::vertical([Constraint::Length(top_h), Constraint::Length(mid_h), Constraint::Min(5)]).areas(body);

    // the process list geometry must be known before drawing (selection scroll, mouse hit-testing)
    let list_inner = Block::bordered().inner(procs);
    let list_area = Rect::new(list_inner.x, list_inner.y + 1, list_inner.width, list_inner.height.saturating_sub(1));
    app.list_area = list_area;
    app.fit_scroll(list_area.height as usize);
    let app: &mut App = app;

    draw_header(f, hdr, app, &th);
    if top.height > 0 {
        if top.width >= 90 {
            let [c, m] = Layout::horizontal([Constraint::Percentage(62), Constraint::Min(0)]).areas(top);
            draw_cpu(f, c, app, &th);
            draw_mem(f, m, app, &th);
        } else {
            draw_cpu(f, top, app, &th);
        }
    }
    if mid.height > 0 {
        if mid.width >= 130 {
            let [d, n, s] = Layout::horizontal([Constraint::Percentage(36), Constraint::Percentage(34), Constraint::Percentage(30)]).areas(mid);
            draw_disks(f, d, app, &th);
            draw_net(f, n, app, &th);
            draw_hw(f, s, app, &th);
        } else if mid.width >= 90 {
            let [d, n] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(mid);
            draw_disks(f, d, app, &th);
            draw_net(f, n, app, &th);
        } else {
            draw_net(f, mid, app, &th);
        }
    }
    draw_procs(f, procs, app, &th);
    draw_footer(f, foot, app, &th);

    match &app.mode {
        Mode::Help => draw_help(f, area, &th),
        Mode::Themes { query, hits, sel, .. } => draw_themes(f, area, query, hits, *sel, &th),
        Mode::Kill { sel, pid, .. } => draw_kill(f, area, app, *sel, *pid, &th),
        Mode::Detail { pid, cwd, exe } => draw_detail(f, area, app, *pid, cwd, exe, &th),
        _ => {}
    }
}

// -------------------------------------------------------------------- header

fn draw_header(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let s = &app.sys;
    let badge = Style::new().fg(th.badge_fg).bg(th.accent).add_modifier(Modifier::BOLD);
    let left = Line::from(vec![
        Span::styled(" ◆ xtop ", badge),
        Span::styled(format!("  {}", s.host), Style::new().fg(th.fg).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  linux {}", s.kernel), Style::new().fg(th.dim)),
    ]);
    let d = Style::new().fg(th.dim);
    let lf = s.cpu.load[0] / s.cpu.ncpu.max(1) as f32;
    // groups are listed in display order; the ones at the end are dropped first on narrow terminals
    let mut groups: Vec<Vec<Span>> = vec![
        vec![Span::styled("up ", d), Span::styled(fmt_uptime(s.cpu.uptime), Style::new().fg(th.fg)), Span::raw("   ")],
        vec![
            Span::styled("load ", d),
            Span::styled(format!("{:.2} {:.2} {:.2}", s.cpu.load[0], s.cpu.load[1], s.cpu.load[2]), Style::new().fg(th.ramp(lf))),
            Span::raw("   "),
        ],
        vec![
            Span::styled("tasks ", d),
            Span::styled(format!("{}", s.procs.map.len()), Style::new().fg(th.fg)),
            Span::styled(format!(" ({} thr, {} run)", s.procs.total_threads, s.procs.running), d),
            Span::raw("   "),
        ],
    ];
    if s.hw.battery.present {
        let b = &s.hw.battery;
        let col = th.ramp(1.0 - b.pct as f32 / 100.0);
        groups.push(vec![
            Span::styled("bat ", d),
            Span::styled(format!("{}%{}", b.pct, if b.charging { " ⚡" } else { "" }), Style::new().fg(col)),
            Span::raw("   "),
        ]);
    }
    if let Some(t) = s.hw.cpu_temp() {
        groups.push(vec![Span::styled(format!("{t:.0}°C"), Style::new().fg(th.ramp((t - 35.0) / 55.0))), Span::raw(" ")]);
    }
    let width = |g: &[Vec<Span>]| g.iter().flatten().map(|sp| sp.content.chars().count()).sum::<usize>();
    let min_left = 14 + s.host.chars().count();
    while !groups.is_empty() && width(&groups) + min_left > a.width as usize {
        groups.pop();
    }
    let rw = width(&groups) as u16;
    let [l, r] = Layout::horizontal([Constraint::Min(0), Constraint::Length(rw)]).areas(a);
    f.render_widget(Paragraph::new(left), l);
    f.render_widget(Paragraph::new(Line::from(groups.into_iter().flatten().collect::<Vec<_>>())).alignment(Alignment::Right), r);
}

// ----------------------------------------------------------------------- CPU

fn draw_cpu(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let c = &app.sys.cpu;
    let mut right = vec![Span::styled(format!("{:.0}%", c.total), Style::new().fg(th.ramp(c.total / 100.0)).add_modifier(Modifier::BOLD))];
    if let Some(mhz) = c.avg_freq_mhz() {
        right.push(Span::styled(format!("  {:.2} GHz", mhz as f32 / 1000.0), Style::new().fg(th.dim)));
    }
    right.extend(stall(app.sys.pressure.cpu, th));
    let right_w: usize = right.iter().map(|s| s.content.chars().count()).sum();
    let block = panel(th, "CPU", Some(trunc(&c.model, (a.width as usize).saturating_sub(right_w + 12))), right);
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.width < 10 || inner.height < 2 {
        return;
    }

    // Per-core meters on the right. When they do not all fit, fall back to a compact
    // strip of one coloured bar glyph per core.
    const COL_W: u16 = 17;
    let need_cols = (c.ncpu as u16).div_ceil(inner.height);
    let max_cols = inner.width * 55 / 100 / COL_W;
    let compact = need_cols > max_cols;
    let cols = if compact { 0 } else { need_cols };
    let bars_w = if compact { inner.width * 40 / 100 } else { cols * COL_W };
    let graph_w = inner.width.saturating_sub(bars_w + if bars_w > 0 { 1 } else { 0 });
    let buf = f.buffer_mut();

    let g = Rect::new(inner.x, inner.y, graph_w, inner.height - 1);
    let ramp = |t: f32| th.ramp(t);
    braille_graph(buf, g, &c.hist.v, 100.0, false, &ramp);
    let stat = Line::from(vec![
        Span::styled("user ", Style::new().fg(th.dim)),
        Span::styled(format!("{:>4.1}%", c.user), Style::new().fg(th.fg)),
        Span::styled("  sys ", Style::new().fg(th.dim)),
        Span::styled(format!("{:>4.1}%", c.system), Style::new().fg(th.fg)),
        Span::styled("  iowait ", Style::new().fg(th.dim)),
        Span::styled(format!("{:>4.1}%", c.iowait), Style::new().fg(th.fg)),
        Span::styled(format!("  {} threads", c.ncpu), Style::new().fg(th.dim)),
    ]);
    buf.set_line(inner.x, inner.y + inner.height - 1, &stat, graph_w);

    let bx = inner.x + graph_w + 1;
    if compact && bars_w >= 8 {
        const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let per_row = ((bars_w - 4) / 2).max(1) as usize;
        for (i, &u) in c.cores.iter().enumerate() {
            let (row, col) = ((i / per_row) as u16, (i % per_row) as u16);
            if row >= inner.height {
                break;
            }
            let y = inner.y + row;
            if col == 0 {
                let n = c.core_ids.get(i).map_or(i, |&n| n as usize);
                put(buf, bx, y, 3, &format!("{n:>3}"), Style::new().fg(th.dim));
            }
            let lvl = ((u / 100.0).clamp(0.0, 1.0) * 7.0).round() as usize;
            buf[(bx + 4 + col * 2, y)].set_char(LEVELS[lvl]).set_fg(th.ramp(u / 100.0));
        }
    } else if cols > 0 {
        for (i, &u) in c.cores.iter().enumerate() {
            let (col, row) = (i as u16 / inner.height, i as u16 % inner.height);
            let x = bx + col * COL_W;
            let y = inner.y + row;
            let n = c.core_ids.get(i).map_or(i, |&n| n as usize);
            put(buf, x, y, 2, &format!("{n:>2}"), Style::new().fg(th.dim));
            hbar(buf, x + 3, y, 8, u / 100.0, th, &ramp);
            put(buf, x + 12, y, 4, &format!("{u:>3.0}%"), Style::new().fg(th.ramp(u / 100.0)));
        }
    }
}

// -------------------------------------------------------------------- memory

fn draw_mem(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let m = &app.sys.mem;
    let pct = m.used() as f32 * 100.0 / m.total.max(1) as f32;
    let mut right = vec![Span::styled(format!("{pct:.0}% of {}", fmt_bytes(m.total)), Style::new().fg(th.dim))];
    right.extend(stall(app.sys.pressure.mem, th));
    let block = panel(th, "Memory", None, right);
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.height == 0 || inner.width < 12 {
        return;
    }
    let buf = f.buffer_mut();
    let t = m.total.max(1) as f32;
    let mem_c = th.rgb(th.mem);
    let cache_c = th.rgb(th.cache);
    let mut rows: Vec<(&str, f32, String, Color)> = vec![
        ("Used", m.used() as f32 / t, fmt_bytes(m.used()), mem_c),
        ("Cache", m.cached as f32 / t, fmt_bytes(m.cached), cache_c),
        ("Free", m.free as f32 / t, fmt_bytes(m.free), th.ramp(0.0)),
    ];
    if m.swap_total > 0 {
        let st = m.swap_total as f32;
        rows.push(("Swap", m.swap_used() as f32 / st, format!("{}/{}", fmt_bytes(m.swap_used()), fmt_bytes(m.swap_total)), th.ramp(m.swap_used() as f32 / st)));
    }
    let n = (rows.len() as u16).min(inner.height.saturating_sub(if inner.height > 6 { 3 } else { 0 }).max(1));
    for (i, (label, frac, val, col)) in rows.iter().take(n as usize).enumerate() {
        let col = *col;
        let flat = move |_t: f32| col;
        meter_line(buf, inner, inner.y + i as u16, label, 5, *frac, val, th, &flat);
    }
    if inner.height > n + 1 {
        let g = Rect::new(inner.x, inner.y + n, inner.width, inner.height - n);
        let hue = |t: f32| th.hue(th.mem, t);
        braille_graph(buf, g, &m.hist.v, 100.0, false, &hue);
    }
}

// --------------------------------------------------------------------- disks

fn draw_disks(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let d = &app.sys.disk;
    let mut right = vec![
        Span::styled("R ", Style::new().fg(th.dim)),
        Span::styled(fmt_rate(d.r_rate), Style::new().fg(th.rgb(th.rx))),
        Span::styled("  W ", Style::new().fg(th.dim)),
        Span::styled(fmt_rate(d.w_rate), Style::new().fg(th.rgb(th.tx))),
    ];
    right.extend(stall(app.sys.pressure.io, th));
    let block = panel(th, "Disks", None, right);
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.height == 0 || inner.width < 16 {
        return;
    }
    let buf = f.buffer_mut();
    let io_h = if inner.height >= 5 { 2 } else { 0 };
    let list_h = (inner.height - io_h) as usize;
    let ramp = |t: f32| th.ramp(t);
    for (i, m) in d.mounts.iter().take(list_h).enumerate() {
        let frac = m.used as f32 / m.total.max(1) as f32;
        let val = format!("{} / {}", fmt_bytes(m.used), fmt_bytes(m.total));
        let flat_c = th.ramp(frac);
        let flat = move |_t: f32| flat_c;
        let _ = &ramp;
        meter_line(buf, inner, inner.y + i as u16, &trunc(&m.mp, 9), 9, frac, &val, th, &flat);
    }
    if d.mounts.is_empty() {
        put(buf, inner.x, inner.y, inner.width, "no mounted block filesystems", Style::new().fg(th.dim));
    }
    if io_h > 0 {
        let g = Rect::new(inner.x, inner.y + inner.height - io_h, inner.width, io_h);
        let half = g.width / 2;
        let max = d.r_hist.max().max(d.w_hist.max()).max(64.0 * 1024.0);
        let rx = |t: f32| th.hue(th.rx, t);
        let tx = |t: f32| th.hue(th.tx, t);
        braille_graph(buf, Rect::new(g.x, g.y, half.saturating_sub(1), g.height), &d.r_hist.v, max, false, &rx);
        braille_graph(buf, Rect::new(g.x + half, g.y, g.width - half, g.height), &d.w_hist.v, max, false, &tx);
    }
}

// ------------------------------------------------------------------- network

fn draw_net(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let n = &app.sys.net;
    let main = n.ifaces.iter().max_by_key(|i| i.rx + i.tx).map(|i| i.name.as_str()).unwrap_or("-");
    let right = vec![
        Span::styled("total ▼", Style::new().fg(th.dim)),
        Span::styled(format!(" {} ", fmt_bytes(n.rx_total)), Style::new().fg(th.rgb(th.rx))),
        Span::styled("▲", Style::new().fg(th.dim)),
        Span::styled(format!(" {}", fmt_bytes(n.tx_total)), Style::new().fg(th.rgb(th.tx))),
    ];
    let block = panel(th, "Network", Some(main.to_string()), right);
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.height < 2 || inner.width < 12 {
        return;
    }
    let buf = f.buffer_mut();
    let max = n.rx_hist.max().max(n.tx_hist.max()).max(16.0 * 1024.0);
    let top_h = inner.height.div_ceil(2);
    let rx_a = Rect::new(inner.x, inner.y, inner.width, top_h);
    let tx_a = Rect::new(inner.x, inner.y + top_h, inner.width, inner.height - top_h);
    let rx = |t: f32| th.hue(th.rx, t);
    let tx = |t: f32| th.hue(th.tx, t);
    braille_graph(buf, rx_a, &n.rx_hist.v, max, false, &rx);
    braille_graph(buf, tx_a, &n.tx_hist.v, max, true, &tx);
    let l1 = format!("▼ {}", fmt_rate(n.rx_rate));
    let l2 = format!("▲ {}", fmt_rate(n.tx_rate));
    put(buf, inner.x, rx_a.y, inner.width, &l1, Style::new().fg(th.rgb(th.rx)).add_modifier(Modifier::BOLD));
    put(buf, inner.x, tx_a.y + tx_a.height - 1, inner.width, &l2, Style::new().fg(th.rgb(th.tx)).add_modifier(Modifier::BOLD));
    put_right(buf, inner.x + inner.width, rx_a.y, &format!("peak {}", fmt_rate(max as f64)), Style::new().fg(th.dim));
}

// ------------------------------------------------- sensors, GPU and battery

fn draw_hw(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    let hw = &app.sys.hw;
    let gpu_name = (hw.gpus.len() == 1).then(|| trunc(&hw.gpus[0].name, (a.width as usize).saturating_sub(14)));
    let block = panel(th, "Sensors", gpu_name, vec![]);
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.height == 0 || inner.width < 16 {
        return;
    }
    let buf = f.buffer_mut();
    let mut y = inner.y;
    let end = inner.y + inner.height;
    for (i, g) in hw.gpus.iter().enumerate() {
        if y >= end {
            break;
        }
        let val = format!(
            "{:.0}%  {}{}",
            g.util,
            g.temp.map(|t| format!("{t:.0}°C")).unwrap_or_default(),
            g.power.map(|w| format!("  {w:.0}W")).unwrap_or_default()
        );
        let c = th.ramp(g.util / 100.0);
        let flat = move |_t: f32| c;
        meter_line(buf, inner, y, &format!("GPU{i}"), 5, g.util / 100.0, &val, th, &flat);
        y += 1;
        if y < end && g.mem_total > 0 {
            let val = format!("{}/{}", fmt_bytes(g.mem_used), fmt_bytes(g.mem_total));
            let frac = g.mem_used as f32 / g.mem_total as f32;
            let c = th.rgb(th.mem);
            let flat = move |_t: f32| c;
            meter_line(buf, inner, y, "VRAM", 5, frac, &val, th, &flat);
            y += 1;
        }
    }
    for s in &hw.sensors {
        if y >= end {
            break;
        }
        let frac = ((s.temp - 30.0) / 70.0).clamp(0.0, 1.0);
        let c = th.ramp(frac);
        let flat = move |_t: f32| c;
        meter_line(buf, inner, y, &trunc(&s.label, 12), 12, frac, &format!("{:.0}°C", s.temp), th, &flat);
        y += 1;
    }
    if hw.battery.present && y < end {
        let b = &hw.battery;
        let c = th.ramp(1.0 - b.pct as f32 / 100.0);
        let flat = move |_t: f32| c;
        meter_line(buf, inner, y, "Battery", 12, b.pct as f32 / 100.0, &format!("{}%{}", b.pct, if b.charging { " ⚡" } else { "" }), th, &flat);
        y += 1;
    }
    if y == inner.y {
        put(buf, inner.x, y, inner.width, "no sensors, GPU or battery found", Style::new().fg(th.dim));
    }
}

// ----------------------------------------------------------------- processes

struct Col {
    title: &'static str,
    w: u16,
    right: bool,
    key: Option<SortKey>,
}

fn columns(width: u16, io: bool) -> Vec<Col> {
    let c = |title, w, right, key| Col { title, w, right, key };
    let mut v = vec![c("PID", 7, true, Some(SortKey::Pid)), c("USER", 9, false, Some(SortKey::User))];
    if width >= 100 {
        v.push(c("PRI", 4, true, Some(SortKey::Pri)));
        v.push(c("NI", 4, true, Some(SortKey::Nice)));
        v.push(c("THR", 4, true, Some(SortKey::Threads)));
        v.push(c("VIRT", 6, true, Some(SortKey::Virt)));
    }
    v.push(c("RES", 6, true, Some(SortKey::Res)));
    v.push(c("S", 1, false, None));
    v.push(c("CPU%", 6, true, Some(SortKey::Cpu)));
    v.push(c("MEM%", 5, true, Some(SortKey::Mem)));
    // on a narrow terminal the I/O columns take the place of the CPU time
    if !io || width >= 90 {
        v.push(c("TIME+", 8, true, Some(SortKey::Time)));
    }
    if io {
        v.push(c("READ", 6, true, Some(SortKey::Read)));
        v.push(c("WRITE", 6, true, Some(SortKey::Write)));
    }
    v
}

/// Right side of the panel title: how many processes, in what order, and what is switched on.
fn procs_status(app: &App, arrow: &str, th: &Theme) -> Vec<Span<'static>> {
    let mut right = vec![
        Span::styled(format!("{} shown", app.rows.len()), Style::new().fg(th.dim)),
        Span::styled(format!("  sort {} {arrow}", app.sort.label()), Style::new().fg(th.fg)),
    ];
    if app.tree && app.filter.is_empty() {
        right.push(Span::styled("  tree", Style::new().fg(th.accent)));
    }
    if !app.filter.is_empty() {
        right.push(Span::styled(format!("  filter “{}”", app.filter), Style::new().fg(th.accent)));
    }
    if !app.hide_kthreads {
        right.push(Span::styled("  +kthreads", Style::new().fg(th.dim)));
    }
    if app.paused {
        right.push(Span::styled("  paused", Style::new().fg(th.ramp(0.9))));
    }
    right
}

/// Column titles. Records where they are, so a click can sort by them.
fn draw_procs_header(buf: &mut Buffer, inner: Rect, app: &mut App, cols: &[Col], arrow: &str, th: &Theme) {
    let (cmd_x, cmd_w) = command_column(inner, cols);
    app.header_cols.clear();
    let hdr_y = inner.y;
    let hl = Style::new().fg(th.dim).add_modifier(Modifier::BOLD);
    let hs = Style::new().fg(th.badge_fg).bg(th.accent).add_modifier(Modifier::BOLD);
    let mut x = inner.x + 1;
    for c in cols {
        let active = c.key == Some(app.sort);
        let mut t = c.title.to_string();
        if active {
            t.push_str(arrow);
        }
        let st = if active { hs } else { hl };
        let tx = if c.right { x + c.w.saturating_sub(t.chars().count() as u16) } else { x };
        if active {
            buf.set_style(Rect::new(x, hdr_y, c.w, 1), st);
        }
        put(buf, tx, hdr_y, c.w + 1, &t, st);
        if let Some(k) = c.key {
            app.header_cols.push((x, x + c.w + 1, k));
        }
        x += c.w + 1;
    }
    let active = app.sort == SortKey::Name;
    let t = if active { format!("COMMAND{arrow}") } else { "COMMAND".to_string() };
    put(buf, cmd_x, hdr_y, cmd_w, &t, if active { hs } else { hl });
    app.header_cols.push((cmd_x, inner.x + inner.width, SortKey::Name));
}

/// Where the command column starts, and how wide it is.
fn command_column(inner: Rect, cols: &[Col]) -> (u16, u16) {
    let x = inner.x + 1 + cols.iter().map(|c| c.w + 1).sum::<u16>();
    (x, (inner.x + inner.width).saturating_sub(x + 1))
}

/// Text and colour of one cell.
fn cell(c: &Col, p: &Proc, app: &App, th: &Theme) -> (String, Color) {
    let rates = p.io.and_then(|io| io.rates);
    match c.title {
        "PID" => (p.pid.to_string(), th.fg),
        "USER" => (trunc(&app.sys.procs.user(p.uid), c.w as usize), if p.uid == 0 { th.ramp(0.85) } else { th.dim }),
        "PRI" => (p.pri.to_string(), th.dim),
        "NI" => (p.nice.to_string(), if p.nice < 0 { th.ramp(0.7) } else if p.nice > 0 { th.accent } else { th.dim }),
        "THR" => (p.threads.to_string(), th.dim),
        "VIRT" => (fmt_bytes(p.virt), th.dim),
        "RES" => (fmt_bytes(p.rss), th.fg),
        "S" => (
            (p.state as char).to_string(),
            match p.state {
                b'R' => th.ramp(0.0),
                b'D' => th.ramp(0.6),
                b'Z' => th.ramp(1.0),
                b'T' | b't' => th.accent,
                _ => th.dim,
            },
        ),
        "CPU%" => (format!("{:.1}", p.cpu), if p.cpu < 0.05 { th.dim } else { th.ramp(p.cpu / 100.0) }),
        "MEM%" => (format!("{:.1}", p.mem), if p.mem < 0.05 { th.dim } else { th.ramp(p.mem / 25.0) }),
        "READ" => rate_cell(rates.map(|r| r.0), th.rgb(th.rx), th),
        "WRITE" => rate_cell(rates.map(|r| r.1), th.rgb(th.tx), th),
        _ => (fmt_cpu_time(p.ticks, clk_tck()), th.dim),
    }
}

fn rate_cell(rate: Option<f64>, color: Color, th: &Theme) -> (String, Color) {
    match rate {
        None => ("-".into(), th.faint),
        Some(r) if r < 1.0 => ("0".into(), th.dim),
        Some(r) => (fmt_bytes(r as u64), color),
    }
}

/// Command column: tree guides, program name, then arguments.
fn draw_command(buf: &mut Buffer, (cmd_x, cmd_w): (u16, u16), y: u16, row: &Row, p: &Proc, selected: bool, th: &Theme) {
    let mut cx = cmd_x;
    let bg = |s: Style| if selected { s.bg(th.sel_bg) } else { s };
    if row.depth > 0 {
        let mut prefix = String::new();
        for d in 1..row.depth {
            prefix.push_str(if row.mask & (1 << (d - 1)) != 0 { "   " } else { "│  " });
        }
        prefix.push_str(if row.last { "└─ " } else { "├─ " });
        let w = prefix.chars().count() as u16;
        put(buf, cx, y, cmd_w, &prefix, bg(Style::new().fg(th.faint)));
        cx += w;
    }
    let (exe, args) = if p.cmd.is_empty() {
        (format!("[{}]", p.name), "")
    } else {
        match p.cmd.split_once(' ') {
            Some((e, rest)) => (e.rsplit('/').next().unwrap_or(e).to_string(), rest),
            None => (p.cmd.rsplit('/').next().unwrap_or(&p.cmd).to_string(), ""),
        }
    };
    if row.hidden > 0 {
        put(buf, cx, y, (cmd_x + cmd_w).saturating_sub(cx), "▸ ", bg(Style::new().fg(th.accent).add_modifier(Modifier::BOLD)));
        cx += 2;
    }
    let remaining = (cmd_x + cmd_w).saturating_sub(cx);
    let (mut lx, _) = buf.set_stringn(cx, y, &exe, remaining as usize, bg(Style::new().fg(th.fg).add_modifier(Modifier::BOLD)));
    if row.hidden > 0 && lx + 2 < cmd_x + cmd_w {
        let count = format!(" +{}", row.hidden);
        (lx, _) = buf.set_stringn(lx, y, &count, (cmd_x + cmd_w - lx) as usize, bg(Style::new().fg(th.accent)));
    }
    if !args.is_empty() && lx + 2 < cmd_x + cmd_w {
        buf.set_stringn(lx + 1, y, args, (cmd_x + cmd_w - lx - 1) as usize, bg(Style::new().fg(th.dim)));
    }
}

fn draw_procs(f: &mut Frame, a: Rect, app: &mut App, th: &Theme) {
    let arrow = if app.desc { "▼" } else { "▲" };
    let block = panel(th, "Processes", None, procs_status(app, arrow, th));
    let inner = block.inner(a);
    f.render_widget(block, a);
    if inner.height < 2 {
        return;
    }

    let cols = columns(inner.width, app.sys.procs.io_on());
    let command = command_column(inner, &cols);
    let buf = f.buffer_mut();
    draw_procs_header(buf, inner, app, &cols, arrow, th);

    let list = app.list_area;
    let end = (app.scroll + list.height as usize).min(app.rows.len());
    for (vi, row) in app.rows[app.scroll..end].iter().enumerate() {
        let y = list.y + vi as u16;
        let Some(p) = app.sys.procs.map.get(&row.pid) else { continue };
        let selected = app.sel == Some(row.pid);
        if selected {
            buf.set_style(Rect::new(inner.x, y, inner.width, 1), Style::new().bg(th.sel_bg));
            put(buf, inner.x, y, 1, "▎", Style::new().fg(th.accent).bg(th.sel_bg));
        }
        let mut x = inner.x + 1;
        for c in &cols {
            let (text, color) = cell(c, p, app, th);
            let mut st = Style::new().fg(color);
            if selected {
                st = st.bg(th.sel_bg);
            }
            let tx = if c.right { x + c.w.saturating_sub(text.chars().count() as u16) } else { x };
            put(buf, tx, y, c.w, &text, st);
            x += c.w + 1;
        }
        draw_command(buf, command, y, row, p, selected, th);
    }

    // scrollbar
    if app.rows.len() > list.height as usize {
        let mut st = ScrollbarState::new(app.rows.len() - list.height as usize).position(app.scroll);
        let sb = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("┃")
            .thumb_style(Style::new().fg(th.border));
        f.render_stateful_widget(sb, Rect::new(a.x, list.y, a.width, list.height), &mut st);
    }
}

// -------------------------------------------------------------------- footer

fn draw_footer(f: &mut Frame, a: Rect, app: &App, th: &Theme) {
    if matches!(app.mode, Mode::Filter) {
        let line = Line::from(vec![
            Span::styled(" / ", Style::new().fg(th.badge_fg).bg(th.accent).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {}", app.filter), Style::new().fg(th.fg)),
            Span::styled("▏", Style::new().fg(th.accent)),
            Span::styled("   Enter keep · Esc clear", Style::new().fg(th.dim)),
        ]);
        f.render_widget(Paragraph::new(line), a);
        return;
    }
    let hints: [(&str, &str); 14] = [
        ("q", "quit"),
        ("/", "filter"),
        ("t", "tree"),
        ("← →", "fold"),
        ("k", "signal"),
        ("[ ]", "nice"),
        ("c m p n u e", "sort"),
        ("r", "reverse"),
        ("i", "disk I/O"),
        ("T", "theme"),
        ("K", "kthreads"),
        ("Space", "pause"),
        ("Enter", "details"),
        ("?", "help"),
    ];
    let tail = match &app.msg {
        Some((m, t)) if t.elapsed().as_secs() < 4 => m.clone(),
        _ => format!("{} · {} ms", th.name, app.interval.as_millis()),
    };
    let budget = (a.width as usize).saturating_sub(tail.chars().count() + 3);
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1usize;
    for (k, l) in hints {
        let need = k.chars().count() + l.chars().count() + 3;
        if used + need > budget {
            break;
        }
        used += need;
        spans.push(Span::styled(k, Style::new().fg(th.accent).add_modifier(Modifier::BOLD)));
        spans.push(Span::styled(format!(" {l}  "), Style::new().fg(th.dim)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), a);
    let c = if app.msg.as_ref().is_some_and(|(_, t)| t.elapsed().as_secs() < 4) { th.title } else { th.dim };
    f.render_widget(Paragraph::new(Span::styled(format!("{tail} "), Style::new().fg(c))).alignment(Alignment::Right), a);
}

// ------------------------------------------------------------------- popups

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

fn popup(f: &mut Frame, area: Rect, th: &Theme, title: &str) -> Rect {
    f.render_widget(Clear, area);
    paint_bg(f, area, th);
    let b = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(th.accent))
        .title_top(Line::from(vec![Span::raw(" "), Span::styled(title, Style::new().fg(th.title).add_modifier(Modifier::BOLD)), Span::raw(" ")]));
    let inner = b.inner(area);
    f.render_widget(b, area);
    inner
}

fn draw_help(f: &mut Frame, area: Rect, th: &Theme) {
    let rows: [(&str, &str); 22] = [
        ("↑ ↓ PgUp PgDn Home End", "move the selection (mouse wheel works too)"),
        ("/  or  F3", "filter by name, command, user or PID"),
        ("t  F5  ← →", "process tree; ← → fold and unfold a branch"),
        ("c m p n u e", "sort by CPU, memory, PID, name, user, CPU time"),
        ("i", "show / hide disk reads and writes per process"),
        ("R  W", "sort by disk reads / writes"),
        ("r", "reverse sort order (click a column header too)"),
        ("k  Del  F9", "open the signal menu for the selected process"),
        ("[  ]", "lower / raise nice value (needs permission)"),
        ("Enter", "process details"),
        ("Space", "pause / resume updates"),
        ("+  -", "slower / faster refresh"),
        ("T", "choose a colour theme (type to search)"),
        ("K", "show / hide kernel threads"),
        ("?  h  F1", "this help"),
        ("q  Ctrl-C", "quit"),
        ("", ""),
        ("CPU graph", "total usage history, per-core meters on the right"),
        ("stall", "share of the last 10 s that tasks spent waiting"),
        ("Network", "download above, upload mirrored below"),
        ("Disks", "usage per mount, read (left) and write (right) history"),
        ("Sensors", "GPU, hwmon temperatures and battery when present"),
    ];
    let a = centered(area, 78, rows.len() as u16 + 4);
    let inner = popup(f, a, th, "xtop help");
    let lines: Vec<Line> = rows
        .iter()
        .map(|(k, d)| Line::from(vec![Span::styled(format!(" {k:<24}"), Style::new().fg(th.accent).add_modifier(Modifier::BOLD)), Span::styled(*d, Style::new().fg(th.fg))]))
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_themes(f: &mut Frame, area: Rect, query: &str, hits: &[usize], sel: usize, th: &Theme) {
    // kept to the right so the preview stays visible
    let mut a = centered(area, 48, 24);
    a.x = area.x + (area.width - a.width).saturating_sub(2);
    let title = format!("themes {}/{}", if hits.is_empty() { 0 } else { sel + 1 }, hits.len());
    let inner = popup(f, a, th, &title);
    if inner.height < 4 || inner.width < 20 {
        return;
    }
    let rows = inner.height as usize - 3;
    let first = sel.saturating_sub(rows / 2).min(hits.len().saturating_sub(rows));
    let name_w = (inner.width as usize).saturating_sub(12);
    let mut lines = vec![Line::from(vec![
        Span::styled(" / ", Style::new().fg(th.accent).add_modifier(Modifier::BOLD)),
        Span::styled(query.to_string(), Style::new().fg(th.fg)),
        Span::styled("▏", Style::new().fg(th.accent)),
    ])];
    for (i, &idx) in hits.iter().enumerate().skip(first).take(rows) {
        let t = theme::get(idx);
        let st = if i == sel { Style::new().bg(th.sel_bg) } else { Style::new() };
        let mut spans = vec![
            Span::styled(if i == sel { " ▎" } else { "  " }, Style::new().fg(th.accent).patch(st)),
            Span::styled(format!("{:<name_w$}", trunc(t.name, name_w)), Style::new().fg(th.fg).patch(st)),
        ];
        // swatch: the theme's own colours on its own background
        let own = t.bg.map_or(Style::new(), |b| Style::new().bg(b));
        spans.push(Span::styled(" ", own));
        for c in [t.accent, t.title, t.ramp(0.0), t.ramp(0.5), t.ramp(1.0), t.rgb(t.rx)] {
            spans.push(Span::styled("●", own.fg(c)));
        }
        spans.push(Span::styled(" ", own));
        lines.push(Line::from(spans));
    }
    if hits.is_empty() {
        lines.push(Line::from(Span::styled("  no theme matches", Style::new().fg(th.dim))));
    }
    f.render_widget(Paragraph::new(lines), inner);
    let hint = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    f.render_widget(Paragraph::new(Span::styled(" ↑↓ preview · Enter keep · Esc cancel", Style::new().fg(th.dim))), hint);
}

fn draw_kill(f: &mut Frame, area: Rect, app: &App, sel: usize, pid: u32, th: &Theme) {
    let a = centered(area, 56, SIGNALS.len() as u16 + 5);
    let name = match app.sys.procs.map.get(&pid) {
        Some(p) => format!("{} ({pid})", p.name),
        None => format!("{pid} (exited)"),
    };
    let inner = popup(f, a, th, "send signal");
    let mut lines = vec![Line::from(Span::styled(format!(" to {name}"), Style::new().fg(th.dim))), Line::raw("")];
    for (i, (n, s, d)) in SIGNALS.iter().enumerate() {
        let st = if i == sel { Style::new().bg(th.sel_bg) } else { Style::new() };
        lines.push(Line::from(vec![
            Span::styled(if i == sel { " ▎" } else { "  " }, Style::new().fg(th.accent).patch(st)),
            Span::styled(format!("{n:>2} "), Style::new().fg(th.dim).patch(st)),
            Span::styled(format!("{s:<8} "), Style::new().fg(if *n == libc::SIGKILL { th.ramp(1.0) } else { th.fg }).add_modifier(Modifier::BOLD).patch(st)),
            Span::styled(format!("{d:<30}"), Style::new().fg(th.dim).patch(st)),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(" ↑↓ choose · Enter send · Esc cancel", Style::new().fg(th.dim))));
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_detail(f: &mut Frame, area: Rect, app: &App, pid: u32, cwd: &str, exe: &str, th: &Theme) {
    let Some(p) = app.sys.procs.map.get(&pid) else {
        return;
    };
    let a = centered(area, 90, 17);
    let inner = popup(f, a, th, &format!("{} · {}", p.name, p.pid));
    let tck = clk_tck();
    let age = (app.sys.cpu.uptime - p.start as f64 / tck).max(0.0);
    let kv = |k: &str, v: String| Line::from(vec![Span::styled(format!(" {k:<10}"), Style::new().fg(th.dim)), Span::styled(v, Style::new().fg(th.fg))]);
    let mut lines = vec![
        kv("parent", format!("{}", p.ppid)),
        kv("user", app.sys.procs.user(p.uid).into_owned()),
        kv("state", format!("{}   threads {}   nice {}   priority {}", p.state as char, p.threads, p.nice, p.pri)),
        kv("cpu", format!("{:.1}%   time {}", p.cpu, fmt_cpu_time(p.ticks, tck))),
        kv("memory", format!("{:.1}%   RES {}   VIRT {}", p.mem, fmt_bytes(p.rss), fmt_bytes(p.virt))),
        kv("running", fmt_uptime(age)),
        kv("exe", exe.to_string()),
        kv("cwd", cwd.to_string()),
        Line::raw(""),
        Line::from(Span::styled(format!(" {}", if p.cmd.is_empty() { format!("[{}]", p.name) } else { p.cmd.clone() }), Style::new().fg(th.accent))),
    ];
    if app.sys.procs.io_on() {
        let v = match p.io {
            Some(io) => {
                let (r, w) = io.rates.unwrap_or_default();
                format!("read {} ({})   written {} ({})", fmt_bytes(io.read), fmt_rate(r), fmt_bytes(io.written), fmt_rate(w))
            }
            None => "no permission to read it".into(),
        };
        lines.insert(5, kv("disk", v));
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_compact() {
        assert_eq!(fmt_bytes(0), "0B");
        assert_eq!(fmt_bytes(1023), "1023B");
        assert_eq!(fmt_bytes(1536), "1.5K");
        assert_eq!(fmt_bytes(250 * 1024 * 1024), "250M");
        assert_eq!(fmt_bytes(3 * 1024 * 1024 * 1024), "3.0G");
    }

    #[test]
    fn uptime_and_cpu_time() {
        assert_eq!(fmt_uptime(59.0), "0m 59s");
        assert_eq!(fmt_uptime(3.0 * 3600.0 + 125.0), "3h 02m");
        assert_eq!(fmt_uptime(2.0 * 86400.0 + 3600.0), "2d 1h 00m");
        assert_eq!(fmt_cpu_time(150, 100.0), "0:01.50");
        assert_eq!(fmt_cpu_time(100 * 3700, 100.0), "1h01m");
    }

    #[test]
    fn braille_graph_fills_from_the_bottom() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        let data: VecDeque<f32> = [100.0, 100.0, 0.0, 0.0].into_iter().collect();
        braille_graph(&mut buf, Rect::new(0, 0, 2, 1), &data, 100.0, false, &|_| Color::Red);
        assert_eq!(buf[(0, 0)].symbol(), "\u{28ff}"); // both columns full
        assert_eq!(buf[(1, 0)].symbol(), "\u{28c0}"); // zero values keep a one-dot baseline
    }
}

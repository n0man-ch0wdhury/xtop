//! Zero-dependency Linux collectors. Everything is parsed straight from /proc and
//! /sys with reused buffers so a refresh costs a few hundred microseconds.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::hash::{BuildHasherDefault, Hasher};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

pub const HIST: usize = 512;

// ---------------------------------------------------------------- utilities

/// Cheap multiplicative hasher: pids are already well distributed integers.
#[derive(Default)]
pub struct IdHasher(u64);
impl Hasher for IdHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}
pub type FastMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<IdHasher>>;
pub type FastSet<T> = std::collections::HashSet<T, BuildHasherDefault<IdHasher>>;

#[derive(Clone, Default)]
pub struct Hist {
    pub v: VecDeque<f32>,
}
impl Hist {
    pub fn push(&mut self, x: f32) {
        if self.v.len() >= HIST {
            self.v.pop_front();
        }
        self.v.push_back(x);
    }
    pub fn max(&self) -> f32 {
        self.v.iter().copied().fold(0.0, f32::max)
    }
}

#[inline]
fn read_into(path: &str, buf: &mut Vec<u8>) -> bool {
    buf.clear();
    match File::open(path) {
        Ok(mut f) => f.read_to_end(buf).is_ok(),
        Err(_) => false,
    }
}

fn read_string(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

#[inline]
fn parse_u64(s: &[u8]) -> u64 {
    let mut n = 0u64;
    for &b in s {
        if b.is_ascii_digit() {
            n = n.wrapping_mul(10).wrapping_add((b - b'0') as u64);
        } else {
            break;
        }
    }
    n
}

#[inline]
fn parse_i64(s: &[u8]) -> i64 {
    match s.strip_prefix(b"-") {
        Some(r) => -(parse_u64(r) as i64),
        None => parse_u64(s) as i64,
    }
}

#[inline]
fn fields(buf: &[u8]) -> impl Iterator<Item = &[u8]> {
    buf.split(|b| b.is_ascii_whitespace()).filter(|s| !s.is_empty())
}

pub fn clk_tck() -> f64 {
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

pub fn page_size() -> u64 {
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 { v as u64 } else { 4096 }
}

// ---------------------------------------------------------------------- CPU

#[derive(Default)]
pub struct CpuStat {
    pub model: String,
    pub ncpu: usize,
    pub total: f32,
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub cores: Vec<f32>,
    /// Kernel CPU number of each entry in `cores` and `freq_mhz`. They differ from the
    /// position when some CPUs are offline: /proc/stat then lists only the online ones.
    pub core_ids: Vec<u32>,
    pub freq_mhz: Vec<u32>,
    pub hist: Hist,
    pub load: [f32; 3],
    pub uptime: f64,
    /// Previous counters: `prev[0]` for the total, `prev[n + 1]` for CPU n.
    /// `None` until a CPU has been seen, and again while it is offline.
    prev: Vec<Option<[u64; 8]>>,
}

impl CpuStat {
    fn init(&mut self, buf: &mut Vec<u8>) {
        if read_into("/proc/cpuinfo", buf) {
            let text = String::from_utf8_lossy(buf);
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("model name") {
                    self.model = rest.trim_start_matches([' ', '\t', ':']).trim().to_string();
                    break;
                }
            }
            if self.model.is_empty() {
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("Hardware") {
                        self.model = rest.trim_start_matches([' ', '\t', ':']).trim().to_string();
                        break;
                    }
                }
            }
        }
    }

    fn update(&mut self, buf: &mut Vec<u8>) {
        if read_into("/proc/stat", buf) {
            self.ingest(buf);
        }
    }

    /// Parse /proc/stat text.
    fn ingest(&mut self, buf: &[u8]) {
        self.cores.clear();
        self.core_ids.clear();
        let mut seen_total = false;
        for line in buf.split(|&b| b == b'\n') {
            if !line.starts_with(b"cpu") {
                if seen_total {
                    break;
                }
                continue;
            }
            let mut it = fields(line);
            // "cpu" is the total, "cpuN" is CPU number N
            let id = match &it.next().unwrap_or_default()[3..] {
                b"" => None,
                n if n.iter().all(u8::is_ascii_digit) => Some(parse_u64(n) as u32),
                _ => continue,
            };
            let idx = id.map_or(0, |n| n as usize + 1);
            let mut cur = [0u64; 8];
            for slot in cur.iter_mut() {
                match it.next() {
                    Some(t) => *slot = parse_u64(t),
                    None => break,
                }
            }
            if self.prev.len() <= idx {
                self.prev.resize(idx + 1, None);
            }
            let p = self.prev[idx];
            // with no previous sample (first read, or a CPU just back online) the delta is zero
            let d: Vec2 = Vec2::new(cur, p.unwrap_or(cur));
            match id {
                None => {
                    seen_total = true;
                    self.total = d.busy_pct();
                    self.user = d.pct(&[0, 1]);
                    self.system = d.pct(&[2, 5, 6]);
                    self.iowait = d.pct(&[4]);
                }
                Some(n) => {
                    self.cores.push(d.busy_pct());
                    self.core_ids.push(n);
                }
            }
            self.prev[idx] = Some(cur);
        }
        // forget counters of CPUs that went offline, so they start fresh when they return
        for (i, slot) in self.prev.iter_mut().enumerate().skip(1) {
            if !self.core_ids.contains(&(i as u32 - 1)) {
                *slot = None;
            }
        }
        self.ncpu = self.cores.len().max(1);
        self.hist.push(self.total);
    }

    fn update_load(&mut self, buf: &mut Vec<u8>) {
        if read_into("/proc/loadavg", buf) {
            let s = String::from_utf8_lossy(buf);
            for (i, t) in s.split_whitespace().take(3).enumerate() {
                self.load[i] = parse_f64(t).unwrap_or(0.0) as f32;
            }
        }
        if read_into("/proc/uptime", buf) {
            let s = String::from_utf8_lossy(buf);
            if let Some(t) = s.split_whitespace().next() {
                self.uptime = parse_f64(t).unwrap_or(0.0);
            }
        }
    }

    fn update_freq(&mut self, path: &mut String, buf: &mut Vec<u8>) {
        self.freq_mhz.clear();
        for &n in &self.core_ids {
            path.clear();
            let _ = write!(path, "/sys/devices/system/cpu/cpu{n}/cpufreq/scaling_cur_freq");
            self.freq_mhz.push(if read_into(path, buf) { (parse_u64(buf) / 1000) as u32 } else { 0 });
        }
    }

    pub fn avg_freq_mhz(&self) -> Option<u32> {
        let v: Vec<u32> = self.freq_mhz.iter().copied().filter(|&f| f > 0).collect();
        if v.is_empty() { None } else { Some(v.iter().sum::<u32>() / v.len() as u32) }
    }
}

struct Vec2 {
    cur: [u64; 8],
    prev: [u64; 8],
}
impl Vec2 {
    fn new(cur: [u64; 8], prev: [u64; 8]) -> Self {
        Self { cur, prev }
    }
    #[inline]
    fn d(&self, i: usize) -> u64 {
        self.cur[i].saturating_sub(self.prev[i])
    }
    fn total(&self) -> u64 {
        (0..8).map(|i| self.d(i)).sum()
    }
    fn pct(&self, idx: &[usize]) -> f32 {
        let t = self.total();
        if t == 0 {
            return 0.0;
        }
        idx.iter().map(|&i| self.d(i)).sum::<u64>() as f32 * 100.0 / t as f32
    }
    fn busy_pct(&self) -> f32 {
        let t = self.total();
        if t == 0 {
            return 0.0;
        }
        let idle = self.d(3) + self.d(4);
        (t - idle.min(t)) as f32 * 100.0 / t as f32
    }
}

// ------------------------------------------------------------------- memory

#[derive(Default)]
pub struct MemStat {
    pub total: u64,
    pub free: u64,
    pub avail: u64,
    pub buffers: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub hist: Hist,
    pub swap_hist: Hist,
}

impl MemStat {
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.avail)
    }
    pub fn swap_used(&self) -> u64 {
        self.swap_total.saturating_sub(self.swap_free)
    }
    fn update(&mut self, buf: &mut Vec<u8>) {
        if !read_into("/proc/meminfo", buf) {
            return;
        }
        let (mut sreclaim, mut shmem) = (0u64, 0u64);
        for line in buf.split(|&b| b == b'\n') {
            let Some(colon) = line.iter().position(|&b| b == b':') else { continue };
            let key = &line[..colon];
            let val = fields(&line[colon + 1..]).next().map(parse_u64).unwrap_or(0) * 1024;
            match key {
                b"MemTotal" => self.total = val,
                b"MemFree" => self.free = val,
                b"MemAvailable" => self.avail = val,
                b"Buffers" => self.buffers = val,
                b"Cached" => self.cached = val,
                b"SReclaimable" => sreclaim = val,
                b"Shmem" => shmem = val,
                b"SwapTotal" => self.swap_total = val,
                b"SwapFree" => self.swap_free = val,
                _ => {}
            }
        }
        self.cached = (self.cached + sreclaim).saturating_sub(shmem);
        let t = self.total.max(1) as f32;
        self.hist.push(self.used() as f32 * 100.0 / t);
        if self.swap_total > 0 {
            self.swap_hist.push(self.swap_used() as f32 * 100.0 / self.swap_total as f32);
        }
    }
}

// -------------------------------------------------------------------- disks

/// /proc/mounts writes space, tab, newline and backslash in paths as `\040`, `\011`,
/// `\012` and `\134`. Turn every such octal escape back into its byte.
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match oct {
            Some(d) => {
                out.push(d.iter().fold(0u8, |n, c| n.wrapping_mul(8) + (c - b'0')));
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone)]
pub struct Mount {
    pub dev: String,
    pub mp: String,
    pub total: u64,
    pub used: u64,
}

pub struct DiskIo {
    pub name: String,
    prev_r: u64,
    prev_w: u64,
    pub r_rate: f64,
    pub w_rate: f64,
    alive: bool,
}

#[derive(Default)]
pub struct DiskStat {
    pub mounts: Vec<Mount>,
    pub io: Vec<DiskIo>,
    pub r_rate: f64,
    pub w_rate: f64,
    pub r_hist: Hist,
    pub w_hist: Hist,
    seen: bool,
    /// Names in /proc/diskstats that are partitions, not whole devices: checked once, then skipped.
    partitions: Vec<String>,
}

const REAL_FS: &[&str] = &[
    "ext4", "ext3", "ext2", "xfs", "btrfs", "vfat", "exfat", "f2fs", "ntfs", "ntfs3", "zfs",
    "fuseblk", "reiserfs", "jfs", "bcachefs", "apfs", "hfsplus",
];

impl DiskStat {
    fn update_mounts(&mut self, buf: &mut Vec<u8>) {
        if !read_into("/proc/mounts", buf) {
            return;
        }
        let text = String::from_utf8_lossy(buf);
        let mut out: Vec<Mount> = Vec::new();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let (Some(dev), Some(mp), Some(fs)) = (it.next(), it.next(), it.next()) else { continue };
            let root_overlay = fs == "overlay" && mp == "/";
            if !REAL_FS.contains(&fs) && !root_overlay {
                continue;
            }
            if out.iter().any(|m| m.dev == dev && dev.starts_with('/')) {
                continue;
            }
            let mp = unescape_mount(mp);
            let Ok(c) = std::ffi::CString::new(mp.clone()) else { continue };
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
                continue;
            }
            let frsize = st.f_frsize as u64;
            let total = st.f_blocks as u64 * frsize;
            if total == 0 {
                continue;
            }
            let free = st.f_bfree as u64 * frsize;
            out.push(Mount {
                dev: dev.rsplit('/').next().unwrap_or(dev).to_string(),
                mp,
                total,
                used: total.saturating_sub(free),
            });
        }
        out.sort_by(|a, b| a.mp.len().cmp(&b.mp.len()).then(a.mp.cmp(&b.mp)));
        self.mounts = out;
    }

    fn update_io(&mut self, buf: &mut Vec<u8>, dt: f64) {
        if read_into("/proc/diskstats", buf) {
            self.ingest_io(buf, dt, |name| std::path::Path::new("/sys/block").join(name).exists());
        }
    }

    /// Parse /proc/diskstats text. `whole_device` tells a disk from a partition.
    fn ingest_io(&mut self, buf: &[u8], dt: f64, whole_device: impl Fn(&str) -> bool) {
        let first = !self.seen;
        self.seen = true;
        let (mut tr, mut tw) = (0.0, 0.0);
        for d in &mut self.io {
            d.alive = false;
        }
        for line in buf.split(|&b| b == b'\n') {
            let mut it = fields(line);
            let (_, _, Some(name)) = (it.next(), it.next(), it.next()) else { continue };
            let name = String::from_utf8_lossy(name).into_owned();
            if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || self.partitions.contains(&name) {
                continue;
            }
            let rest: Vec<&[u8]> = it.collect();
            if rest.len() < 7 {
                continue;
            }
            let rb = parse_u64(rest[2]) * 512;
            let wb = parse_u64(rest[6]) * 512;
            let slot = match self.io.iter().position(|d| d.name == name) {
                Some(i) => i,
                None => {
                    if !whole_device(&name) {
                        self.partitions.push(name); // partition, not a whole device
                        continue;
                    }
                    self.io.push(DiskIo { name, prev_r: rb, prev_w: wb, r_rate: 0.0, w_rate: 0.0, alive: true });
                    self.io.len() - 1
                }
            };
            let d = &mut self.io[slot];
            d.alive = true;
            if !first {
                d.r_rate = rb.saturating_sub(d.prev_r) as f64 / dt;
                d.w_rate = wb.saturating_sub(d.prev_w) as f64 / dt;
            }
            d.prev_r = rb;
            d.prev_w = wb;
            tr += d.r_rate;
            tw += d.w_rate;
        }
        // forget unplugged devices
        self.io.retain(|d| d.alive);
        self.r_rate = tr;
        self.w_rate = tw;
        self.r_hist.push(tr as f32);
        self.w_hist.push(tw as f32);
    }
}

// ------------------------------------------------------------------ network

pub struct Iface {
    pub name: String,
    prev_rx: u64,
    prev_tx: u64,
    pub rx: u64,
    pub tx: u64,
    pub rx_rate: f64,
    pub tx_rate: f64,
    alive: bool,
}

#[derive(Default)]
pub struct NetStat {
    pub ifaces: Vec<Iface>,
    pub rx_rate: f64,
    pub tx_rate: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_hist: Hist,
    pub tx_hist: Hist,
    seen: bool,
}

impl NetStat {
    fn update(&mut self, buf: &mut Vec<u8>, dt: f64) {
        if read_into("/proc/net/dev", buf) {
            self.ingest(buf, dt);
        }
    }

    /// Parse /proc/net/dev text.
    fn ingest(&mut self, buf: &[u8], dt: f64) {
        let first = !self.seen;
        self.seen = true;
        let (mut rr, mut tr, mut rt, mut tt) = (0.0, 0.0, 0u64, 0u64);
        for i in &mut self.ifaces {
            i.alive = false;
        }
        for line in buf.split(|&b| b == b'\n').skip(2) {
            let Some(colon) = line.iter().position(|&b| b == b':') else { continue };
            let name = String::from_utf8_lossy(&line[..colon]).trim().to_string();
            if name == "lo" {
                continue;
            }
            let f: Vec<&[u8]> = fields(&line[colon + 1..]).collect();
            if f.len() < 9 {
                continue;
            }
            let (rx, tx) = (parse_u64(f[0]), parse_u64(f[8]));
            let slot = match self.ifaces.iter().position(|i| i.name == name) {
                Some(i) => i,
                None => {
                    self.ifaces.push(Iface { name, prev_rx: rx, prev_tx: tx, rx, tx, rx_rate: 0.0, tx_rate: 0.0, alive: true });
                    self.ifaces.len() - 1
                }
            };
            let i = &mut self.ifaces[slot];
            i.alive = true;
            if !first {
                i.rx_rate = rx.saturating_sub(i.prev_rx) as f64 / dt;
                i.tx_rate = tx.saturating_sub(i.prev_tx) as f64 / dt;
            }
            i.prev_rx = rx;
            i.prev_tx = tx;
            i.rx = rx;
            i.tx = tx;
            rr += i.rx_rate;
            tr += i.tx_rate;
            rt += rx;
            tt += tx;
        }
        // forget removed interfaces (container veths come and go)
        self.ifaces.retain(|i| i.alive);
        self.rx_rate = rr;
        self.tx_rate = tr;
        self.rx_total = rt;
        self.tx_total = tt;
        self.rx_hist.push(rr as f32);
        self.tx_hist.push(tr as f32);
    }
}

// ------------------------------------------------- sensors, battery and GPUs

pub struct Sensor {
    pub label: String,
    pub chip: String,
    path: String,
    pub temp: f32,
}

#[derive(Default)]
pub struct Battery {
    pub present: bool,
    pub pct: u8,
    pub charging: bool,
}

#[derive(Clone, Default)]
pub struct Gpu {
    pub name: String,
    pub util: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub temp: Option<f32>,
    pub power: Option<f32>,
}

#[derive(Default)]
pub struct HwStat {
    pub sensors: Vec<Sensor>,
    pub battery: Battery,
    pub gpus: Vec<Gpu>,
    pub gpu_hist: Vec<Hist>,
    amd: Vec<String>,
    nv: Option<NvSmi>,
}

/// nvidia-smi started once in loop mode: it prints a line per GPU every 2 seconds, which
/// each refresh reads without waiting.
struct NvSmi {
    pid: libc::pid_t,
    out: Option<File>,
    pending: Vec<u8>,
    gpus: Vec<Gpu>,
}

unsafe extern "C" {
    static environ: *const *mut libc::c_char;
}

/// Start a program found on PATH, with stdin and stderr on /dev/null. Returns its pid and
/// the read end of a pipe on its stdout, set not to block. Uses posix_spawnp directly,
/// which is much smaller than `std::process::Command`.
fn spawn_reader(args: &[&std::ffi::CStr]) -> Option<(libc::pid_t, File)> {
    use std::os::fd::FromRawFd;
    let mut argv: Vec<*mut libc::c_char> = args.iter().map(|a| a.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let mut fds = [0; 2];
    // SAFETY: plain libc calls; every pointer is to a live local or a NUL-terminated string,
    // and the file actions and attributes are destroyed before returning
    unsafe {
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return None;
        }
        let mut fa: libc::posix_spawn_file_actions_t = std::mem::zeroed();
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        libc::posix_spawn_file_actions_init(&mut fa);
        libc::posix_spawn_file_actions_addopen(&mut fa, 0, c"/dev/null".as_ptr(), libc::O_RDONLY, 0);
        libc::posix_spawn_file_actions_adddup2(&mut fa, fds[1], 1);
        libc::posix_spawn_file_actions_addopen(&mut fa, 2, c"/dev/null".as_ptr(), libc::O_WRONLY, 0);
        // Rust ignores SIGPIPE; give the child the default back, so it ends when xtop does
        libc::posix_spawnattr_init(&mut attr);
        let mut sigs: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut sigs);
        libc::sigaddset(&mut sigs, libc::SIGPIPE);
        libc::posix_spawnattr_setsigdefault(&mut attr, &sigs);
        libc::posix_spawnattr_setflags(&mut attr, libc::POSIX_SPAWN_SETSIGDEF as libc::c_short);
        let mut pid = 0;
        let r = libc::posix_spawnp(&mut pid, argv[0], &fa, &attr, argv.as_ptr(), environ);
        libc::posix_spawn_file_actions_destroy(&mut fa);
        libc::posix_spawnattr_destroy(&mut attr);
        libc::close(fds[1]);
        if r != 0 {
            libc::close(fds[0]);
            return None;
        }
        libc::fcntl(fds[0], libc::F_SETFL, libc::fcntl(fds[0], libc::F_GETFL) | libc::O_NONBLOCK);
        Some((pid, File::from_raw_fd(fds[0])))
    }
}

impl NvSmi {
    fn start() -> Option<NvSmi> {
        let (pid, out) = spawn_reader(&[
            c"nvidia-smi",
            c"--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw",
            c"--format=csv,noheader,nounits",
            c"--loop=2",
        ])?;
        Some(NvSmi { pid, out: Some(out), pending: Vec::new(), gpus: Vec::new() })
    }

    /// Take in whatever nvidia-smi printed since the last call.
    fn poll(&mut self) {
        let Some(out) = self.out.as_mut() else { return };
        let mut chunk = [0u8; 4096];
        loop {
            match out.read(&mut chunk) {
                Ok(0) => {
                    // it stopped (no driver, no GPU): keep what it last said
                    self.out = None;
                    self.reap();
                    break;
                }
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        while let Some(nl) = self.pending.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=nl).collect();
            if let Some((i, g)) = parse_nvidia_line(&String::from_utf8_lossy(&line)) {
                if i >= self.gpus.len() {
                    self.gpus.resize(i + 1, Gpu::default());
                }
                self.gpus[i] = g;
            }
        }
    }

    fn reap(&mut self) {
        if self.pid > 0 {
            // SAFETY: waits for our own child
            unsafe { libc::waitpid(self.pid, std::ptr::null_mut(), 0) };
            self.pid = 0;
        }
    }
}

impl Drop for NvSmi {
    fn drop(&mut self) {
        if self.pid > 0 {
            // SAFETY: signals our own child, which has not been reaped yet
            unsafe { libc::kill(self.pid, libc::SIGTERM) };
        }
        self.reap();
    }
}

/// One line of nvidia-smi output: index, name, utilisation, memory used and total in MiB,
/// temperature, power. Fields it cannot read come as "[N/A]".
fn parse_nvidia_line(l: &str) -> Option<(usize, Gpu)> {
    let f: Vec<&str> = l.split(',').map(str::trim).collect();
    if f.len() < 7 {
        return None;
    }
    let gpu = Gpu {
        name: f[1].to_string(),
        util: parse_f64(f[2]).unwrap_or(0.0) as f32,
        mem_used: f[3].parse::<u64>().unwrap_or(0) << 20,
        mem_total: f[4].parse::<u64>().unwrap_or(0) << 20,
        temp: parse_f64(f[5]).map(|v| v as f32),
        power: parse_f64(f[6]).map(|v| v as f32),
    };
    Some((f[0].parse().ok()?, gpu))
}

impl HwStat {
    fn init(&mut self) {
        // hwmon temperature inputs
        if let Ok(rd) = fs::read_dir("/sys/class/hwmon") {
            // hwmon0, hwmon1, ... in number order
            let mut dirs: Vec<(u32, std::path::PathBuf)> = rd
                .flatten()
                .map(|e| (e.file_name().to_str().and_then(|n| n.strip_prefix("hwmon")).and_then(|n| n.parse().ok()).unwrap_or(u32::MAX), e.path()))
                .collect();
            dirs.sort_unstable_by_key(|d| d.0);
            for (_, d) in dirs {
                let chip = read_string(&format!("{}/name", d.display())).unwrap_or_default();
                for n in 1..=12 {
                    let input = format!("{}/temp{n}_input", d.display());
                    if !std::path::Path::new(&input).exists() {
                        continue;
                    }
                    let label = read_string(&format!("{}/temp{n}_label", d.display()))
                        .unwrap_or_else(|| format!("{chip} {n}"));
                    if self.sensors.len() < 24 {
                        self.sensors.push(Sensor { label, chip: chip.clone(), path: input, temp: 0.0 });
                    }
                }
            }
        }
        if self.sensors.is_empty() {
            for n in 0..8 {
                let p = format!("/sys/class/thermal/thermal_zone{n}/temp");
                if std::path::Path::new(&p).exists() {
                    let label = read_string(&format!("/sys/class/thermal/thermal_zone{n}/type"))
                        .unwrap_or_else(|| format!("zone{n}"));
                    self.sensors.push(Sensor { chip: label.clone(), label, path: p, temp: 0.0 });
                }
            }
        }
        // AMD GPUs via sysfs
        if let Ok(rd) = fs::read_dir("/sys/class/drm") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("card") && !name.contains('-') {
                    let dev = format!("/sys/class/drm/{name}/device");
                    if read_string(&format!("{dev}/vendor")).as_deref() == Some("0x1002")
                        && std::path::Path::new(&format!("{dev}/gpu_busy_percent")).exists()
                    {
                        self.amd.push(dev);
                    }
                }
            }
        }
        self.nv = NvSmi::start();
    }

    fn update_sensors(&mut self, buf: &mut Vec<u8>) {
        for s in &mut self.sensors {
            if read_into(&s.path, buf) {
                s.temp = parse_i64(buf.trim_ascii()) as f32 / 1000.0;
            }
        }
    }

    pub fn cpu_temp(&self) -> Option<f32> {
        const CHIPS: [&str; 6] = ["coretemp", "k10temp", "zenpower", "cpu_thermal", "x86_pkg_temp", "cpu-thermal"];
        self.sensors
            .iter()
            .find(|s| CHIPS.contains(&s.chip.as_str()) && (s.label.contains("Package") || s.label.contains("Tctl") || s.label.contains("Tdie")))
            .or_else(|| self.sensors.iter().find(|s| CHIPS.contains(&s.chip.as_str())))
            .or_else(|| self.sensors.first())
            .map(|s| s.temp)
    }

    fn update_battery(&mut self) {
        let Ok(rd) = fs::read_dir("/sys/class/power_supply") else { return };
        for e in rd.flatten() {
            let p = e.path();
            let p = p.display();
            if read_string(&format!("{p}/type")).as_deref() == Some("Battery") {
                self.battery.present = true;
                self.battery.pct = read_string(&format!("{p}/capacity")).and_then(|s| s.parse().ok()).unwrap_or(0);
                let st = read_string(&format!("{p}/status")).unwrap_or_default();
                self.battery.charging = st == "Charging" || st == "Full";
                return;
            }
        }
        self.battery.present = false;
    }

    fn update_gpus(&mut self) {
        let mut v: Vec<Gpu> = Vec::new();
        for dev in &self.amd {
            let util = read_string(&format!("{dev}/gpu_busy_percent")).and_then(|s| parse_f64(&s)).unwrap_or(0.0) as f32;
            let used = read_string(&format!("{dev}/mem_info_vram_used")).and_then(|s| s.parse().ok()).unwrap_or(0);
            let total = read_string(&format!("{dev}/mem_info_vram_total")).and_then(|s| s.parse().ok()).unwrap_or(0);
            let temp = fs::read_dir(format!("{dev}/hwmon"))
                .ok()
                .and_then(|mut r| r.next())
                .and_then(|e| e.ok())
                .and_then(|e| read_string(&format!("{}/temp1_input", e.path().display())))
                .and_then(|s| parse_f64(&s))
                .map(|t| t as f32 / 1000.0);
            v.push(Gpu { name: "AMD GPU".into(), util, mem_used: used, mem_total: total, temp, power: None });
        }
        if let Some(nv) = &mut self.nv {
            nv.poll();
            v.extend(nv.gpus.iter().cloned());
        }
        if self.gpu_hist.len() < v.len() {
            self.gpu_hist.resize(v.len(), Hist::default());
        }
        for (i, g) in v.iter().enumerate() {
            self.gpu_hist[i].push(g.util);
        }
        self.gpus = v;
    }
}

// ----------------------------------------------------------------- pressure

/// A decimal number such as `12`, `-0.5` or `3.25`. Smaller than `str::parse::<f64>`,
/// which brings large tables into the binary, and exact enough for what /proc reports.
pub fn parse_f64(s: &str) -> Option<f64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if (int.is_empty() && frac.is_empty()) || !int.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut v = int.bytes().fold(0.0, |v, c| v * 10.0 + (c - b'0') as f64);
    let mut unit = 1.0;
    for c in frac.bytes() {
        unit /= 10.0;
        v += (c - b'0') as f64 * unit;
    }
    Some(if neg { -v } else { v })
}

/// Share of the last 10 seconds in which at least one task was stalled waiting for the
/// resource, in percent. `None` when the kernel has no pressure stall information.
#[derive(Default)]
pub struct Pressure {
    pub cpu: Option<f32>,
    pub mem: Option<f32>,
    pub io: Option<f32>,
}

impl Pressure {
    fn update(&mut self, buf: &mut Vec<u8>) {
        let mut read = |path: &str| if read_into(path, buf) { parse_pressure(buf) } else { None };
        self.cpu = read("/proc/pressure/cpu");
        self.mem = read("/proc/pressure/memory");
        self.io = read("/proc/pressure/io");
    }
}

/// The `avg10` value of the `some` line of a /proc/pressure file.
fn parse_pressure(buf: &[u8]) -> Option<f32> {
    let line = std::str::from_utf8(buf).ok()?.lines().find_map(|l| l.strip_prefix("some "))?;
    parse_f64(line.split_ascii_whitespace().find_map(|f| f.strip_prefix("avg10="))?).map(|v| v as f32)
}

// ---------------------------------------------------------------- processes

/// Disk traffic of one process: totals from /proc/<pid>/io, and rates once two samples exist.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcIo {
    pub read: u64,
    pub written: u64,
    /// Bytes read and written per second.
    pub rates: Option<(f64, f64)>,
}

impl ProcIo {
    /// Parse /proc/<pid>/io text. `prev` is the sample taken `dt` seconds earlier.
    fn parse(buf: &[u8], prev: Option<ProcIo>, dt: f64) -> Option<ProcIo> {
        let value = |key: &[u8]| buf.split(|&b| b == b'\n').find_map(|l| l.strip_prefix(key)).map(parse_u64);
        let (read, written) = (value(b"read_bytes: ")?, value(b"write_bytes: ")?);
        let rate = |new: u64, old: u64| new.saturating_sub(old) as f64 / dt;
        Some(ProcIo { read, written, rates: prev.map(|p| (rate(read, p.read), rate(written, p.written))) })
    }
}

pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub name: String,
    pub cmd: String,
    pub state: u8,
    pub nice: i32,
    pub pri: i32,
    pub threads: u32,
    pub virt: u64,
    pub rss: u64,
    pub ticks: u64,
    pub start: u64,
    pub cpu: f32,
    pub mem: f32,
    /// `None` when I/O is not being collected or the kernel does not let us read it.
    pub io: Option<ProcIo>,
    prev_ticks: u64,
    epoch: u32,
}

#[cfg(test)]
impl Proc {
    /// A process for tests that do not read /proc.
    pub fn fake(pid: u32, ppid: u32, name: &str, cpu: f32) -> Self {
        Proc {
            pid, ppid, uid: 0, name: name.into(), cmd: name.into(), state: b'S', nice: 0, pri: 20, threads: 1,
            virt: 0, rss: 0, ticks: 0, start: pid as u64, cpu, mem: 0.0, io: None, prev_ticks: 0, epoch: 0,
        }
    }
}

#[derive(Default)]
pub struct ProcStat {
    pub map: FastMap<u32, Proc>,
    pub users: FastMap<u32, String>,
    pub total_threads: u32,
    pub running: u32,
    /// When per-process I/O was last sampled; `None` while it is switched off.
    io_last: Option<Instant>,
    epoch: u32,
    page: u64,
    tck: f64,
}

impl ProcStat {
    fn init(&mut self, buf: &mut Vec<u8>) {
        self.page = page_size();
        self.tck = clk_tck();
        if read_into("/etc/passwd", buf) {
            for line in String::from_utf8_lossy(buf).lines() {
                let mut it = line.split(':');
                if let (Some(name), _, Some(uid)) = (it.next(), it.next(), it.next())
                    && let Ok(uid) = uid.parse::<u32>()
                {
                    self.users.entry(uid).or_insert_with(|| name.to_string());
                }
            }
        }
    }

    pub fn user(&self, uid: u32) -> std::borrow::Cow<'_, str> {
        match self.users.get(&uid) {
            Some(s) => std::borrow::Cow::Borrowed(s),
            None => std::borrow::Cow::Owned(uid.to_string()),
        }
    }

    fn update(&mut self, buf: &mut Vec<u8>, path: &mut String, mem_total: u64, dt: f64) {
        self.epoch = self.epoch.wrapping_add(1);
        let epoch = self.epoch;
        let Ok(rd) = fs::read_dir("/proc") else { return };
        let tick_scale = 100.0 / (self.tck * dt) as f32;
        let (page, mt) = (self.page, mem_total.max(1) as f32);
        let (mut threads, mut running) = (0u32, 0u32);
        let mut cbuf: Vec<u8> = Vec::with_capacity(4096);

        for ent in rd.flatten() {
            let nb = ent.file_name();
            let nb = nb.as_bytes();
            if nb.is_empty() || !nb[0].is_ascii_digit() {
                continue;
            }
            let pid = parse_u64(nb) as u32;
            path.clear();
            let _ = write!(path, "/proc/{pid}/stat");
            if !read_into(path, buf) {
                continue;
            }
            let (Some(lp), Some(rp)) = (buf.iter().position(|&b| b == b'('), buf.iter().rposition(|&b| b == b')')) else {
                continue;
            };
            if rp + 2 >= buf.len() {
                continue;
            }
            let comm = &buf[lp + 1..rp];
            let mut f = fields(&buf[rp + 2..]);
            let state = f.next().and_then(|s| s.first().copied()).unwrap_or(b'?');
            let ppid = f.next().map(parse_u64).unwrap_or(0) as u32;
            let mut f = f.skip(9); // pgrp session tty tpgid flags minflt cminflt majflt cmajflt
            let utime = f.next().map(parse_u64).unwrap_or(0);
            let stime = f.next().map(parse_u64).unwrap_or(0);
            let mut f = f.skip(2); // cutime cstime
            let pri = f.next().map(parse_i64).unwrap_or(0) as i32;
            let nice = f.next().map(parse_i64).unwrap_or(0) as i32;
            let nthr = f.next().map(parse_u64).unwrap_or(1) as u32;
            let mut f = f.skip(1); // itrealvalue
            let start = f.next().map(parse_u64).unwrap_or(0);
            let virt = f.next().map(parse_u64).unwrap_or(0);
            let rss = f.next().map(parse_u64).unwrap_or(0) * page;
            let ticks = utime + stime;

            threads += nthr;
            if state == b'R' {
                running += 1;
            }

            match self.map.get_mut(&pid) {
                Some(p) if p.start == start => {
                    p.cpu = ticks.saturating_sub(p.prev_ticks) as f32 * tick_scale;
                    p.prev_ticks = ticks;
                    p.ticks = ticks;
                    p.ppid = ppid;
                    p.state = state;
                    p.nice = nice;
                    p.pri = pri;
                    p.threads = nthr;
                    p.virt = virt;
                    p.rss = rss;
                    p.mem = rss as f32 * 100.0 / mt;
                    p.epoch = epoch;
                    if p.name.as_bytes() != comm {
                        p.name = String::from_utf8_lossy(comm).into_owned();
                    }
                    // a process read just after fork may not have its command line yet; kernel
                    // threads and zombies never do, so do not open the file for them every tick
                    if p.cmd.is_empty() && state != b'Z' && !is_kthread(pid, ppid) {
                        p.cmd = read_cmdline(path, pid, &mut cbuf);
                    }
                }
                _ => {
                    // New process (or recycled pid): resolve owner and command line once.
                    path.clear();
                    let _ = write!(path, "/proc/{pid}");
                    let uid = fs::metadata(&*path).map(|m| m.uid()).unwrap_or(0);
                    let name = String::from_utf8_lossy(comm).into_owned();
                    let cmd = read_cmdline(path, pid, &mut cbuf);
                    self.map.insert(
                        pid,
                        Proc {
                            pid, ppid, uid, name, cmd, state, nice, pri, threads: nthr, virt, rss, ticks, start,
                            cpu: 0.0,
                            mem: rss as f32 * 100.0 / mt,
                            io: None,
                            prev_ticks: ticks,
                            epoch,
                        },
                    );
                }
            }
        }
        self.map.retain(|_, p| p.epoch == epoch);
        self.total_threads = threads;
        self.running = running;
        if self.io_on() {
            self.sample_io(buf, path);
        }
    }

    pub fn io_on(&self) -> bool {
        self.io_last.is_some()
    }

    /// Switch per-process I/O on or off. It costs one more file per process and refresh, so it
    /// is only collected while shown. Switching on takes the first sample right away.
    pub fn set_io(&mut self, on: bool) {
        self.io_last = None;
        for p in self.map.values_mut() {
            p.io = None;
        }
        if on {
            self.sample_io(&mut Vec::with_capacity(256), &mut String::with_capacity(32));
        }
    }

    fn sample_io(&mut self, buf: &mut Vec<u8>, path: &mut String) {
        let now = Instant::now();
        let dt = self.io_last.map_or(1.0, |t| now.duration_since(t).as_secs_f64().max(0.001));
        self.io_last = Some(now);
        for p in self.map.values_mut() {
            path.clear();
            let _ = write!(path, "/proc/{}/io", p.pid);
            p.io = if read_into(path, buf) { ProcIo::parse(buf, p.io, dt) } else { None };
        }
    }
}

/// Kernel threads are kthreadd (pid 2) and its children.
pub fn is_kthread(pid: u32, ppid: u32) -> bool {
    pid == 2 || ppid == 2
}

fn read_cmdline(path: &mut String, pid: u32, buf: &mut Vec<u8>) -> String {
    path.clear();
    let _ = write!(path, "/proc/{pid}/cmdline");
    if !read_into(path, buf) || buf.is_empty() {
        return String::new();
    }
    while buf.last() == Some(&0) {
        buf.pop();
    }
    for b in buf.iter_mut() {
        if *b == 0 {
            *b = b' ';
        }
    }
    String::from_utf8_lossy(buf).into_owned()
}

// ------------------------------------------------------------------- system

pub struct System {
    pub host: String,
    pub kernel: String,
    pub cpu: CpuStat,
    pub mem: MemStat,
    pub pressure: Pressure,
    pub disk: DiskStat,
    pub net: NetStat,
    pub hw: HwStat,
    pub procs: ProcStat,
    buf: Vec<u8>,
    path: String,
    last: Instant,
    tick: u64,
}

impl System {
    pub fn new() -> Self {
        let mut s = System {
            host: read_string("/proc/sys/kernel/hostname").unwrap_or_default(),
            kernel: read_string("/proc/sys/kernel/osrelease").unwrap_or_default(),
            cpu: CpuStat::default(),
            mem: MemStat::default(),
            pressure: Pressure::default(),
            disk: DiskStat::default(),
            net: NetStat::default(),
            hw: HwStat::default(),
            procs: ProcStat::default(),
            buf: Vec::with_capacity(64 * 1024),
            path: String::with_capacity(64),
            last: Instant::now(),
            tick: 0,
        };
        let mut buf = std::mem::take(&mut s.buf);
        s.cpu.init(&mut buf);
        s.procs.init(&mut buf);
        s.buf = buf;
        s.hw.init();
        s.refresh();
        s
    }

    pub fn refresh(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().max(0.001);
        self.last = now;
        let mut buf = std::mem::take(&mut self.buf);
        let mut path = std::mem::take(&mut self.path);

        self.cpu.update(&mut buf);
        self.cpu.update_load(&mut buf);
        self.mem.update(&mut buf);
        self.pressure.update(&mut buf);
        self.net.update(&mut buf, dt);
        self.disk.update_io(&mut buf, dt);
        self.procs.update(&mut buf, &mut path, self.mem.total, dt);
        if self.tick.is_multiple_of(5) {
            self.disk.update_mounts(&mut buf);
            self.hw.update_battery();
            self.cpu.update_freq(&mut path, &mut buf);
        }
        if self.tick.is_multiple_of(2) {
            self.hw.update_sensors(&mut buf);
        }
        self.hw.update_gpus();

        self.buf = buf;
        self.path = path;
        self.tick += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_parsing() {
        assert_eq!(parse_u64(b"12345 rest"), 12345);
        assert_eq!(parse_i64(b"-20"), -20);
        assert_eq!(parse_i64(b"19"), 19);
        assert_eq!(fields(b" a  b\tc\n").count(), 3);
    }

    #[test]
    fn history_is_bounded() {
        let mut h = Hist::default();
        for i in 0..(HIST + 50) {
            h.push(i as f32);
        }
        assert_eq!(h.v.len(), HIST);
        assert_eq!(h.v.front().copied(), Some(50.0));
        assert_eq!(h.max(), (HIST + 49) as f32);
    }

    #[test]
    fn cpu_percentages() {
        let prev = [100, 0, 50, 800, 50, 0, 0, 0];
        let cur = [200, 0, 100, 1600, 100, 0, 0, 0]; // +100 user, +50 sys, +800 idle, +50 iowait
        let d = Vec2::new(cur, prev);
        assert!((d.busy_pct() - 15.0).abs() < 1e-3);
        assert!((d.pct(&[0]) - 10.0).abs() < 1e-3);
        assert!((d.pct(&[4]) - 5.0).abs() < 1e-3);
    }

    fn net_dev(lines: &[(&str, u64, u64)]) -> Vec<u8> {
        let mut s = String::from("Inter-|   Receive\n face |bytes\n");
        for (n, rx, tx) in lines {
            let _ = writeln!(s, "{n:>6}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0");
        }
        s.into_bytes()
    }

    #[test]
    fn network_rates_and_removed_interfaces() {
        let mut n = NetStat::default();
        n.ingest(&net_dev(&[("lo", 9, 9), ("eth0", 1000, 500), ("veth1", 0, 0)]), 1.0);
        assert_eq!(n.ifaces.len(), 2, "lo is skipped");
        assert_eq!(n.rx_rate, 0.0, "no rate from the first sample");
        n.ingest(&net_dev(&[("eth0", 3000, 1500), ("veth1", 100, 0)]), 2.0);
        assert_eq!((n.rx_rate, n.tx_rate), (1050.0, 500.0));
        n.ingest(&net_dev(&[("eth0", 3000, 1500)]), 1.0);
        assert_eq!(n.ifaces.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["eth0"], "veth1 is gone");
        assert_eq!((n.rx_total, n.tx_total), (3000, 1500));
    }

    fn diskstats(lines: &[(&str, u64, u64)]) -> Vec<u8> {
        let mut s = String::new();
        for (n, r, w) in lines {
            let _ = writeln!(s, "   8 0 {n} 1 0 {r} 0 1 0 {w} 0 0 0 0");
        }
        s.into_bytes()
    }

    #[test]
    fn disk_rates_skip_partitions_and_forget_unplugged() {
        let calls = std::cell::Cell::new(0);
        let whole = |n: &str| {
            calls.set(calls.get() + 1);
            !n.ends_with(char::is_numeric)
        };
        let mut d = DiskStat::default();
        d.ingest_io(&diskstats(&[("sda", 0, 0), ("sda1", 0, 0), ("sdb", 0, 0), ("loop0", 0, 0)]), 1.0, whole);
        d.ingest_io(&diskstats(&[("sda", 4, 2), ("sda1", 4, 2), ("sdb", 2, 0)]), 1.0, whole);
        assert_eq!((d.r_rate, d.w_rate), (6.0 * 512.0, 2.0 * 512.0));
        assert_eq!(calls.get(), 3, "each new name is checked once");
        d.ingest_io(&diskstats(&[("sda", 4, 2), ("sda1", 4, 2)]), 1.0, whole);
        assert_eq!(d.io.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["sda"], "sdb was unplugged");
    }

    #[test]
    fn mount_paths_are_unescaped() {
        assert_eq!(unescape_mount(r"/mnt/My\040Disk\011x\134y\012z"), "/mnt/My Disk\tx\\y\nz");
        assert_eq!(unescape_mount(r"/plain/\0x/end\"), r"/plain/\0x/end\", "not an escape: left alone");
        assert_eq!(unescape_mount(r"/m\303\251dia"), "/média", "multi-byte UTF-8");
    }

    fn stat(cores: &[(u32, u64, u64)]) -> Vec<u8> {
        let (busy, idle) = cores.iter().fold((0, 0), |(b, i), c| (b + c.1, i + c.2));
        let mut s = format!("cpu  {busy} 0 0 {idle} 0 0 0 0 0 0\n");
        for (n, b, i) in cores {
            let _ = writeln!(s, "cpu{n} {b} 0 0 {i} 0 0 0 0 0 0");
        }
        s.push_str("intr 1 2 3\nctxt 99\n");
        s.into_bytes()
    }

    #[test]
    fn cores_keep_their_numbers_when_some_are_offline() {
        let mut c = CpuStat::default();
        c.ingest(&stat(&[(0, 0, 0), (1, 0, 0), (2, 0, 0), (3, 0, 0)]));
        // cpu1 goes offline: cpu2 and cpu3 must keep their own numbers and counters
        c.ingest(&stat(&[(0, 10, 90), (2, 50, 50), (3, 100, 0)]));
        assert_eq!((c.ncpu, c.core_ids.as_slice()), (3, &[0, 2, 3][..]));
        assert_eq!(c.cores, [10.0, 50.0, 100.0]);
        assert!((c.total - 100.0 * 160.0 / 300.0).abs() < 1e-3);
        // cpu1 comes back with counters that do not follow on from before
        c.ingest(&stat(&[(0, 20, 180), (1, 5, 5), (2, 100, 100), (3, 100, 100)]));
        assert_eq!(c.core_ids, [0, 1, 2, 3]);
        assert_eq!(c.cores, [10.0, 0.0, 50.0, 0.0]);
    }

    #[test]
    fn decimals_parse() {
        assert_eq!(parse_f64("0.52"), Some(0.52));
        assert_eq!(parse_f64(" 12 "), Some(12.0));
        assert_eq!(parse_f64("-3.5"), Some(-3.5));
        assert_eq!(parse_f64(".5"), Some(0.5));
        assert_eq!(parse_f64("123456.78"), Some(123456.78));
        for bad in ["", ".", "[N/A]", "1.2.3", "1e5", "-"] {
            assert_eq!(parse_f64(bad), None, "{bad}");
        }
    }

    #[test]
    fn nvidia_lines() {
        let (i, g) = parse_nvidia_line("1, NVIDIA GeForce RTX 3080, 42, 1024, 10240, 61, 220.50\n").unwrap();
        assert_eq!((i, g.name.as_str(), g.util, g.mem_used, g.mem_total), (1, "NVIDIA GeForce RTX 3080", 42.0, 1024 << 20, 10240 << 20));
        assert_eq!((g.temp, g.power), (Some(61.0), Some(220.5)));
        let (_, g) = parse_nvidia_line("0, Tesla T4, 0, 0, 15360, 35, [N/A]").unwrap();
        assert_eq!(g.power, None);
        assert!(parse_nvidia_line("No devices were found").is_none());
    }

    #[test]
    fn pressure_reads_the_some_line() {
        let text = b"some avg10=12.34 avg60=5.00 avg300=1.00 total=99\nfull avg10=3.00 avg60=0.00 avg300=0.00 total=9\n";
        assert_eq!(parse_pressure(text), Some(12.34));
        assert_eq!(parse_pressure(b"full avg10=3.00 avg60=0.00\n"), None);
        assert_eq!(parse_pressure(b""), None);
    }

    #[test]
    fn process_io_rates() {
        let text = |r: u64, w: u64| format!("rchar: 9\nwchar: 9\nsyscr: 1\nsyscw: 1\nread_bytes: {r}\nwrite_bytes: {w}\ncancelled_write_bytes: 7\n");
        let a = ProcIo::parse(text(1000, 500).as_bytes(), None, 1.0).unwrap();
        assert_eq!(a, ProcIo { read: 1000, written: 500, rates: None }, "no rate from the first sample");
        let b = ProcIo::parse(text(5000, 500).as_bytes(), Some(a), 2.0).unwrap();
        assert_eq!(b.rates, Some((2000.0, 0.0)));
        assert_eq!(ProcIo::parse(b"rchar: 9\n", Some(b), 1.0), None);
    }

    #[test]
    fn process_io_is_collected_only_while_on() {
        let me = std::process::id();
        let mut s = System::new();
        assert!(s.procs.map[&me].io.is_none());
        s.procs.set_io(true);
        assert_eq!(s.procs.map[&me].io.map(|io| io.rates), Some(None));
        s.refresh();
        assert!(s.procs.map[&me].io.unwrap().rates.is_some());
        s.procs.set_io(false);
        s.refresh();
        assert!(s.procs.map.values().all(|p| p.io.is_none()));
    }

    #[test]
    fn live_system_is_sane() {
        let mut s = System::new();
        std::thread::sleep(std::time::Duration::from_millis(50));
        s.refresh();
        assert!(s.mem.total > 0 && s.mem.avail <= s.mem.total);
        assert!(s.cpu.ncpu >= 1 && s.cpu.total <= 100.0);
        assert!(s.procs.map.contains_key(&std::process::id()));
    }
}

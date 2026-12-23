# xtop

A fast, modern terminal system monitor for Linux, written in Rust. It combines the
useful parts of `top`, `htop`, `ptop` and `btop++` in one small binary.

![xtop](screenshot.png)

## Features

| Area | What you get | Inspired by |
| --- | --- | --- |
| CPU | Total usage history as a braille graph, per-core meters (a compact heat strip on many-core machines), user / sys / iowait split, average frequency, load average, uptime | btop++, top |
| Memory | Used / cache / free meters, swap, usage history graph | btop++, htop |
| Disks | Usage per mounted block filesystem, read and write throughput with history | btop++ |
| Network | Download graph above, upload mirrored below, auto-scaled, totals since boot, busiest interface | btop++, ptop |
| Sensors | hwmon / thermal-zone temperatures, battery level and charging state, AMD GPU (sysfs), NVIDIA GPU (via `nvidia-smi`) | btop++ |
| Processes | PID, user, priority, nice, threads, VIRT, RES, state, CPU%, MEM%, CPU time, full command line | top, htop |
| Process disk I/O | READ and WRITE per second for each process, hidden until you press `i`, `R` or `W` | htop |
| Pressure | How long tasks were stalled waiting for CPU, memory or disk, from the kernel's pressure stall information | htop |
| Sort and search | Sort by any column (keys or click the header), reverse, live filter by name, command, user or PID | htop, ptop |
| Tree view | Parent / child tree with guides, sorted within each level, branches fold and unfold | htop |
| Actions | Signal menu (TERM, KILL, INT, HUP, QUIT, STOP, CONT, USR1, USR2), renice up and down | htop, top |
| Details | Per-process popup with parent, exe, cwd, state, age, full command line | ptop |
| UI | Rounded panels, truecolor gradients, 450+ themes with a searchable live-preview picker, full mouse support, pause, adjustable refresh | btop++ |
| Kernel threads | Hidden by default, `K` toggles them | htop |

## Install

Install for all users, to `/usr/local/bin`:

```sh
curl -fsSL https://raw.githubusercontent.com/n0man-ch0wdhury/xtop/main/install.sh | sh
```

It downloads the binary of the latest release for x86_64 or ARM64 and checks it against the
release's `SHA256SUMS`. The binary is static, so it runs on any Linux distro. Only the final copy
uses `sudo`. Run it again to update, and remove xtop with `sudo rm /usr/local/bin/xtop`.

For the [tiny build](#tiny-build), under 200 KB and up to 10% slower, add `XTOP_TINY=1`:

```sh
curl -fsSL https://raw.githubusercontent.com/n0man-ch0wdhury/xtop/main/install.sh | XTOP_TINY=1 sh
```

On other CPUs, or before the first release, it builds from source instead, which needs tar, a C
compiler and Rust 1.88 or newer. A build of your own is tuned for your CPU and about 20% faster
than the release binary. To build from source anyway, set `XTOP_SOURCE=1`, or `XTOP_REF` to a
branch, tag or commit.

| Distro | To build from source, install these first |
| --- | --- |
| Arch, Manjaro | `sudo pacman -S --needed curl tar base-devel rust` |
| Fedora | `sudo dnf install curl tar gcc cargo` |
| Alpine | `apk add curl tar build-base cargo` (as root) |
| Debian, Ubuntu | `sudo apt install curl tar build-essential`, and Rust from [rustup.rs](https://rustup.rs) |
| openSUSE | `sudo zypper install curl tar gcc`, and Rust from [rustup.rs](https://rustup.rs) |

Other distros work the same way with their own package names. If the packaged Rust is older than
1.88, use rustup.

To install without `sudo`, choose a folder you own:

```sh
curl -fsSL https://raw.githubusercontent.com/n0man-ch0wdhury/xtop/main/install.sh | XTOP_BIN_DIR="$HOME/.local/bin" sh
```

Releases are made by pushing a tag that matches the version in `Cargo.toml`, such as `v0.1.0`.
The Release workflow builds the binaries and publishes them.

Or build and run it from a checkout without installing:

```sh
cargo build --release
./target/release/xtop
```

`.cargo/config.toml` builds with `-C target-cpu=native` for the machine you compile on.
Delete that file if you need a binary you can copy to other CPUs.

## Keys

| Key | Action |
| --- | --- |
| Up Down PgUp PgDn Home End, mouse wheel | move the selection |
| `/` or F3 | filter (Enter keeps it, Esc clears it) |
| `t` or F5 | process tree |
| Left Right | in the tree: fold or unfold a branch; Left on anything else goes to the parent |
| `c` `m` `p` `n` `u` `e` | sort by CPU, memory, PID, name, user, CPU time |
| `i` | show or hide disk reads and writes per process |
| `R` `W` | sort by disk reads, writes (shows them if hidden) |
| `r` | reverse sort |
| `k`, Del or F9 | signal menu |
| `[` `]` (or F7 F8) | lower / raise nice value |
| Enter | process details |
| Space | pause updates |
| `+` `-` | slower / faster refresh |
| `T` | theme picker: type to search, Up Down to preview, Enter saves it, Esc cancels |
| `K` | show or hide kernel threads |
| `?` | help |
| `q` or Ctrl-C | quit |

## Disk I/O and stalls

READ and WRITE are bytes per second that really reached the disk, so data served from the page
cache does not count. `-` means the kernel does not let you read it: without root you normally see
only your own processes. When a process collects a finished child, the kernel adds the child's
total to the parent, which can show as a short spike on a shell or build tool.

`stall` in the CPU, Memory and Disks panels is the share of the last 10 seconds in which at least
one task was waiting for that resource. A high value means something is being held up, even when
the usage figures look fine. It is hidden when the kernel does not provide `/proc/pressure`.

## Options

```
-d, --delay <ms>       refresh interval (default 1000, 250 to 10000)
    --theme <name>     colour theme (default xtop)
    --list-themes      print all theme names and exit
    --tree             start in tree view
    --no-mouse         do not capture the mouse
    --snapshot <WxH>   print one frame as ANSI text and exit
    --keys <list>      with --snapshot or --bench, keys to press first (for example t,down,enter)
    --bench <N>        headless timing of N collect + sort + render cycles
```

## Themes

Five themes are made for xtop: `xtop`, `tokyo`, `gruvbox`, `nord` and `mono`. They keep your
terminal's own background. Another 450 come from the terminal palettes collected by
[theme.sh](https://github.com/lemnos/theme.sh), including light ones, and paint their own background.
Colours that would be hard to read on that background are adjusted for contrast.

```sh
xtop --list-themes | grep solarized
xtop --theme dracula
```

<table>
<tr>
<td width="50%"><img src="docs/screenshots/dracula.png" alt="xtop with the dracula theme"><br><code>dracula</code></td>
<td width="50%"><img src="docs/screenshots/monokai.png" alt="xtop with the monokai theme"><br><code>monokai</code></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/nord.png" alt="xtop with the nord theme"><br><code>nord</code></td>
<td width="50%"><img src="docs/screenshots/gruvbox.png" alt="xtop with the gruvbox theme"><br><code>gruvbox</code></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/tokyo-night.png" alt="xtop with the tokyo-night theme"><br><code>tokyo-night</code></td>
<td width="50%"><img src="docs/screenshots/solarized-dark.png" alt="xtop with the solarized-dark theme"><br><code>solarized-dark</code></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/one-dark.png" alt="xtop with the one-dark theme"><br><code>one-dark</code></td>
<td width="50%"><img src="docs/screenshots/rose-pine.png" alt="xtop with the rose-pine theme"><br><code>rose-pine</code></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/github-light.png" alt="xtop with the github-light theme"><br><code>github-light</code></td>
<td width="50%"></td>
</tr>
</table>

Press `T` in xtop to browse them. Enter saves the theme to `~/.xtop/config`, so it is used next time.

theme.sh is MIT licensed (see `themes/LICENSE-theme.sh`). Each palette belongs to its author; theme.sh
keeps a [partial list of credits](https://github.com/lemnos/theme.sh/blob/master/CREDITS.md).

## Config file

xtop reads `~/.xtop/config` at startup. Picking a theme creates it, or you can write it yourself:

```
theme = dracula
delay = 1000     # refresh interval in milliseconds, 250 to 10000
tree = false     # start in tree view
mouse = true     # capture the mouse
```

Command-line options override the file. Only the theme is saved by xtop itself.

## Why it is fast

- **No libraries between you and the kernel.** All data comes from `/proc` and `/sys`,
  parsed as bytes with one reused buffer per refresh. There is no `sysinfo` dependency.
- **Work done once.** Owner and command line of a process are read when it first appears;
  later refreshes only read `/proc/<pid>/stat`. Mount usage, battery and CPU frequency refresh
  every fifth tick. Per-process disk I/O is only read while its columns are shown.
- **Cheap data structures.** Processes live in a map with a multiplicative integer hasher.
  Tree guides are stored as a bit mask per row and expanded only for visible rows.
- **Redraw only when something changed.** The loop blocks until the next tick or input event, and
  only the cells that differ from the previous frame are sent to the terminal.
- **A small terminal layer of its own.** `src/term.rs` draws into a grid of cells, and handles raw
  mode, keys and mouse clicks, in about 800 lines instead of ratatui and crossterm. Rendering a
  frame became almost twice as fast (0.27 ms instead of 0.47 ms for the release binary, on a
  Ryzen 5 7535HS).
- **Release profile:** `opt-level = 3`, fat LTO, one codegen unit, `panic = "abort"`, stripped,
  native CPU tuning.

Measured on a 2-core VM with 70 processes (release build):

| Measurement | Result |
| --- | --- |
| Collect all of `/proc` | 0.4 to 0.5 ms |
| Sort and filter | about 2 microseconds |
| Render a 200x60 frame | 0.3 to 0.4 ms |
| Peak memory (RSS) | 3.9 MB |
| CPU used while idle at the 1 s refresh | about 0.1% of one core |
| Binary size | 0.7 MB static release, under 200 KB [tiny](#tiny-build) |

Process count dominates: collection cost grows linearly with the number of processes.

## Tiny build

Linux once fit on a 1.44 MB floppy, with room for the programs. xtop's tiny build is 199 KB,
a single static file for x86_64 or ARM64 with every feature of the normal one:

```sh
rustup toolchain install nightly-2026-12-23 --profile minimal -c rust-src -t x86_64-unknown-linux-musl
sh build-tiny.sh
```

How it got from 1,140 KB (v0.1.0) to 199 KB:

| Step | Size |
| --- | --- |
| v0.1.0 release binary | 1,140 KB |
| Optimise for size (`opt-level = "z"`) | 939 KB |
| Rebuild std for size, with no panic messages, unwinding or backtraces | 465 KB |
| Own terminal layer instead of ratatui and crossterm | 330 KB |
| Theme palettes packed into bytes while compiling; `nvidia-smi` started once, not polled from a thread | 272 KB |
| Only the 8 palette colours that are used; no float formatting or parsing tables | 231 KB |
| `posix_spawn` instead of `std::process::Command`; errors printed without `Debug` | 207 KB |
| No page padding, no libm `powf`, no 128-bit number formatting | 199 KB |

The tiny build is up to 10% slower than the normal release binary, still faster than v0.1.0, and
ends without a message if it panics.
CI fails a build that goes over 200,000 bytes. The releases carry it as `xtop-<cpu>-linux-tiny`.

## Tested, and not tested

Tested: unit tests (`cargo test`), a pseudo-terminal run with keyboard and mouse input, signal and
renice actions on a real process, rendering at 16 terminal sizes from 1x1 to 300x90 in a build with
overflow checks, and values cross-checked against `free` and `df`.

Tested on one laptop (Ryzen 7 250 with Radeon 780M): temperature sensors (idle and under CPU load),
battery level (idle on AC, discharging and charging), and AMD GPU usage, VRAM and temperature, all
checked against the values in `/sys`.

Not tested on real hardware: NVIDIA GPUs (only the parsing of sample `nvidia-smi` output was
checked), discrete or multiple AMD GPUs, and AMD GPU usage under heavy load.

## Limits and ideas

- Linux only for now. macOS and BSD would need new collectors.
- No per-process network I/O, and no Intel GPU support.
- Only the theme is saved automatically; other settings are edited in the config file.
- Possible next steps: profile-guided optimization (PGO), a container-aware mode.

## License

MIT, see [LICENSE](LICENSE). The bundled palettes are covered in [Themes](#themes).

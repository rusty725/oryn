# Oryn

**A terminal hardware monitor that puts temperatures first.**

Oryn shows every temperature sensor in your machine in one table (CPU cores,
GPU edge, hotspot and individual VRAM chips, each RAM stick, NVMe, SATA and USB
drives, chipset, network cards), each with its live value, a bar against its
critical limit, min/max, trend and history graph. Around it sit btop-style
panels for CPU, GPU, memory, disks, network, processes and system specs, which
you can show, hide and rearrange.

![Oryn 0.1.16 on CachyOS Linux in the Tokyo Night Moon color scheme, on a laptop with a Core i7-1360P](docs/screenshot.png)

<sub>Screenshot: `sudo oryn` 0.1.16 on CachyOS Linux in the Tokyo Night Moon scheme (laptop: Core i7-1360P with P- and E-cores, Iris Xe, LPDDR5, NVMe, Wi-Fi, battery), real sensors.</sub>

![Oryn 0.1.16 on FreeBSD 15.2 in the Oceanic Next color scheme, with a Ryzen 9 9950X3D and an RTX 5080](docs/screenshot-freebsd.png)

<sub>Screenshot: `sudo oryn` 0.1.16 on FreeBSD 15.2 in the Oceanic Next scheme (Ryzen 9 9950X3D, RTX 5080, DDR5, NVMe and SATA drives), real sensors.</sub>

## Features

- **Every sensor, named.** Each sensor is labelled with the hardware it
  belongs to ("Samsung SSD 990 PRO 2TB", "Kingston KF560C36BBE-32", "AMD
  Radeon RX 7800 XT") and a colored category (CPU, GPU, RAM, NVME, SSD, HDD,
  USB, NET…). Identical chips, such as two DDR5 sticks, each get their own row.
- **CPU:** package and per-core (Intel) or per-CCD (AMD) temperatures next to
  each core's usage, live clock speed, power draw in watts, load and a usage
  graph.
- **GPU:** NVIDIA (temperature, hotspot, per-chip VRAM temperatures on GDDR6X
  and GDDR7 cards, usage, VRAM, power, fan, clocks), AMD Radeon (edge,
  junction, memory temperature and the same load figures; on FreeBSD the edge
  temperature, usage, VRAM, power and clocks) and Intel (`xe` or
  `i915`: clock speed, usage as the share of time the GPU was awake, and for
  integrated GPUs, which have no sensor of their own, the CPU package
  temperature).
- **Drives:** SATA through the `drivetemp` driver, everything else through
  SMART. Sleeping hard drives are never woken up just to read them (SMART
  queries use `-n standby`; on Linux, see the `drivetemp` caveat under
  [Hard drive temperatures](#hard-drive-hddssd-temperatures)).
- **GPU tuning** (`o`): power limit, GPU and memory clock offsets or top
  clocks, a clock cap and fans (fixed speed or a curve), for NVIDIA (Linux
  and FreeBSD), AMD and Intel (Linux), checked against the driver's ranges and
  optionally applied at boot. See [GPU tuning](#gpu-tuning).
- **Processes:** btop-like list with search, start, terminate, kill and nice.
- **Line graphs:** the CPU, GPU, network and temperature histories are drawn
  as box-drawing lines on a faint grid, one sample per column with the newest
  on the right (up to 600 samples, so wide terminals fill the whole graph);
  the CPU and GPU panels ask for 4 graph rows; a graph squeezed under 4 rows
  (a very short window) uses braille dots instead. Download and upload
  share one graph as two lines from 0 up (no longer mirrored above/below a
  middle axis).
- **Compact mode** (`c`): only the temperatures, in a dense multi-column list.
- **100 color schemes**, mouse support, °C/°F, adjustable refresh rate.
  Your theme, panels and layout are remembered.

## Requirements

**To run it**

- **Linux** (x86_64 or aarch64), or **FreeBSD** 15 (amd64). Oryn contains
  code for macOS and Windows too, but it hasn't been built or tested there yet.
- **On FreeBSD:** CPU temperatures need `kldload amdtemp` (AMD) or
  `kldload coretemp` (Intel); add it to `kld_list` in `/etc/rc.conf` to make
  it permanent. Drive temperatures need `smartmontools` and root (or the
  narrow sudoers rule under [FreeBSD](#freebsd)). NVIDIA GPUs work with the
  `nvidia-driver` package; their hotspot and VRAM temperatures (RTX 30
  GDDR6X and newer) are read from the GPU's registers through a read-only
  mapping of BAR0, which needs root (`--no-nvapi` turns it off). AMD GPUs
  need the `amdgpu` driver from `drm-kmod` and access to `/dev/dri` (root, or
  the `video` group); `oryn --gpu-info` shows what the driver answers. Build
  with `pkg install rust` or rustup.
- A terminal with UTF-8, 80×24 or larger (150 columns or wider for the
  two-column layout). 24-bit color is recommended.
- **Sensor drivers.** Most distributions load these automatically:

  | Hardware | Kernel driver |
  |----------|---------------|
  | Intel CPU | `coretemp` |
  | AMD CPU | `k10temp` |
  | DDR5 / DDR4 RAM | `spd5118` / `ee1004` (or `jc42`) |
  | NVMe drives | `nvme` (built in) |
  | SATA drives | `drivetemp` (usually **not** loaded by default) |
  | AMD GPU | `amdgpu` |

**Optional extras**

| Package | What it adds |
|---------|--------------|
| `smartmontools` | temperatures of SATA/USB drives without `drivetemp`, and of disks on macOS/Windows |
| NVIDIA driver (`nvidia-utils` on Arch) | NVIDIA GPU temperatures and the GPU panel; hotspot and VRAM chip readings come from its `libnvidia-api.so` |
| `hwdata` (Arch, Fedora) or `pci.ids` (Debian, Ubuntu) | readable names for GPUs, network cards and USB controllers |

**To build from source**

- Rust **1.95 or newer** with Cargo (`rust-version` in Cargo.toml; the
  `sysinfo` crate needs it). The `cargo` packages of Arch and current
  Fedora are new enough. On Debian and Ubuntu they are usually too old, so
  install Rust with [rustup](https://rustup.rs).
- A C linker (`gcc` or `clang`): `base-devel` on Arch, `build-essential` on
  Debian/Ubuntu.

## Installation

The [releases](https://github.com/rusty725/oryn/releases) have
ready-made packages for x86_64 (64-bit Intel/AMD): the Linux and FreeBSD
ones below are from [v0.1.19](https://github.com/rusty725/oryn/releases/tag/v0.1.19).
On other machines (aarch64…), [build from source](#any-linux-distribution-from-source).

| Package | For |
|---------|-----|
| `oryn-0.1.19-1-x86_64.pkg.tar.zst` | Arch Linux, CachyOS, EndeavourOS, Manjaro |
| `oryn_0.1.19-1_amd64.deb` | Debian 12+, Ubuntu 22.04+, Linux Mint, Pop!_OS |
| `oryn-0.1.19-1.x86_64.rpm` | Fedora, RHEL / Rocky / Alma 9+, openSUSE |
| `oryn-0.1.19-x86_64-linux.tar.gz` | any other x86_64 Linux with glibc 2.34+ |
| `oryn-0.1.19-freebsd-amd64.pkg` | FreeBSD 15 (amd64), installed with `pkg` |
| `oryn-0.1.19-amd64-freebsd.tar.gz` | FreeBSD 15 (amd64): binary, man page and instructions |

Each package installs the `oryn` command and its man page (`man oryn`).
The commands below download the file into the current folder and install
it. To check a download first, get `SHA256SUMS` from the same release and
run `sha256sum -c --ignore-missing SHA256SUMS`.

### Arch Linux, CachyOS, Manjaro

```sh
curl -LO https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-1-x86_64.pkg.tar.zst
sudo pacman -U oryn-0.1.19-1-x86_64.pkg.tar.zst
sudo pacman -S --needed --asdeps smartmontools hwdata   # optional extras
```

Or build the package yourself: the [PKGBUILD](pkg/arch/PKGBUILD) downloads
the release source, builds it, runs the tests and installs it.

```sh
git clone https://github.com/rusty725/oryn.git
cd oryn/pkg/arch
makepkg -si
```

### Debian, Ubuntu, Linux Mint, Pop!_OS

```sh
curl -LO https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn_0.1.19-1_amd64.deb
sudo apt install ./oryn_0.1.19-1_amd64.deb
sudo apt install smartmontools          # optional extra
```

The `./` matters: without it `apt` looks for a package called that name
in its repositories instead of the file.

### Fedora, RHEL, Rocky, AlmaLinux

```sh
curl -LO https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-1.x86_64.rpm
sudo dnf install ./oryn-0.1.19-1.x86_64.rpm
```

`dnf` also installs the recommended `smartmontools` and `hwdata`.

### openSUSE

```sh
curl -LO https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-1.x86_64.rpm
sudo zypper install --allow-unsigned-rpm ./oryn-0.1.19-1.x86_64.rpm
```

### Any other Linux: the .tar.gz

A plain binary plus the man page, for distributions without a package
above. Needs glibc 2.34 or newer (`ldd --version` shows yours).

```sh
curl -LO https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-x86_64-linux.tar.gz
tar xzf oryn-0.1.19-x86_64-linux.tar.gz
cd oryn-0.1.19-x86_64-linux
sudo install -Dm755 oryn /usr/local/bin/oryn
sudo install -Dm644 oryn.1 /usr/local/share/man/man1/oryn.1
# optional, for GPU settings at boot and fan curves (see GPU tuning):
sed 's|/usr/bin/oryn|/usr/local/bin/oryn|' oryn-gpu.service | sudo tee /etc/systemd/system/oryn-gpu.service >/dev/null
```

### Any Linux distribution: from source

```sh
git clone https://github.com/rusty725/oryn.git
cd oryn
cargo build --release
sudo install -Dm755 target/release/oryn /usr/local/bin/oryn
```

Or let Cargo fetch and build it into `~/.cargo/bin`:

```sh
cargo install --locked --git https://github.com/rusty725/oryn
```

### FreeBSD

Built on FreeBSD 15.1-RELEASE (amd64). With the package:

```sh
fetch https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-freebsd-amd64.pkg
sudo pkg add ./oryn-0.1.19-freebsd-amd64.pkg
```

Or with the .tar.gz:

```sh
fetch https://github.com/rusty725/oryn/releases/download/v0.1.19/oryn-0.1.19-amd64-freebsd.tar.gz
tar xzf oryn-0.1.19-amd64-freebsd.tar.gz
cd oryn-0.1.19-amd64-freebsd
sudo install -m 755 oryn /usr/local/bin/oryn
sudo install -m 644 oryn.1 /usr/local/share/man/man1/oryn.1
sudo install -m 755 oryn_gpu /usr/local/etc/rc.d/oryn_gpu   # optional, see GPU tuning
```

To check a download, get `SHA256SUMS-freebsd` from the same release and
compare it with `sha256 -r <file>`. Or build from source
(`pkg install rust git`, then the [steps above](#any-linux-distribution-from-source),
with `sudo install -m 755` in place of `install -Dm755`), or
`sh pkg/freebsd/build-pkg.sh` to make both files yourself.

**Dependencies.** Oryn only needs libraries from the FreeBSD base system
(libc, libthr, libm, libkvm, libprocstat, libgeom, libdevstat, libgcc_s),
so the package installs nothing else. These are optional and add readings:

| Optional | What it adds | How |
|----------|--------------|-----|
| `amdtemp` / `coretemp` kernel module | CPU temperatures (AMD / Intel) | `kldload amdtemp` |
| `cpuctl` kernel module | CPU power draw in watts (root) | `kldload cpuctl` |
| `smb` kernel module | DDR5 RAM temperatures, part numbers and rated speeds (root) | `kldload smb` |
| `smartmontools` package | SATA drive temperatures, SMART data | `pkg install smartmontools` |
| `dmidecode` package | RAM model and speed without root (with a sudoers rule) | `pkg install dmidecode` |
| `nvidia-driver` package | NVIDIA GPU panel (`nvidia-smi`) | `pkg install nvidia-driver` |
| `xrandr` package | Monitor lines in the specs panel (X11) | `pkg install xrandr` |

NVMe temperatures, the drive list, board and BIOS details need nothing
extra (NVMe health needs root).

**After installing on FreeBSD** (`pkg info -D oryn` shows the same steps):

```sh
# 1. CPU sensor driver: amdtemp for AMD, coretemp for Intel
sudo kldload amdtemp
# 2. CPU watts and RAM sensors
sudo kldload cpuctl smb
# keep all three after reboot
sudo sysrc kld_list+="amdtemp cpuctl smb"
# 3. optional packages
sudo pkg install smartmontools dmidecode
# 4. run: as a normal user, or with sudo for SMART, CPU watts, RAM,
#    NVMe health and NVIDIA hotspot / VRAM temperatures
oryn
sudo oryn
```

To let a normal `oryn` use `smartctl` and `dmidecode` without a password
(Oryn only ever runs them as `sudo -n`, so it never prompts). The rule
allows exactly the commands Oryn runs and nothing else, because both
programs can do far more as root (`smartctl` can change drive settings,
`dmidecode --dump-bin` overwrites files):

```sh
SMART="/usr/local/sbin/smartctl -j -n standby -i -A"
printf '%s\n' \
  "$USER ALL=(root) NOPASSWD: $SMART -d nvme /dev/nvme[0-9], $SMART -d nvme /dev/nvme[1-9][0-9]" \
  "$USER ALL=(root) NOPASSWD: $SMART -d atacam /dev/ada[0-9], $SMART -d atacam /dev/ada[1-9][0-9]" \
  "$USER ALL=(root) NOPASSWD: $SMART /dev/da[0-9], $SMART /dev/da[1-9][0-9]" \
  "$USER ALL=(root) NOPASSWD: $SMART -d sat /dev/da[0-9], $SMART -d sat /dev/da[1-9][0-9]" \
  "$USER ALL=(root) NOPASSWD: /usr/local/sbin/dmidecode -t 17" \
  | sudo tee /usr/local/etc/sudoers.d/oryn >/dev/null
sudo chmod 440 /usr/local/etc/sudoers.d/oryn
sudo visudo -cf /usr/local/etc/sudoers.d/oryn   # checks the syntax
```

That is a read-only SMART query (`-j -n standby -i -A`, never waking a
sleeping drive) of an NVMe controller, a SATA disk (`ada`) or a USB/SAS disk
(`da`, plain or as SAT), and `dmidecode -t 17` (the memory table). The
device names use `[0-9]` rather than `*`: in sudoers, `*` in the arguments
also matches spaces, so `/dev/ada*` would allow any extra arguments after
the device. A disk the rule doesn't cover just shows `needs root`. Each
`sudo` run is a line in `/var/log/auth.log`, so Oryn reads these disks every
5 minutes, and stops asking for the rest of the run if `sudo` refuses.

## Uninstall

Remove it the same way it was installed:

| Installed with | Remove with |
|----------------|-------------|
| Arch package (`pacman -U` or `makepkg -si`) | `sudo pacman -R oryn` |
| `.deb` | `sudo apt remove oryn` |
| `.rpm` on Fedora / RHEL | `sudo dnf remove oryn` |
| `.rpm` on openSUSE | `sudo zypper remove oryn` |
| `.tar.gz` | `sudo rm /usr/local/bin/oryn /usr/local/share/man/man1/oryn.1` (and `/etc/systemd/system/oryn-gpu.service` if you added it) |
| from source | `sudo rm /usr/local/bin/oryn` |
| `cargo install` | `cargo uninstall oryn` |
| FreeBSD `.pkg` | `sudo pkg delete oryn` |
| FreeBSD `.tar.gz` | `sudo rm /usr/local/bin/oryn /usr/local/share/man/man1/oryn.1` (and `/usr/local/etc/rc.d/oryn_gpu` if you added it) |

If you turned on the GPU service, stop it first and put the GPUs back to
their defaults: `sudo oryn --gpu-reset`, then
`sudo systemctl disable --now oryn-gpu` (Linux) or
`sudo service oryn_gpu stop && sudo sysrc -x oryn_gpu_enable` (FreeBSD).

Packages don't touch your settings. To remove those too:

```sh
rm -r ~/.config/oryn
sudo rm -f /etc/oryn/gpu.json /usr/local/etc/oryn/gpu.json   # saved GPU settings
sudo rm -f /etc/sudoers.d/oryn-smartctl   # only if you added the smartctl rule below
sudo rm -f /usr/local/etc/sudoers.d/oryn  # FreeBSD, only if you added that rule
```

## After installing

**Load the SATA drive driver** if you have SATA disks, so their temperatures
show up without root:

```sh
sudo modprobe drivetemp
echo drivetemp | sudo tee /etc/modules-load.d/drivetemp.conf   # keep it after reboot
```

**Run with sudo for the extras.** Everything above works as a normal user.
A few readings need root: SMART drive temperatures, RAM part numbers (read
from each stick's own chip), CPU power draw and the hotspot on NVIDIA RTX 50
cards.

```sh
sudo oryn
```

Your theme and layout are the same with or without `sudo`. If Cargo
installed Oryn to `~/.cargo/bin`, use `sudo ~/.cargo/bin/oryn`, because sudo
doesn't search your own PATH.

**Or allow just Oryn's `smartctl` query without a password.** When it isn't
root, Oryn tries `sudo -n smartctl` on its own (it never asks for a
password), so with this rule SMART temperatures work from a normal `oryn`:

```sh
SMART="$(sudo sh -c 'command -v smartctl') -j -n standby -i -A"   # /usr/bin or /usr/sbin, depending on the distro
printf '%s\n' \
  "$USER ALL=(root) NOPASSWD: $SMART /dev/sd[a-z], $SMART /dev/sd[a-z][a-z]" \
  "$USER ALL=(root) NOPASSWD: $SMART -d sat /dev/sd[a-z], $SMART -d sat /dev/sd[a-z][a-z]" \
  "$USER ALL=(root) NOPASSWD: $SMART -d scsi /dev/sd[a-z], $SMART -d scsi /dev/sd[a-z][a-z]" \
  | sudo tee /etc/sudoers.d/oryn-smartctl >/dev/null
sudo chmod 440 /etc/sudoers.d/oryn-smartctl
sudo visudo -cf /etc/sudoers.d/oryn-smartctl   # checks the syntax
```

The rule allows only the read-only query Oryn runs (`smartctl -j -n standby
-i -A`, with the device type `smartctl --scan` reports, auto-detection, or
SAT) on `/dev/sdX` disks, not `smartctl` with any arguments: as root it can
also change drive settings. The device names use `[a-z]` rather than `*`,
because in sudoers `*` in the arguments also matches spaces and would allow
extra arguments. NVMe drives need no rule on Linux (the `nvme` driver
reports them). Each `sudo` run is a line in the auth log, so Oryn reads
these disks every 5 minutes, and stops asking for the rest of the run if
`sudo` refuses.

**Check what was found** at any time:

```sh
oryn --list       # every sensor with its value, then exit
oryn --gpu-info   # why NVIDIA hotspot / VRAM temperatures are or aren't available
                  # (FreeBSD: what the AMD driver reports)
oryn --report     # all of this and more in one text file, for a bug report
oryn --demo       # simulated sensors, to try the interface anywhere
oryn --mem-probe  # check which part of Oryn, if any, keeps memory (about a minute, no UI)
```

## Usage

```sh
oryn                       # start
oryn --theme dracula       # pick a color scheme (oryn --themes lists all 100)
oryn --panels sensors,cpu  # show only some panels (or all,-proc for all but one)
oryn --compact             # start in compact mode
oryn -i 500                # refresh every 500 ms (100–10000)
oryn --gpu-status          # what the GPUs allow to tune, and the saved settings
```

Press **v** to choose and arrange panels, **t** to pick a color scheme, **c**
for compact mode, **Tab** to switch to the process list and **q** to quit.
Settings are saved in `~/.config/oryn`. The rest of this page is the full
reference.

## Keys

| Key        | Action                      |
|------------|-----------------------------|
| ↑/↓, k/j   | select sensor for the chart |
| Tab        | move the keys between the sensor table, the process list and the specs panel (Shift+Tab goes back) |
| PgUp/PgDn  | scroll the panels when the window is too short for all of them |
| t          | color scheme picker (live preview; Enter keeps, Esc cancels) |
| T          | cycle to the next color scheme |
| u          | toggle °C / °F              |
| + / -      | refresh interval +100 ms / −100 ms (100 ms – 10 s) |
| s          | sort by name / hottest      |
| r          | reset min/max and history   |
| l, L       | log menu: **s** snapshot now, **r** record from … to … as CSV (see [Log](#log)) |
| o          | GPU tuning: power limit, clocks, fans (see [GPU tuning](#gpu-tuning)) |
| q, Esc     | quit                        |

The mouse works too: the wheel scrolls and a click selects, in both the sensor
table and the process list; elsewhere it scrolls the panels. A double click on
a line of the specs panel copies it (see [Copying specs](#copying-specs)). Hold Shift
to select text with the mouse.

Colors: green < warn ≤ yellow < crit ≤ red. Warn is 80% of the sensor's
reported critical temp (or 70 °C if it reports none); crit is the reported
critical temp (or 90 °C).

## Process list

Press **Tab** to put the keys on the process list (its border lights up). If
the sensor table is hidden, the process list has them anyway. An action bar on
the panel's bottom border shows what you can do, like in btop, with the
selected row and the total in the corner (`12/566`, or `3/8 of 566` while
filtering):

| Key             | Action |
|-----------------|--------|
| ↑/↓, PgUp/PgDn, Home/End, wheel | select and scroll |
| f or /          | filter by program, command line, user or PID as you type; Enter keeps the filter, Esc clears it |
| e               | start a command. It runs in the background, detached from Oryn, with no terminal output, and keeps running after you quit |
| t               | terminate the selected process (SIGTERM) after a y/n check |
| k               | kill it (SIGKILL) after a y/n check |
| n               | set its nice value (-20 to 19). Type the number or use ↑/↓, then Enter |
| p               | cycle sort: cpu, mem, pid, program, command, user, nice |
| click a column  | sort by Pid, Program, Command, Ni, User, Mem or Cpu%; click it again to reverse (▲ low→high / A→Z, ▼ high→low / Z→A) |
| Esc             | clear the filter (quits when there's none) |

CPU and memory start with the biggest, the other columns A→Z or low→high;
the sort column is underlined with its direction in the header and in the
title. The selection stays on the same process when the list re-sorts. The **Ni**
column shows each process's nice value. Results and errors (such as
*permission denied*) appear on the panel for a few seconds. Stopping other
users' processes and lowering nice below its current value need root, so run
`sudo oryn` for those. While the process list has the keys, **t** and **n**
act on processes, so use **T** to change the theme. Zombie processes (already
exited, waiting for their parent to collect them) aren't listed.

## Header

The top bar shows the temperature and power draw of the CPU, the GPU and the
RAM, the hottest sensor, a clock (local date and time, ticking every
second) and Oryn's version: `CPU 63.1°C 87 W   GPU 52.0°C 254 W   RAM 41.5°C 5.2 W · hottest …`.
Each badge is colored by its temperature (green, yellow, red). With several
graphics cards, the GPU badge shows the hottest card and their power added up;
with several memory sticks, the RAM badge shows the hottest one.
An integrated GPU gets its own **iGPU** badge, so on a laptop with both an
integrated and a discrete GPU the two aren't mixed.

On laptops, tablets and handhelds a **BAT** badge shows the battery: charge,
time left or charging, and the charge/discharge rate (`BAT 54% 2h 10m left
8.4 W`, `BAT 87% charging 1h 05m 25 W`, `BAT 100% full`). It's colored yellow
at 25 % and red at 10 %. Desktops don't get one; batteries of wireless mice,
keyboards and controllers are ignored.

**Power draw.** GPU watts come from the driver: `nvidia-smi` for NVIDIA,
`power1_input` / `power1_average` for AMD. CPU watts are worked out from the
CPU's own energy counter (Linux RAPL, `/sys/class/powercap/intel-rapl:*`, which
covers Intel and AMD Zen 2 and newer), so the first figure appears one refresh
after start. That counter is readable by root only on current kernels, so as
a normal user the CPU panel shows `power — (run with sudo)`; on boards using
the `zenpower` driver, CPU power is read from it instead, without root. RAM
watts come from the same counter's `dram` zone, which only some Intel CPUs
(mostly servers) provide and which also needs root; without it the RAM badge
shows just the temperature.

## Log

Press **l** (or **L**) for the log menu: **s** takes a snapshot now, **r**
records a stretch of time.

### Snapshot

**s** writes everything Oryn is showing to a text file in `/tmp`,
named after the date and time (`/tmp/oryn-20261017-164503.log`); the footer
says where it went. It has the header figures, every sensor with its current,
min, max and critical temperature (all of them, not only the rows that fit on
screen), and a section for each panel that is switched on: CPU with every
core, memory, disks, network, GPUs, the whole process list (as filtered) and
the system specs. Hidden panels are left out, since their figures aren't kept
up to date; in compact mode the log has the temperatures and GPUs only. The
file is readable only by you, also under `sudo`, because process command
lines can contain private details.

### Recording

**r** opens a form with fixed boxes, prefilled with now and an hour from now:

```
 Start [2026-12-18] [14:05]
 End   [2026-12-18] [15:05]
 Every [1s    ]
```

The date (`YYYY-MM-DD`) and time (`HH:MM`, 24 h) boxes keep their dashes and
colon: type digits over the ones shown, ←/→ move between digits, and a full
box moves on to the next. ↑/↓ scroll the part under the cursor (year, month
or day; hour or minute), carrying over like a calendar or clock (Dec 31 → Jan
1, 23:59 → 00:00). Tab and Shift+Tab change box (↑/↓ too, in **Every**),
Enter starts, Esc cancels.
A start that is already past means now. **Every** takes `1s`, `500ms`, `5m`
or `1h`.

Between start and end Oryn writes one CSV row per sample to
`/tmp/oryn-record-<start>.csv`: the time, CPU usage, average and fastest core
clock, CPU power, load, memory and swap, each GPU's usage, temperature and
power, each disk's read/write and each interface's down/up rate (bytes per
second), and every sensor's temperature in °C. It opens in any spreadsheet.
A full snapshot log is written when the first row is, for the details the CSV
leaves out. Figures for hidden panels (and in compact mode) are gathered
anyway while recording. Samples can't come faster than the refresh rate
(**+/-**).

The footer shows `● REC until 18:30` (or `◷ REC 08:00–10:00` while waiting for
the start). Oryn has to keep running: quitting ends the recording, keeping
what was written. **l** then **x** stops it early. Like the snapshot, the
file is readable only by you.

## Reporting a problem

```sh
oryn --report
```

writes one text file (`/tmp/oryn-report-<date>-<time>.txt`) with what is needed
to find the cause: Oryn's readings, the graphics cards and their drivers,
access to `/dev/dri`, the helper programs and the kernel's messages about
graphics and sensors. It starts with hints, such as a driver that isn't loaded
or a missing permission. Run it the way you normally start Oryn (without `sudo`
if you don't use it), read it, and attach it to an
[issue](https://github.com/rusty725/oryn/issues).

Running programs, network addresses and serial numbers are left out, and your
user, host and home directory names are replaced. Nothing is sent anywhere.

## GPU tuning

**o** opens the GPU tuning window, in the spirit of
[LACT](https://github.com/ilya-zlobintsev/LACT):

```
╭ GPU tuning: NVIDIA GeForce RTX 5080 ───────────────────────────────────╮
│ Power limit        300 W            250-396 W, default 360 W, now 300 W │
│ GPU clock offset   +150 MHz         -1000 to +1000 MHz, now +150        │
│ GPU clock cap      none             180-3180 MHz                        │
│ Memory offset      +0 MHz           -2000 to +6000 MHz, now +0          │
│ Fans               curve            2 fans, 30-100 %                    │
│   point 1          40 °C → 30 %                                         │
│   ...                                                                   │
╰─────────────────────────────────────────────────────────────────────────╯
```

↑/↓ pick a row, ←/→ change it (Shift: ten steps), **-**/**+** move a fan
curve point's temperature, **d** puts a row back to the driver's default,
**Enter** applies until the next reboot, **s** applies and keeps it for boot
(see "At boot" below), **R** resets everything, **n** switches GPU, Esc
closes. Every value is checked against the range the driver reports before it
is sent. Changing anything needs root (`sudo oryn`); without it the window
shows the values read-only.

| | NVIDIA (Linux, FreeBSD) | AMD (Linux) | AMD (FreeBSD) | Intel (Linux) |
|---|---|---|---|---|
| Power limit | yes (NVML) | yes (`power1_cap`) | – | yes (`power1_max`) |
| GPU clock | offset, and a clock cap | top clock (RDNA1–3) or offset (RDNA4) | lower top clock (RDNA1–3 cards) | – |
| Memory clock | offset | top clock | – | – |
| Fans | fixed speed or curve | the GPU's own 5-point curve (RDNA3+), else fixed speed or curve | – | – |

NVIDIA goes through NVML (`libnvidia-ml.so.1`, part of the driver). AMD
clocks need overdrive, which is off by default: boot with
`amdgpu.ppfeaturemask=0xffffffff`. Raising clocks can make the GPU unstable;
lowering the power limit or the clock cap is the safe direction.

**AMD on FreeBSD.** The driver has no power limit there, but a lower top GPU
clock saves power too: an RX 6800 XT under full load went from 272 W to 172 W
at 2000 instead of 2344 MHz, for 17 % fewer frames in one benchmark. The
window shows the power draw, so you can pick the clock that gives the watts
you want. Oryn only lowers the clock, never raises it. Overdrive must be on;
if it is off, the window and `oryn --gpu-status` show the line to add to
`/boot/loader.conf`. This is new and has had little testing on real cards:
**d**, then **Enter** goes back to the default clock, and so does a reboot.

**Fans.** A fan curve or fixed speed set by software needs something that
watches the temperature, so Oryn's window never runs one itself (if Oryn
stopped, the fans would stay where it left them). That is the job of the GPU
service below: the window saves the curve and tells the service. AMD RDNA3
and newer run the curve in the GPU itself, so there it is set directly. The
service goes to full speed 5 °C before the GPU's slowdown temperature and
gives the fans back to the driver when it stops or loses the temperature.

**At boot.** The driver forgets every setting at reboot. **s** saves them to
`/etc/oryn/gpu.json` (FreeBSD: `/usr/local/etc/oryn/gpu.json`); the GPU
service applies them at boot and runs fan curves. It is installed but off:

```sh
sudo systemctl enable --now oryn-gpu                       # Linux
sudo sysrc oryn_gpu_enable=YES && sudo service oryn_gpu start   # FreeBSD
```

The GPU panel shows the tuning in effect next to the clocks: `Core offset`,
`Mem offset` and `Cap` on NVIDIA (`Mem top` and `Core top` on AMD). NVIDIA
has no way to read a clock cap back, so `Cap` is what Oryn set, or the saved
value while the GPU service runs (`—` when unknown).

`oryn --gpu-status` lists what can be tuned and what is saved,
`sudo oryn --gpu-apply` applies the saved settings once (without fan
curves), and `sudo oryn --gpu-reset` puts everything back to the driver's
defaults.

## Compact mode

Press **c** for a compact view: every temperature (all sensors, plus GPU
hotspot and VRAM) in a dense list with no bars or graphs, grouped by category
and flowing into as many columns as the terminal is wide. CPU, memory, disk,
network and process polling stops while it's on. The mode is remembered;
`--compact` starts in it.

## Panels

Like btop, every panel can be shown or hidden:

| Key | Panel   | Shows |
|-----|---------|-------|
| 1   | sensors | temperature table |
| 2   | history | temperature chart for the selected sensor |
| 3   | cpu     | live clock speed (average and fastest core), power draw, total usage, history, every core, load, uptime |
| 4   | mem     | total / used / available / cached / free / swap |
| 5   | disks   | each filesystem's usage and read/write speed |
| 6   | net     | download/upload graph, speeds, totals (`n` = next interface) |
| 7   | proc    | processes: scroll, filter, start, terminate, kill, nice (see [Process list](#process-list)) |
| 8   | gpu     | GPU usage, VRAM, temperatures, power, fan, clocks, VRAM chips |
| 9   | specs   | OS, kernel, host, uptime, board/BIOS, CPU, GPU (with VBIOS version), monitors with current and maximum refresh rate ("DP-3 · LG ULTRAGEAR+ · 3840×2160 · 144 Hz (max 240 Hz) · 31.5″"), RAM sticks, RAM speed, as set and as the XMP/EXPO profile rates it ("DDR5 · 6000 MT/s · XMP 6400 MT/s"), drives (with firmware version), network adapters with model and driver ("Realtek RTL8126 5GbE Controller · r8169 driver"), desktop with its version ("KDE Plasma 6.2.4 · Wayland"), shell, terminal |

### Arranging panels

In the **v** menu (rows are listed in layout order):

| Key | Action |
|-----|--------|
| Space | show / hide the highlighted panel |
| Ctrl+Shift+↑ / Ctrl+Shift+↓ (or K / J) | move it up / down (Shift+↑ / ↓ alone works too in terminals that don't use it for scrolling) |
| ← / → (or h / l) | put it in the left / right column (wide terminals) |
| d | back to the default layout |

The default layout balances itself so no column is left half empty; once
you rearrange, your order is followed exactly (the last panel in each column
still stretches to the bottom, and memory + disks next to each other share a
row). Order and columns are saved with the panel choices.

Press **1–9** to toggle a panel, or **v** for a checklist of all of them
(Space toggles, `a` turns all on). The choice is saved to
`~/.config/oryn/panels`; `--panels sensors,cpu,net` (or `all`) overrides it
for one run. Hidden panels aren't polled, so hiding the process list also
saves CPU. On terminals 150+ columns wide, temperatures go on the left and
system panels on the right; narrower terminals stack them.

The CPU panel's title shows the clock speed the cores actually run at,
refreshed every tick: the average over all cores and the fastest one
(`4.21 GHz avg · 5.62 fastest`; a single number when they're about equal).
On Linux it comes from the kernel's measured average (`cpuinfo_avg_freq`,
Linux 6.14+), else from `/proc/cpuinfo` (measured the same way on x86), and
only as a last resort from `scaling_cur_freq`, which on newer kernels is just
the speed the driver asked for. On FreeBSD it is `dev.cpu.N.freq`, which the
kernel measures over a 1 ms spin on that core when read: a deeply idle core
can read low (an idle Intel P-core may show ~400 MHz) until it has work. The
CPU's top clock is on the specs panel's CPU line ("up to …"); with Intel HWP
it comes from the CPU itself (CPUID), as FreeBSD lists only the base clock.

### Copying specs

Double-click a line of the specs panel to copy it (a single click selects it), as `CPU: Intel(R) Core(TM) Ultra 7
270K Plus · 24 cores …`. From the keyboard, press **Tab** until the specs
panel's border lights up, pick a line with **↑/↓** and press **Enter** or **y**;
**Y** copies every line. The footer says it was copied and how. Oryn uses a
clipboard tool when one is installed for the desktop (`wl-copy` on Wayland,
`xclip` or `xsel` on X11, `pbcopy` on macOS), else it hands the text to the
terminal (OSC 52), which kitty, foot, WezTerm, Alacritty, Konsole, iTerm2 and
Windows Terminal put on the clipboard, also over SSH. Terminals built on VTE
(GNOME Terminal, xfce4-terminal, Tilix, Terminator) ignore OSC 52 without a
word, so there install `xclip` (X11) or `wl-clipboard` (Wayland) on the machine
Oryn runs on. Over SSH from such a terminal, use `ssh -X` with `xclip` on the
remote side and run Oryn as your own user (`su`/`sudo` drop `DISPLAY`). In
tmux OSC 52 needs `set -g set-clipboard on`.

The specs panel's **Desktop** line names your desktop environment or
compositor with its version, e.g. `KDE Plasma 6.2.4 · Wayland` or
`GNOME 47.1 · X11`. It recognises KDE Plasma, GNOME, Cinnamon, MATE, Xfce,
LXQt, LXDE, Budgie, COSMIC, Pantheon, Deepin, Enlightenment, Hyprland, Sway,
niri, river, labwc, Wayfire, i3, bspwm, awesome and Openbox; the version is
what the desktop's own program prints for `--version` (COSMIC, Pantheon,
Deepin, Enlightenment and LXDE show without one). Under `sudo` or over SSH,
where the desktop variables aren't set, it's found from the desktop's
running process instead.

When the window is too short for every panel that's switched on (a laptop
screen, say), Oryn doesn't squeeze them all until none is readable: it shows
as many whole panels as fit and lets you scroll through the rest, a panel at
a time, with **PgUp**/**PgDn** or the mouse wheel. The bottom bar says what's
above and below (`↑ sensors · ↓ net, specs, history, proc (PgUp/PgDn, wheel)`).
While the process list has the keys and is on screen, PgUp/PgDn page through
it instead, so use the wheel (or **Tab** back) to scroll the panels.

## Categories

Each row is tagged and the list is grouped in this order:
`CPU` `GPU` `RAM` `NVME` `SSD` `HDD` `USB` `NET` `WIFI` `AUDIO` `MB`
(motherboard sensor chip) `CHIP` (chipset/bridges) `ACPI` `BAT`.
SATA drives are split into `SSD` and `HDD` by the kernel's rotational flag (or
SMART's rotation rate); PCI devices are tagged by their PCI class.

## Color schemes

99 schemes plus `Terminal` (your terminal's own palette, the default), listed
alphabetically in the picker (`t`; PgUp/PgDn jump by 10, Home/End):

Alucard, Andromeda, Aura Dark, Ayu Dark, Ayu Light, Ayu Mirage, Base16
Eighties, Bluloco Dark, Bluloco Light, Catppuccin Frappé, Catppuccin Latte,
Catppuccin Macchiato, Catppuccin Mocha, Cobalt2, Darcula, Dawnfox, Dayfox,
Doom One, Dracula, Duskfox, Edge Dark, Edge Light, Embark, Everblush,
Everforest, Everforest Light, Flexoki Dark, Flexoki Light, GitHub Dark, GitHub
Dark Dimmed, GitHub Dark High Contrast, GitHub Light, Gruvbox Dark, Gruvbox
Dark Hard, Gruvbox Light, Gruvbox Material, Gruvbox Material Light, Horizon,
Iceberg, Jellybeans, Kanagawa, Kanagawa Dragon, Kanagawa Lotus, Material
Darker, Material Lighter, Material Ocean, Material Palenight, Modus Operandi,
Modus Vivendi, Molokai, Monokai, Monokai Pro, Monokai Pro Machine, Monokai Pro
Octagon, Monokai Pro Ristretto, Monokai Pro Spectrum, Moonfly, Night Owl,
Night Owl Light, Nightfly, Nightfox, Nord, Nordfox, Oceanic Next, One Dark,
One Light, Panda, PaperColor Dark, PaperColor Light, Poimandres, Rosé Pine,
Rosé Pine Dawn, Rosé Pine Moon, Selenized Black, Selenized Dark, Selenized
Light, Shades of Purple, Snazzy, Solarized Dark, Solarized Light, Sonokai,
Spacegray, Synthwave '84, Tango Dark, Tango Light, Tokyo Night, Tokyo Night
Day, Tokyo Night Moon, Tokyo Night Storm, Tomorrow, Tomorrow Night, Tomorrow
Night Blue, Tomorrow Night Bright, Ubuntu, VS Code Dark+, VS Code Light+,
Xcode Dark, Xcode Light, Zenburn.

Colors follow each scheme's published palette. One exception: the colors
that carry meaning here (ok / warm / critical, accent) are nudged darker or
lighter, keeping their hue, when a scheme's own value would be too faint on
its background — e.g. the pale yellows of some light themes.

The last choice is saved to `~/.config/oryn/theme` and used next time;
`--theme <name>` overrides it for one run (names are forgiving:
`tokyo-night`, `TokyoNight`, `rose-pine` all work). The schemes use 24-bit
color, which every modern terminal supports; on one that doesn't, use
`Terminal`.

## Device names

On Linux each row shows the hardware it belongs to:

| Hardware          | Example                    | Source                               |
|-------------------|----------------------------|--------------------------------------|
| CPU               | AMD Ryzen 9 7950X          | `/proc/cpuinfo`                      |
| NVMe / SATA drive | Samsung SSD 990 PRO 2TB    | the drive's `model`                  |
| GPU, Wi-Fi, …     | AMD Radeon RX 7900 XT/…    | PCI IDs looked up in `pci.ids`       |
| RAM stick         | Kingston KF560C36BBE-32    | the DIMM's SPD EEPROM (maker + part) |
| Motherboard chip  | Motherboard (nct6798)      | chip name                            |

RAM part numbers need the DIMM's SPD EEPROM to be readable, which on most
systems means running as root (`sudo oryn`). Without it, sticks show as
`RAM DIMM @0x50`, `@0x51`, … (their bus address). Memory soldered to the
board (most laptops) has no SPD chip; the specs panel then lists the modules
the BIOS reports (SMBIOS type 17), which also needs root. GPU names need
`pci.ids` (package `hwdata` or `pciutils`).

The specs panel's **Speed** line shows the speed the BIOS set and the
sticks' top XMP/EXPO rating ("DDR5 · 6000 MT/s · XMP 6400 MT/s"; the
speed needs root). `oryn --ram-info` shows each step behind the RAM names
and speed, and where it stops.

## GPU temperatures

- **AMD** (`amdgpu`: edge, junction/hotspot, memory), **Intel** (`xe`) and
  **NVIDIA with the open `nouveau` driver** are read from Linux sysfs.
  Ryzen 2000/3000 APUs (Raven Ridge, Picasso, Dali) have one temperature
  sensor for the whole chip, so their GPU row always follows the CPU's; it
  is labelled `amdgpu (shared with CPU)`.
- **NVIDIA with NVIDIA's own driver** doesn't publish temperatures there, so
  Oryn starts one `nvidia-smi` process (installed with the driver) that
  streams a reading per refresh interval. No root needed; works on Windows too.
  It shows the core temperature, plus memory on data-center cards with HBM;
  GeForce cards don't expose hotspot or memory temperature through
  `nvidia-smi`. Crit is the card's own slowdown temperature.

In the sensors list, **Crit** is the limit the sensor or device reports (an
NVMe drive's threshold applies to all its sensors; SATA disks use 60 °C for
HDDs and 70 °C for SSDs). A `~` in front (`~90.0°C`) means the sensor reports
none, as with AMD's `amdtemp`/`k10temp` CPU sensors: Oryn then uses 90 °C for
the colours and the "vs crit" bar.

### VRAM and hotspot temperature

The GPU panel shows VRAM (memory) and hotspot temperatures wherever they
can be read:

- **AMD**: always, from `amdgpu`'s `mem` and `junction` channels.
- **NVIDIA data-center cards with HBM**: from `nvidia-smi`.
- **NVIDIA GeForce**: through **NvAPI** (`libnvidia-api.so.1`, installed with
  NVIDIA's driver), using the same undocumented, read-only calls as
  [LACT](https://github.com/ilya-zlobintsev/LACT): the thermal channels for
  hotspot/VRAM, the RTX 50 hotspot register, and the per-chip GDDR6X/GDDR7
  memory registers (the panel shows the hottest chip). Ported from LACT's
  MIT-licensed code. **RTX 50 hotspot needs root**: NVIDIA's driver lets
  normal users read the memory-temperature registers but not the on-die
  sensor block, so run `sudo ./target/release/oryn` for hotspot (VRAM works
  either way). On RTX 50 the whole sensor window is scanned and the hottest
  tagged reading shown (method from
  [nvidia-gpu-sensors](https://github.com/philipl/nvidia-gpu-sensors), MIT),
  since which slots are populated differs between models. Turn NvAPI off
  with `--no-nvapi`. The [gddr7-temp](https://github.com/sunnyyangyangyang/gddr7-temp)
  kernel module is also picked up if you use it.

Run `oryn --gpu-info` to see, for your exact card, what can be read,
whether gddr7-temp supports it, and what's missing.

## Hard drive (HDD/SSD) temperatures

Disks are read from two places, without duplicates:

1. **`drivetemp` kernel driver** (Linux, SATA): fast, read every refresh, no
   root needed. Enable it with `sudo modprobe drivetemp` (and add `drivetemp`
   to `/etc/modules-load.d/drivetemp.conf` to keep it after reboot). Rows look
   like `drivetemp (sda)`. The driver itself avoids spinning up a sleeping
   drive, but on some drives a temperature read still resets the drive's own
   spin-down timer, so a disk that is meant to spin down may stay awake
   while Oryn runs. If that matters, unload `drivetemp`: those disks then go
   through SMART, which checks for standby first (`-n standby`).
2. **SMART via `smartctl`** (package `smartmontools`) for every other disk,
   on Linux, Windows and macOS. Polled every 30 s in the background with
   `-n standby`, so **sleeping disks are never spun up**: they show `standby`
   with their last known temperature. SMART needs root/admin
   (`sudo oryn`, or the sudoers rule under [After installing](#after-installing),
   which reads those disks every 5 minutes); otherwise rows show `needs root`.
   Each `smartctl` run is stopped after 10 s, and a disk that never reports
   a temperature (virtual disks, RAID volumes) is retried every 10 minutes.

NVMe drives come from the kernel's `nvme` driver on Linux. If a SATA disk shows
`modprobe drivetemp`, neither source is available yet; either fix above works.
Warn/crit for disks: the drive's own limit if it reports one, otherwise 60 °C
for hard drives and 70 °C for SSDs.

## CPU temperatures in the CPU panel

- **Intel** (`coretemp`): every core shows its own temperature next to its
  usage, plus Package and the hottest core.
- **AMD** (`k10temp`): Linux exposes Tctl and one temperature per CCD
  (chiplet), not per core. Like btop, each core shows its CCD's temperature;
  the Temps line says which cores each CCD covers (`CCD1 52°C (C0–7, C16–23)`).
  Cores are matched to their CCD by shared L3 cache.

Core temperatures use the same colors as the sensor table (green, yellow
from 80 % of the sensor's limit, red at the limit) and follow `u` for °C/°F.

## VRAM chips

On NVIDIA GDDR6X/GDDR7 cards the GPU panel lists every memory chip, labelled
like LACT (`A0 56°C  A1 56°C  B0 62°C …`; ` F`/` B` front/back on clamshell
boards), hottest in bold. VRAM in the stats line is the hottest chip.

## CPU temperature

The header always shows the CPU temperature: the package / Tdie / Tctl sensor
when present, otherwise the hottest CPU sensor. CPU rows are tagged `CPU` and
listed first. Recognized CPU sources: `coretemp` (Intel), `k10temp` / `zenpower`
(AMD), and the `x86_pkg_temp` / `cpu*` thermal zones.

## Platform notes

- **Linux**: reads `/sys/class/hwmon` and `/sys/class/thermal` directly. Each
  sensor is keyed by its chip and the device it belongs to, so identical chips (e.g. two `spd5118`
  DDR5 DIMM sensors) each get their own row, labelled with their bus address.
  If something is missing, `oryn --list` shows exactly what was found, and
  `sudo modprobe coretemp` / `k10temp` / `spd5118` loads the usual drivers.
  Sensors that appear while Oryn runs (a drive plugged in, a driver loaded)
  show up within 5 seconds; one that goes away says `disconnected` instead of
  keeping its last temperature. Values sensors use to mean "no reading"
  (e.g. -128 °C or 255 °C from unconnected motherboard inputs) are shown as n/a.

- **macOS, Windows**: the code has paths for both (sensors through sysinfo,
  disks through `smartctl`), but they haven't been built or tested yet.

## Credits

- **[btop](https://github.com/aristocratos/btop)** by Aristocratos: the look
  and feel of Oryn's system panels (CPU, memory, disks, network, processes),
  the superscript toggle keys in panel titles and the process list's action
  bar are modelled on btop. Oryn is a separate program written from scratch in
  Rust and contains no btop code.
- **[LACT](https://github.com/ilya-zlobintsev/LACT)** by Ilya Zlobintsev: the
  NvAPI method for NVIDIA hotspot, memory and per-chip VRAM temperatures (MIT),
  and the idea for GPU tuning (Oryn's is written from NVIDIA's `nvml.h` and
  the kernel's amdgpu documentation).
- **[nvidia-gpu-sensors](https://github.com/philipl/nvidia-gpu-sensors)** by
  Philip Langdale: the RTX 50 hotspot register scan (MIT).
- The color schemes are by their respective authors (Dracula, Nord, Catppuccin,
  Tokyo Night, Gruvbox, Solarized and the rest); Oryn uses their published
  palettes.
- Built with [ratatui](https://ratatui.rs), [crossterm](https://github.com/crossterm-rs/crossterm)
  and [sysinfo](https://github.com/GuillaumeGomez/sysinfo).

## License

MIT, see [LICENSE](LICENSE). Code adapted from LACT and nvidia-gpu-sensors
keeps its original MIT notices in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

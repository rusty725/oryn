//! AMD GPUs on FreeBSD, through the graphics driver itself.
//!
//! FreeBSD's drm-kmod builds the same `amdgpu` driver as Linux, but the sysfs
//! and hwmon files the Linux side of Oryn reads don't exist there. The
//! driver also answers `AMDGPU_INFO` queries on its render node
//! (`/dev/dri/renderD128`…), which is what Mesa and radeontop use: GPU (edge)
//! temperature, load, power, clocks and VRAM. Junction and memory temperature
//! and the fan aren't part of that interface.
//!
//! Those queries only read. The clock cap ([`AmdTune`]) goes through sysctls:
//! FreeBSD's LinuxKPI offers the driver's sysfs device files as
//! `sys.device.drmn<unit>.*` (but not hwmon, so no power limit and no fans).

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

use crate::devnames::pci_gpu_name;
use crate::freebsd::{sysctl_int, sysctl_str};
use crate::gpuctl::{self, Backend, Caps, Tune};
use crate::gpustats::GpuView;
use crate::sensors::{Reading, SHARED_LABEL, Source, shares_cpu_sensor};

/// struct drm_version from <drm.h>.
#[repr(C)]
struct DrmVersion {
    major: libc::c_int,
    minor: libc::c_int,
    patch: libc::c_int,
    name_len: libc::size_t,
    name: *mut libc::c_char,
    date_len: libc::size_t,
    date: *mut libc::c_char,
    desc_len: libc::size_t,
    desc: *mut libc::c_char,
}

/// struct drm_amdgpu_info from <amdgpu_drm.h>; `arg` is its union, whose
/// first field is the sensor for AMDGPU_INFO_SENSOR.
#[repr(C)]
struct AmdgpuInfo {
    return_pointer: u64,
    return_size: u32,
    query: u32,
    arg: [u32; 4],
}

/// DRM_IOCTL_VERSION = _IOWR('d', 0x00, struct drm_version).
const DRM_IOCTL_VERSION: libc::c_ulong = ioc(0xC000_0000, 0x00, size_of::<DrmVersion>());
/// DRM_IOCTL_AMDGPU_INFO = _IOW('d', DRM_COMMAND_BASE + DRM_AMDGPU_INFO, struct drm_amdgpu_info).
const DRM_IOCTL_AMDGPU_INFO: libc::c_ulong = ioc(0x8000_0000, 0x40 + 0x05, size_of::<AmdgpuInfo>());

const fn ioc(dir: libc::c_ulong, num: u8, size: usize) -> libc::c_ulong {
    dir | (((size & 0x1fff) as libc::c_ulong) << 16) | ((b'd' as libc::c_ulong) << 8) | num as libc::c_ulong
}

const INFO_DEV_INFO: u32 = 0x16;
const INFO_MEMORY: u32 = 0x19;
const INFO_SENSOR: u32 = 0x1D;

/// AMDGPU_INFO_SENSOR_*, with the unit each one comes in.
const SENSOR_SCLK: u32 = 0x1; // MHz
const SENSOR_MCLK: u32 = 0x2; // MHz
const SENSOR_TEMP: u32 = 0x3; // millidegrees C
const SENSOR_LOAD: u32 = 0x4; // percent
const SENSOR_AVG_POWER: u32 = 0x5; // watts
const SENSOR_INPUT_POWER: u32 = 0xc; // watts; newer cards have only this one

/// Render nodes are numbered from 128.
const RENDER_NODES: std::ops::Range<u32> = 128..144;

/// libdrm's table of marketing names, by PCI device and revision.
const AMDGPU_IDS: &str = "/usr/local/share/libdrm/amdgpu.ids";
const PCI_IDS: [&str; 2] = ["/usr/local/share/hwdata/pci.ids", "/usr/share/misc/pci_vendors"];

/// One AMD GPU's render node, kept open.
pub struct Card {
    node: String,
    name: String,
    /// Its temperature is the CPU's ([`shares_cpu_sensor`]).
    shared_temp: bool,
    dev: File,
}

/// The name of the DRM driver behind an open node.
fn driver_name(dev: &File) -> io::Result<String> {
    let mut name = [0u8; 32];
    let mut v = DrmVersion {
        major: 0,
        minor: 0,
        patch: 0,
        name_len: name.len(),
        name: name.as_mut_ptr().cast(),
        date_len: 0,
        date: std::ptr::null_mut(),
        desc_len: 0,
        desc: std::ptr::null_mut(),
    };
    // SAFETY: a drm_version whose name buffer and length are valid; the other
    // buffers have length 0, so the kernel doesn't touch them.
    if unsafe { libc::ioctl(dev.as_raw_fd(), DRM_IOCTL_VERSION, &mut v) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let len = v.name_len.min(name.len());
    Ok(String::from_utf8_lossy(&name[..len]).trim_end_matches('\0').to_string())
}

impl Card {
    /// An `AMDGPU_INFO` query answered into `N` 32-bit words. The kernel
    /// writes at most that much, and less if its answer is shorter.
    fn info<const N: usize>(&self, query: u32, arg: u32) -> io::Result<[u32; N]> {
        // The kernel copies bytes, so u32s are fine for its u64 fields too.
        let mut out = [0u32; N];
        let mut req = AmdgpuInfo {
            return_pointer: out.as_mut_ptr() as u64,
            return_size: size_of_val(&out) as u32,
            query,
            arg: [arg, 0, 0, 0],
        };
        // SAFETY: a drm_amdgpu_info pointing at a buffer of the size it says,
        // on a node whose driver is amdgpu (checked in `open`).
        if unsafe { libc::ioctl(self.dev.as_raw_fd(), DRM_IOCTL_AMDGPU_INFO, &mut req) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(out)
    }

    fn sensor(&self, sensor: u32) -> io::Result<u32> {
        self.info::<1>(INFO_SENSOR, sensor).map(|v| v[0])
    }

    fn temp(&self) -> io::Result<Option<f32>> {
        self.sensor(SENSOR_TEMP).map(celsius)
    }

    fn power(&self) -> io::Result<u32> {
        self.sensor(SENSOR_AVG_POWER).or_else(|_| self.sensor(SENSOR_INPUT_POWER))
    }

    /// (used, total) VRAM in bytes.
    fn vram(&self) -> io::Result<(f64, f64)> {
        self.info::<24>(INFO_MEMORY, 0).map(|m| vram_of(&m))
    }

    /// None for another driver's node: the query numbers belong to amdgpu.
    fn open(node: &str) -> io::Result<Option<Card>> {
        let dev = File::options().read(true).write(true).open(node)?;
        if driver_name(&dev)? != "amdgpu" {
            return Ok(None);
        }
        let mut card = Card { node: node.to_string(), name: "AMD GPU".into(), shared_temp: false, dev };
        // struct drm_amdgpu_info_device: device_id, chip_rev, external_rev, pci_rev.
        if let Ok([device, _, _, rev]) = card.info::<4>(INFO_DEV_INFO, 0) {
            card.name = name_of(device, rev);
            card.shared_temp = shares_cpu_sensor(device);
        }
        Ok(Some(card))
    }

    pub fn key(&self) -> String {
        format!("amd:{}", self.node.rsplit('/').next().unwrap_or(&self.node))
    }

    pub fn read(&self) -> GpuView {
        let sensor = |s: u32| self.sensor(s).ok().map(|v| v as f32);
        let vram = self.vram().ok().filter(|(_, total)| *total > 0.0);
        GpuView {
            name: self.name.clone(),
            util: sensor(SENSOR_LOAD).map(|u| u.min(100.0)),
            vram_used: vram.map(|v| v.0),
            vram_total: vram.map(|v| v.1),
            temp: self.temp().ok().flatten(),
            power_w: self.power().ok().map(|w| w as f32),
            core_mhz: sensor(SENSOR_SCLK),
            mem_mhz: sensor(SENSOR_MCLK),
            ..Default::default()
        }
    }
}

/// Millidegrees to °C; the kernel's value is a signed int. None if absurd.
fn celsius(milli: u32) -> Option<f32> {
    let t = milli as i32 as f32 / 1000.0;
    (t > -40.0 && t < 150.0).then_some(t)
}

/// struct drm_amdgpu_memory_info starts with VRAM's heap: total_heap_size,
/// usable_heap_size, heap_usage, max_allocation (u64 each).
fn vram_of(m: &[u32; 24]) -> (f64, f64) {
    let u64_at = |i: usize| (m[2 * i] as u64 | (m[2 * i + 1] as u64) << 32) as f64;
    (u64_at(2), u64_at(0))
}

fn name_of(device: u32, rev: u32) -> String {
    let (Ok(device), Ok(rev)) = (u16::try_from(device), u8::try_from(rev)) else { return "AMD GPU".into() };
    std::fs::read_to_string(AMDGPU_IDS)
        .ok()
        .and_then(|t| parse_amdgpu_ids(&t, device, rev))
        .or_else(|| {
            PCI_IDS
                .iter()
                .filter_map(|p| std::fs::read(p).ok())
                .find_map(|b| pci_gpu_name(&String::from_utf8_lossy(&b), 0x1002, device))
        })
        .unwrap_or_else(|| format!("AMD GPU {device:04x}"))
}

/// The name in "73BF,\tC1,\tAMD Radeon RX 6800 XT".
fn parse_amdgpu_ids(text: &str, device: u16, rev: u8) -> Option<String> {
    text.lines().find_map(|l| {
        let mut f = l.splitn(3, ',').map(str::trim);
        let d = u16::from_str_radix(f.next()?, 16).ok()?;
        let r = u8::from_str_radix(f.next()?, 16).ok()?;
        let name = f.next()?;
        ((d, r) == (device, rev) && !name.is_empty()).then(|| name.to_string())
    })
}

/// Every AMD GPU whose driver is loaded, and whether a node refused access.
pub fn find() -> (Vec<Card>, bool) {
    let (mut cards, mut denied) = (Vec::new(), false);
    for n in RENDER_NODES {
        match Card::open(&format!("/dev/dri/renderD{n}")) {
            Ok(Some(c)) => cards.push(c),
            Ok(None) => {}
            Err(e) => denied |= e.kind() == io::ErrorKind::PermissionDenied,
        }
    }
    (cards, denied)
}

/// Why a machine with an AMD display controller shows no AMD GPU.
fn missing_note(denied: bool) -> &'static str {
    if denied { "no access to /dev/dri" } else { "kldload amdgpu" }
}

/// The AMD GPUs' temperatures as rows of the sensor list.
pub struct AmdSource {
    cards: Vec<Card>,
    /// Shown as a row when there is an AMD GPU but none can be read.
    note: Option<&'static str>,
}

impl AmdSource {
    /// None without an AMD GPU. One that can't be read gets a row saying why,
    /// unless the machine has another vendor's GPU too (then it is most
    /// likely an unused integrated one).
    pub fn new() -> Option<Self> {
        let (cards, denied) = find();
        let vendors = crate::freebsd::display_vendors();
        let only_amd = !vendors.is_empty() && vendors.iter().all(|v| *v == 0x1002);
        let note = (cards.is_empty() && only_amd).then(|| missing_note(denied));
        (!cards.is_empty() || note.is_some()).then_some(AmdSource { cards, note })
    }
}

impl Source for AmdSource {
    fn read(&mut self) -> Vec<Reading> {
        let row = |id: String, label: &str, device: String, temp: Option<f32>, note: Option<String>| Reading {
            id,
            label: label.into(),
            device,
            temp,
            critical: None,
            cpu: false,
            kind: "GPU",
            note,
        };
        if let Some(n) = self.note {
            return vec![row("amdgpu:none".into(), "amdgpu edge", "AMD GPU".into(), None, Some(n.into()))];
        }
        self.cards
            .iter()
            .enumerate()
            .map(|(i, c)| {
                // Two cards of the same model get their index appended.
                let same = self.cards.iter().filter(|x| x.name == c.name).count() > 1;
                let device = if same { format!("{} #{i}", c.name) } else { c.name.clone() };
                row(c.key(), if c.shared_temp { SHARED_LABEL } else { "amdgpu edge" }, device, c.temp().ok().flatten(), None)
            })
            .collect()
    }

    fn name(&self) -> &'static str {
        "amdgpu"
    }
}

/// `oryn --gpu-info`: what each AMD GPU's driver answers.
pub fn report() -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let (cards, denied) = find();
    if cards.is_empty() {
        if crate::freebsd::display_vendors().contains(&0x1002) {
            let _ = writeln!(out, "AMD GPU found, but it can't be read: {}", missing_note(denied));
        } else {
            let _ = writeln!(out, "No AMD GPU found.");
        }
        return out;
    }
    for c in &cards {
        let _ = writeln!(out, "{} ({}):", c.name, c.node);
        let sensors = [
            ("temperature (m°C)", SENSOR_TEMP),
            ("load (%)", SENSOR_LOAD),
            ("average power (W)", SENSOR_AVG_POWER),
            ("input power (W)", SENSOR_INPUT_POWER),
            ("core clock (MHz)", SENSOR_SCLK),
            ("memory clock (MHz)", SENSOR_MCLK),
        ];
        for (what, s) in sensors {
            let _ = match c.sensor(s) {
                Ok(v) => writeln!(out, "  {what:<20} {v}"),
                Err(e) => writeln!(out, "  {what:<20} not available: {e}"),
            };
        }
        let _ = match c.vram() {
            Ok((used, total)) => writeln!(out, "  {:<20} {:.0} / {:.0} MiB", "VRAM", used / 1048576.0, total / 1048576.0),
            Err(e) => writeln!(out, "  {:<20} not available: {e}", "VRAM"),
        };
    }
    out
}

// ------------------------------------------------------------- clock cap --

/// Overdrive bit of the driver's `ppfeaturemask` (PP_OVERDRIVE_MASK).
const OVERDRIVE: u32 = 0x4000;

/// (lowest, top) GPU clock in MHz from `pp_od_clk_voltage`:
/// "OD_SCLK:\n0: 500Mhz\n1: 2344Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1000MHz".
/// None without an OD_MCLK part: that is an APU, which only keeps a clock
/// while its performance level stays manual.
fn parse_sclk(text: &str) -> Option<(u32, u32)> {
    let (mut sclk, mut mclk) = (false, false);
    let (mut lo, mut hi) = (None, None);
    for l in text.lines().map(str::trim) {
        if l.starts_with("OD_") {
            sclk = l == "OD_SCLK:";
            mclk |= l == "OD_MCLK:";
        } else if sclk && let Some((k, v)) = l.split_once(':') {
            let v = gpuctl::mhz(v).and_then(|v| u32::try_from(v).ok());
            match k {
                "0" => lo = v,
                "1" => hi = v,
                _ => return None,
            }
        }
    }
    let (lo, hi) = (lo?, hi?);
    (mclk && lo > 0 && hi > lo).then_some((lo, hi))
}

/// "pci:0000:04:00.0" (hw.dri.N.busid) as ("0000:04:00.0", "pci0:4:0:0"), the
/// second as newbus writes it in %location's dbsf.
fn parse_busid(s: &str) -> Option<(String, String)> {
    let pci = s.trim().strip_prefix("pci:")?;
    let (rest, func) = pci.rsplit_once('.')?;
    let mut n = rest.split(':').map(|x| u32::from_str_radix(x, 16).ok());
    let (dom, bus, slot) = (n.next()??, n.next()??, n.next()??);
    let func: u32 = func.parse().ok()?;
    n.next().is_none().then(|| (pci.to_string(), format!("pci{dom}:{bus}:{slot}:{func}")))
}

/// The driver's sysctl node ("sys.device.drmn1") for a newbus location.
fn sysctl_node(dbsf: &str) -> Option<String> {
    let want = format!("dbsf={dbsf}");
    (0..16).find_map(|u| {
        let parent = sysctl_str(&format!("dev.drmn.{u}.%parent"))?;
        let unit = parent.trim().strip_prefix("vgapci")?.to_string();
        let loc = sysctl_str(&format!("dev.vgapci.{unit}.%location"))?;
        loc.split_whitespace().any(|w| w == want).then(|| format!("sys.device.drmn{u}"))
    })
}

fn sysctl_write(name: &str, val: &str) -> Result<(), String> {
    let c = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: a NUL-terminated name and a buffer of the length given; no old
    // value is asked for.
    if unsafe { libc::sysctlbyname(c.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), val.as_ptr().cast(), val.len()) } == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    let f = name.rsplit('.').next().unwrap_or(name);
    Err(match e.kind() {
        io::ErrorKind::PermissionDenied => format!("{f}: permission denied (run oryn with sudo)"),
        _ => format!("{f} <- {val:?}: {e}"),
    })
}

/// An AMD GPU whose top clock can be lowered. The driver can't be asked for
/// its default once a cap is set, so the default is kept in /var/run, which
/// is emptied at boot, when the driver forgets the cap as well.
pub struct AmdTune {
    card: Card,
    pci: String,
    node: String,
    default_file: std::path::PathBuf,
}

impl AmdTune {
    fn new(card: Card) -> Option<Self> {
        let n: u32 = card.node.strip_prefix("/dev/dri/renderD")?.parse().ok()?;
        let (pci, dbsf) = parse_busid(&sysctl_str(&format!("hw.dri.{}.busid", n.checked_sub(RENDER_NODES.start)?))?)?;
        let node = sysctl_node(&dbsf)?;
        let default_file = format!("/var/run/oryn-amdgpu-{pci}").into();
        Some(AmdTune { card, pci, node, default_file })
    }

    /// The tunable AMD GPUs, and a note when one can't be opened.
    pub fn all() -> (Vec<AmdTune>, Option<String>) {
        let (cards, denied) = find();
        let note = (cards.is_empty() && denied && crate::freebsd::display_vendors().contains(&0x1002))
            .then(|| "AMD GPU: no access to /dev/dri (run oryn with sudo)".to_string());
        (cards.into_iter().filter_map(AmdTune::new).collect(), note)
    }

    fn sclk(&self) -> Option<(u32, u32)> {
        parse_sclk(&sysctl_str(&format!("{}.pp_od_clk_voltage", self.node))?)
    }

    fn saved_default(&self) -> Option<u32> {
        std::fs::read_to_string(&self.default_file).ok()?.trim().parse().ok()
    }

    fn save_default(&self, mhz: u32) -> Result<(), String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&self.default_file);
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.default_file)
            .and_then(|mut f| writeln!(f, "{mhz}"))
            .map_err(|e| format!("{}: {e}", self.default_file.display()))
    }

    /// Why there is no clock to set.
    fn note(&self) -> String {
        match sysctl_int("hw.amdgpu.ppfeaturemask").map(|m| m as u32) {
            Some(m) if m & OVERDRIVE == 0 => overdrive_note(m),
            _ => "GPU clock: the driver offers no top clock for this GPU".into(),
        }
    }

    /// Edit the clock table and send it. The driver wants the performance
    /// level manual meanwhile; the old one is put back in any case.
    fn od_write(&self, cmds: &[String]) -> Result<(), String> {
        let lvl = format!("{}.power_dpm_force_performance_level", self.node);
        let old = sysctl_str(&lvl).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or("can't read the performance level")?;
        if old != "manual" {
            sysctl_write(&lvl, "manual")?;
        }
        let od = format!("{}.pp_od_clk_voltage", self.node);
        let res = cmds.iter().map(String::as_str).chain(["c"]).try_for_each(|c| sysctl_write(&od, c));
        let back = if old == "manual" { Ok(()) } else { sysctl_write(&lvl, &old) };
        res.and(back)
    }

    fn set_cap(&mut self, cap: Option<u32>) -> Result<String, String> {
        // Without a known default, go back to it first and note it. (At the
        // default already, the driver sends nothing to the GPU for this.)
        let default = match (cap, self.saved_default()) {
            (Some(_), Some(d)) => d,
            _ => {
                self.od_write(&["r".into()])?;
                let d = self.sclk().ok_or("can't read the clocks back")?.1;
                self.save_default(d)?;
                d
            }
        };
        let Some(v) = cap else { return Ok(format!("GPU clock top: default ({default} MHz)")) };
        let lo = self.sclk().ok_or("can't read the clocks")?.0;
        let v = gpuctl::within("GPU clock top", v, (lo, default), " MHz")?;
        self.od_write(&[format!("s 1 {v}")])?;
        match self.sclk() {
            Some((_, now)) if now == v => Ok(format!("GPU clock top {v} MHz")),
            now => Err(format!("GPU clock top: asked for {v} MHz, the driver has {}", now.map_or("none".into(), |n| format!("{} MHz", n.1)))),
        }
    }
}

/// How to turn on the driver's clock controls, keeping its other features.
fn overdrive_note(mask: u32) -> String {
    format!(
        "GPU clock: off in the driver. To allow it, add this line to\n/boot/loader.conf and restart: hw.amdgpu.ppfeaturemask=\"{}\"",
        mask | OVERDRIVE
    )
}

impl Backend for AmdTune {
    fn caps(&mut self) -> Caps {
        let mut c = Caps {
            key: self.card.key(),
            pci: self.pci.clone(),
            name: self.card.name.clone(),
            temp: self.temp(),
            watts: self.watts(),
            ..Default::default()
        };
        match self.sclk() {
            Some((lo, cur)) => {
                let default = self.saved_default().map_or(cur, |d| d.max(cur));
                c.clock = Some((lo, default));
                c.clock_now = Some((cur < default).then_some(cur));
            }
            None => c.note = Some(self.note()),
        }
        c
    }

    fn temp(&mut self) -> Option<i32> {
        self.card.temp().ok().flatten().map(|t| t.round() as i32)
    }

    fn watts(&mut self) -> Option<u32> {
        self.card.power().ok()
    }

    fn set_power(&mut self, _w: u32) -> Result<(), String> {
        Err("power limit: FreeBSD's amdgpu driver doesn't offer it".into())
    }

    fn set_clocks(&mut self, c: &Caps, t: &Tune) -> Vec<Result<String, String>> {
        let mut out = Vec::new();
        if t.gpc_offset.is_some() || t.mem_offset.is_some() || t.mem_max.is_some() {
            out.push(Err("AMD on FreeBSD: only the GPU clock top can be set".into()));
        }
        if c.clock.is_some() {
            out.push(self.set_cap(t.clock_cap));
        } else if t.clock_cap.is_some() {
            out.push(Err(self.note().replace('\n', " ")));
        }
        out
    }

    fn set_fan(&mut self, pct: Option<u32>) -> Result<(), String> {
        match pct {
            None => Ok(()),
            Some(_) => Err("fan control: FreeBSD's amdgpu driver doesn't offer it".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_table() {
        // As read from an RX 6800 XT (drm-kmod 6.12).
        assert_eq!(parse_sclk("OD_SCLK:\n0: 500Mhz\n1: 2344Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1000MHz\n"), Some((500, 2344)));
        // Overdrive off, an APU, RDNA4's offset, an old level/voltage table.
        assert_eq!(parse_sclk("\n"), None);
        assert_eq!(parse_sclk("OD_SCLK:\n0: 200Mhz\n1: 2000Mhz\nOD_RANGE:\nSCLK: 200Mhz 2000Mhz\n"), None);
        assert_eq!(parse_sclk("OD_SCLK_OFFSET:\n0Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1258MHz\n"), None);
        assert_eq!(parse_sclk("OD_SCLK:\n0: 300MHz 750mV\n1: 600MHz 769mV\n2: 900MHz 850mV\nOD_MCLK:\n0: 300MHz 750mV\n"), None);
    }

    #[test]
    fn bus_ids() {
        assert_eq!(parse_busid("pci:0000:04:00.0"), Some(("0000:04:00.0".into(), "pci0:4:0:0".into())));
        assert_eq!(parse_busid("pci:0001:2d:1f.1"), Some(("0001:2d:1f.1".into(), "pci1:45:31:1".into())));
        assert_eq!(parse_busid("pci:04:00.0"), None);
        assert_eq!(parse_busid(""), None);
    }

    #[test]
    fn overdrive_keeps_the_other_features() {
        assert!(overdrive_note(4294426623).ends_with("hw.amdgpu.ppfeaturemask=\"4294443007\""));
    }

    #[test]
    fn abi() {
        // Checked against <drm.h> and <amdgpu_drm.h> of libdrm 2.4.134 on
        // FreeBSD 15 (amd64).
        assert_eq!(size_of::<DrmVersion>(), 64);
        assert_eq!(std::mem::offset_of!(DrmVersion, name_len), 16);
        assert_eq!(std::mem::offset_of!(DrmVersion, name), 24);
        assert_eq!(DRM_IOCTL_VERSION, 0xC040_6400);
        assert_eq!(size_of::<AmdgpuInfo>(), 32);
        assert_eq!(std::mem::offset_of!(AmdgpuInfo, arg), 16);
        assert_eq!(DRM_IOCTL_AMDGPU_INFO, 0x8020_6445);
    }

    #[test]
    fn values() {
        assert_eq!(celsius(47_000), Some(47.0));
        assert_eq!(celsius((-5_000i32) as u32), Some(-5.0));
        assert_eq!(celsius(u32::MAX - 100_000), None);
        assert_eq!(celsius(511_000), None);
        let mut m = [0u32; 24];
        (m[0], m[1]) = (0, 4); // 16 GiB in total
        (m[4], m[5]) = (0x8000_0000, 0); // 2 GiB used
        assert_eq!(vram_of(&m), (2147483648.0, 17179869184.0));
    }

    #[test]
    fn only_the_first_ryzen_apus_share_the_cpus_sensor() {
        assert!(shares_cpu_sensor(0x15dd) && shares_cpu_sensor(0x15d8));
        // Renoir, Cezanne, RX 6800 XT.
        assert!([0x1636, 0x1638, 0x73bf].iter().all(|d| !shares_cpu_sensor(*d)));
    }

    #[test]
    fn names() {
        let ids = "# List of AMDGPU IDs\n1.0.0\n73BF,\tC0,\tAMD Radeon RX 6900 XT\n73BF,\tC1,\tAMD Radeon RX 6800 XT\n73BF,\tC3,\tAMD Radeon RX 6800\n";
        assert_eq!(parse_amdgpu_ids(ids, 0x73bf, 0xc1).as_deref(), Some("AMD Radeon RX 6800 XT"));
        assert_eq!(parse_amdgpu_ids(ids, 0x73bf, 0xc2), None);
        let pci = "1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73bf  Navi 21 [Radeon RX 6800/6800 XT / 6900 XT]\n";
        assert_eq!(pci_gpu_name(pci, 0x1002, 0x73bf).as_deref(), Some("AMD Radeon RX 6800/6800 XT / 6900 XT"));
    }
}

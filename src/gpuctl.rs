//! GPU tuning: power limit, clock offsets, a GPU clock cap and fan control.
//!
//! * NVIDIA (Linux and FreeBSD): NVML (`libnvidia-ml.so.1`, shipped with the
//!   driver), loaded at run time. Signatures and structure layouts follow
//!   NVIDIA's `nvml.h` (API version 13).
//! * AMD (FreeBSD): a lower top GPU clock, see `amddrm::AmdTune`.
//! * AMD and Intel (Linux): the card's hwmon power cap (`power1_cap` on
//!   amdgpu, `power1_max` on i915/xe). Clocks and fans are NVIDIA-only for now.
//!
//! Changing anything needs root. Settings saved for boot go to a root-owned
//! JSON file (`config_path`), which `oryn --gpu-apply` applies once and
//! `oryn --gpu-daemon` applies and then keeps running for fan curves. Every
//! value is checked against the range the driver reports before it is sent.
//!
//! A manual fan speed is dangerous if nothing watches it, so whoever sets one
//! (the daemon, or the TUI while it runs) gives the fans back to the driver
//! when it stops, and goes to full speed near the GPU's slowdown temperature.

use std::ffi::{c_char, c_void, CStr};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

// ---------------------------------------------------------------- settings --

/// Fan control for one GPU.
#[derive(Clone, Debug, PartialEq)]
pub enum Fan {
    /// The driver's own curve.
    Auto,
    /// A fixed speed in percent.
    Fixed(u32),
    /// (°C, %) points, sorted by temperature; linear in between.
    Curve(Vec<(i32, u32)>),
}

/// The default curve offered when a curve is first chosen.
pub const DEFAULT_CURVE: [(i32, u32); 5] = [(40, 30), (55, 40), (65, 55), (75, 75), (83, 100)];

/// Wanted settings for one GPU; None = leave the driver's default.
#[derive(Clone, Debug, PartialEq)]
pub struct Tune {
    /// PCI address as NVML/nvidia-smi write it ("00000000:01:00.0").
    pub pci: String,
    /// The card's name when saved: a different card in the slot is skipped.
    pub name: String,
    pub power_w: Option<u32>,
    pub gpc_offset: Option<i32>,
    pub mem_offset: Option<i32>,
    /// Highest memory clock (MHz; AMD, which sets clocks, not offsets).
    pub mem_max: Option<u32>,
    /// Highest GPU clock (MHz): NVIDIA locks the GPU clock range to
    /// [lowest, this]; AMD (RDNA1-3) sets its top clock level to it.
    pub clock_cap: Option<u32>,
    pub fan: Fan,
}

impl Tune {
    pub fn new(pci: &str, name: &str) -> Self {
        Tune {
            pci: pci.into(),
            name: name.into(),
            power_w: None,
            gpc_offset: None,
            mem_offset: None,
            mem_max: None,
            clock_cap: None,
            fan: Fan::Auto,
        }
    }

    pub fn is_default(&self) -> bool {
        self.power_w.is_none()
            && self.gpc_offset.is_none()
            && self.mem_offset.is_none()
            && self.mem_max.is_none()
            && self.clock_cap.is_none()
            && self.fan == Fan::Auto
    }

    fn to_json(&self) -> Value {
        let fan = match &self.fan {
            Fan::Auto => json!({"mode": "auto"}),
            Fan::Fixed(p) => json!({"mode": "fixed", "pct": p}),
            Fan::Curve(c) => json!({"mode": "curve", "curve": c.iter().map(|(t, p)| json!([t, p])).collect::<Vec<_>>()}),
        };
        json!({
            "pci": self.pci, "name": self.name, "power_w": self.power_w,
            "gpc_offset_mhz": self.gpc_offset, "mem_offset_mhz": self.mem_offset,
            "mem_max_mhz": self.mem_max, "clock_cap_mhz": self.clock_cap, "fan": fan,
        })
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let pci = v["pci"].as_str().ok_or("missing \"pci\"")?;
        let mut t = Tune::new(pci, v["name"].as_str().unwrap_or(""));
        let u = |k: &str| v[k].as_u64().map(|x| x.min(u32::MAX as u64) as u32);
        let i = |k: &str| v[k].as_i64().map(|x| x.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        t.power_w = u("power_w");
        t.gpc_offset = i("gpc_offset_mhz");
        t.mem_offset = i("mem_offset_mhz");
        t.mem_max = u("mem_max_mhz");
        t.clock_cap = u("clock_cap_mhz");
        t.fan = match v["fan"]["mode"].as_str().unwrap_or("auto") {
            "auto" => Fan::Auto,
            "fixed" => Fan::Fixed(v["fan"]["pct"].as_u64().ok_or("fan: missing \"pct\"")?.min(100) as u32),
            "curve" => {
                let pts: Vec<(i32, u32)> = v["fan"]["curve"]
                    .as_array()
                    .ok_or("fan: missing \"curve\"")?
                    .iter()
                    .map(|p| Some((p.get(0)?.as_i64()? as i32, p.get(1)?.as_u64()?.min(100) as u32)))
                    .collect::<Option<_>>()
                    .ok_or("fan: curve points are [°C, %]")?;
                Fan::Curve(check_curve(pts)?)
            }
            m => return Err(format!("fan: unknown mode {m:?}")),
        };
        Ok(t)
    }
}

/// A curve must have 2+ points, rising temperatures, speeds that never drop
/// as it gets hotter, and sane values.
pub fn check_curve(mut pts: Vec<(i32, u32)>) -> Result<Vec<(i32, u32)>, String> {
    pts.sort_by_key(|p| p.0);
    if pts.len() < 2 {
        return Err("a fan curve needs at least 2 points".into());
    }
    for w in pts.windows(2) {
        if w[0].0 == w[1].0 {
            return Err(format!("two curve points at {} °C", w[0].0));
        }
        if w[1].1 < w[0].1 {
            return Err(format!("the fan gets slower from {} °C to {} °C", w[0].0, w[1].0));
        }
    }
    if pts.iter().any(|p| !(0..=110).contains(&p.0) || p.1 > 100) {
        return Err("curve points must be 0-110 °C and 0-100 %".into());
    }
    Ok(pts)
}

/// Fan speed for `temp` on `curve`: flat before the first and after the last
/// point, linear in between.
pub fn curve_pct(curve: &[(i32, u32)], temp: i32) -> u32 {
    let Some(first) = curve.first() else { return 100 };
    if temp <= first.0 {
        return first.1;
    }
    for w in curve.windows(2) {
        let ((t0, p0), (t1, p1)) = (w[0], w[1]);
        if temp <= t1 {
            let f = (temp - t0) as f64 / (t1 - t0) as f64;
            return (p0 as f64 + f * (p1 as f64 - p0 as f64)).round() as u32;
        }
    }
    curve.last().map_or(100, |p| p.1)
}

/// Where the boot settings live (root-owned).
pub fn config_path() -> std::path::PathBuf {
    if let Some(p) = crate::env_str("ORYN_GPU_CONFIG") {
        return p.into();
    }
    if cfg!(target_os = "freebsd") {
        "/usr/local/etc/oryn/gpu.json".into()
    } else {
        "/etc/oryn/gpu.json".into()
    }
}

pub fn parse_config(text: &str) -> Result<Vec<Tune>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    v["gpus"]
        .as_array()
        .ok_or("missing \"gpus\" list")?
        .iter()
        .enumerate()
        .map(|(i, g)| Tune::from_json(g).map_err(|e| format!("gpu {i}: {e}")))
        .collect()
}

pub fn render_config(tunes: &[Tune]) -> String {
    let gpus: Vec<Value> = tunes.iter().filter(|t| !t.is_default()).map(Tune::to_json).collect();
    let mut s = serde_json::to_string_pretty(&json!({"version": 1, "gpus": gpus})).unwrap_or_default();
    s.push('\n');
    s
}

pub fn load_config() -> Result<Vec<Tune>, String> {
    match std::fs::read_to_string(config_path()) {
        Ok(t) => parse_config(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", config_path().display())),
    }
}

/// Write the boot settings: root only, never through a symlink, replaced
/// atomically (temp file + rename) and readable by everyone (no secrets).
#[cfg(unix)]
pub fn save_config(tunes: &[Tune]) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if !crate::nvapi::is_root() {
        return Err("saving for boot needs root (run oryn with sudo)".into());
    }
    let path = config_path();
    let dir = path.parent().ok_or("bad config path")?;
    std::fs::DirBuilder::new().recursive(true).mode(0o755).create(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?.file_type().is_symlink() {
        return Err(format!("{} is a symlink; not writing there", dir.display()));
    }
    let tmp = dir.join(format!(".gpu.json.{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    let res = f.write_all(render_config(tunes).as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = res.and_then(|_| std::fs::rename(&tmp, &path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(path)
}

// ---------------------------------------------------------------- backends --

/// Clock caps set by this process, per PCI address (NVIDIA can't read them back).
static CAPS_SET: std::sync::Mutex<Vec<(String, Option<u32>)>> = std::sync::Mutex::new(Vec::new());

fn note_cap(pci: &str, cap: Option<u32>) {
    let mut v = CAPS_SET.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|(p, _)| p != pci);
    v.push((pci.to_string(), cap));
}

/// The cap in effect as far as oryn knows: set here, else the saved one when
/// the GPU service runs (it applied it).
fn known_cap(pci: &str) -> Option<Option<u32>> {
    if let Some((_, c)) = CAPS_SET.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| p == pci) {
        return Some(*c);
    }
    daemon_pid()?;
    Some(load_config().ok()?.into_iter().find(|t| t.pci == pci).and_then(|t| t.clock_cap))
}

/// A [min, max] range with the current and default values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
    pub cur: T,
    pub default: T,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HwCurve {
    pub points: usize,
    pub temp: (i32, i32),
    pub pct: (u32, u32),
}

/// A curve resampled to the GPU's own `n` points within its ranges.
pub fn resample(curve: &[(i32, u32)], hw: &HwCurve) -> Vec<(i32, u32)> {
    let (lo, hi) = (curve.first().map_or(hw.temp.0, |p| p.0).clamp(hw.temp.0, hw.temp.1), curve.last().map_or(hw.temp.1, |p| p.0).clamp(hw.temp.0, hw.temp.1));
    let n = hw.points.max(2);
    (0..n)
        .map(|i| {
            let t = lo + ((hi - lo) as f64 * i as f64 / (n - 1) as f64).round() as i32;
            (t, curve_pct(curve, t).clamp(hw.pct.0, hw.pct.1))
        })
        .collect()
}

/// What a GPU lets us change, read fresh.
#[derive(Clone, Debug, Default)]
pub struct Caps {
    /// Same key as the GPU panel's (gpustats): "nv:<pci>", "amd:card0".
    pub key: String,
    pub pci: String,
    pub name: String,
    /// Board power limit, W.
    pub power: Option<Range<u32>>,
    /// GPU (graphics) clock offset, MHz; default 0.
    pub gpc_offset: Option<Range<i32>>,
    /// Memory clock offset, MHz as the driver counts it; default 0.
    pub mem_offset: Option<Range<i32>>,
    /// Highest memory clock (MHz), AMD.
    pub mem_max: Option<Range<u32>>,
    /// Lowest and highest GPU clock (MHz) a cap can be set between.
    pub clock: Option<(u32, u32)>,
    /// The cap in effect: Some(None) = none, None = unknown (NVIDIA has no
    /// call to read it back, so it's what oryn set or saved).
    pub clock_now: Option<Option<u32>>,
    /// The GPU runs a fan curve itself (AMD RDNA3+): points, °C and % ranges.
    pub hw_curve: Option<HwCurve>,
    /// Number of fans and the settable speed range (%).
    pub fans: u32,
    pub fan_range: (u32, u32),
    pub temp: Option<i32>,
    /// Temperature at which the GPU starts slowing itself down.
    pub slowdown: Option<i32>,
    /// Power draw now, W (only where there is no power limit to set).
    pub watts: Option<u32>,
    /// Why something isn't adjustable, and what to do; may have line breaks.
    pub note: Option<String>,
}

pub trait Backend {
    fn caps(&mut self) -> Caps;
    fn temp(&mut self) -> Option<i32>;
    fn watts(&mut self) -> Option<u32> {
        None
    }
    fn set_power(&mut self, w: u32) -> Result<(), String>;
    /// Clock offsets, caps and maximums from `t` (None = driver default),
    /// checked against `c`. One line per change.
    fn set_clocks(&mut self, c: &Caps, t: &Tune) -> Vec<Result<String, String>>;
    /// Software fan control; None = give the fans back to the driver.
    fn set_fan(&mut self, pct: Option<u32>) -> Result<(), String>;
    /// The GPU's own fan curve (`c.hw_curve` points); None = the driver's.
    fn set_hw_curve(&mut self, _curve: Option<&[(i32, u32)]>) -> Result<(), String> {
        Err("this GPU has no fan curve of its own".into())
    }
}

/// Check a value against its range before sending it.
pub fn within<T: PartialOrd + std::fmt::Display + Copy>(what: &str, v: T, r: (T, T), unit: &str) -> Result<T, String> {
    if v < r.0 || v > r.1 {
        Err(format!("{what} {v}{unit} is outside {}-{}{unit}", r.0, r.1))
    } else {
        Ok(v)
    }
}

/// Apply `t` to a GPU. Fans: a fixed speed is set here; a curve needs a
/// running controller (`FanCtl`), so here it only starts from the curve's
/// speed for the current temperature. Returns one line per change.
pub fn apply(b: &mut dyn Backend, t: &Tune) -> Vec<Result<String, String>> {
    let c = b.caps();
    let mut out = Vec::new();
    if let Some(p) = c.power {
        let w = t.power_w.unwrap_or(p.default);
        out.push(within("power limit", w, (p.min, p.max), " W").and_then(|w| b.set_power(w).map(|_| format!("power limit {w} W"))));
    } else if t.power_w.is_some() {
        out.push(Err("power limit: not supported on this GPU".into()));
    }
    out.extend(b.set_clocks(&c, t));
    if c.fans > 0 || t.fan != Fan::Auto {
        out.push(match &t.fan {
            Fan::Auto if c.hw_curve.is_some() => b.set_hw_curve(None).and_then(|_| b.set_fan(None)).map(|_| "fans: automatic".into()),
            Fan::Auto => b.set_fan(None).map(|_| "fans: automatic".into()),
            Fan::Fixed(p) => within("fan speed", *p, c.fan_range, " %").and_then(|p| match c.hw_curve {
                // A flat curve run by the GPU itself: nothing to watch.
                Some(hw) => b.set_hw_curve(Some(&[(hw.temp.0, p), (hw.temp.1, p)])).map(|_| format!("fans: fixed {p} %")),
                None => b.set_fan(Some(p)).map(|_| format!("fans: fixed {p} %")),
            }),
            Fan::Curve(curve) if c.hw_curve.is_some() => {
                let pts = resample(curve, c.hw_curve.as_ref().unwrap());
                b.set_hw_curve(Some(&pts)).map(|_| {
                    format!("fans: GPU's own curve {}", pts.iter().map(|(t, p)| format!("{t}°C {p}%")).collect::<Vec<_>>().join(", "))
                })
            }
            Fan::Curve(curve) => match c.temp.or_else(|| b.temp()) {
                Some(temp) => {
                    let p = curve_pct(curve, temp).clamp(c.fan_range.0, c.fan_range.1);
                    b.set_fan(Some(p)).map(|_| format!("fans: curve ({p} % at {temp} °C)"))
                }
                None => Err("fans: no GPU temperature, left automatic".into()),
            },
        });
    }
    out
}

/// Drives the fans on a curve (or a fixed speed) and never lets go of them
/// silently: `release` gives them back to the driver.
pub struct FanCtl {
    pub fan: Fan,
    range: (u32, u32),
    /// Full speed from this temperature on (slowdown - 5, else 85 °C).
    panic_at: i32,
    last: Option<(i32, u32)>,
    misses: u32,
    pub active: bool,
}

impl FanCtl {
    pub fn new(fan: Fan, caps: &Caps) -> Self {
        let range = if caps.fan_range.1 > 0 { caps.fan_range } else { (0, 100) };
        FanCtl { fan, range, panic_at: caps.slowdown.map_or(85, |s| s - 5), last: None, misses: 0, active: false }
    }

    /// The speed to set for `temp`, with 3 °C of hysteresis on the way down
    /// so the fan doesn't hunt around a curve point.
    pub fn target(&mut self, temp: i32) -> u32 {
        let raw = match &self.fan {
            Fan::Auto => return 0,
            Fan::Fixed(p) => *p,
            Fan::Curve(c) => {
                let up = curve_pct(c, temp);
                match self.last {
                    Some((t0, p0)) if up < p0 && temp > t0 - 3 => p0,
                    _ => up,
                }
            }
        };
        let p = if temp >= self.panic_at { 100 } else { raw };
        p.clamp(self.range.0, self.range.1)
    }

    /// One control step. Returns what it did (for the log), if anything.
    pub fn step(&mut self, b: &mut dyn Backend) -> Option<String> {
        if self.fan == Fan::Auto {
            return self.release(b);
        }
        let Some(temp) = b.temp() else {
            self.misses += 1;
            // No temperature 3 times running: nothing safe to steer by.
            if self.misses >= 3 && self.active {
                let r = self.release(b);
                return Some(format!("no GPU temperature; fans back to automatic{}", r.map(|e| format!(" ({e})")).unwrap_or_default()));
            }
            return None;
        };
        self.misses = 0;
        let p = self.target(temp);
        if self.last.map(|l| l.1) == Some(p) && self.active {
            return None;
        }
        match b.set_fan(Some(p)) {
            Ok(()) => {
                // Remember where a speed was chosen, for the hysteresis.
                if self.last.map(|l| l.1) != Some(p) {
                    self.last = Some((temp, p));
                }
                self.active = true;
                Some(format!("fans {p} % at {temp} °C"))
            }
            Err(e) => {
                let _ = self.release(b);
                Some(format!("setting the fan failed ({e}); fans back to automatic"))
            }
        }
    }

    /// Give the fans back to the driver (if we had them).
    pub fn release(&mut self, b: &mut dyn Backend) -> Option<String> {
        if !self.active {
            return None;
        }
        self.active = false;
        self.last = None;
        b.set_fan(None).err()
    }
}

// -------------------------------------------------------------------- NVML --

type Dev = *mut c_void;
type Ret = i32;

const NVML_SUCCESS: Ret = 0;
const CLOCK_GRAPHICS: u32 = 0;
const CLOCK_MEM: u32 = 2;
const PSTATE_0: u32 = 0;
const THRESHOLD_SLOWDOWN: u32 = 1;
const TEMPERATURE_GPU: u32 = 0;

/// nvmlClockOffset_v1_t
#[repr(C)]
#[derive(Default)]
struct ClockOffset {
    version: u32,
    kind: u32,
    pstate: u32,
    offset: i32,
    min: i32,
    max: i32,
}
/// NVML_STRUCT_VERSION(ClockOffset, 1)
const CLOCK_OFFSET_V1: u32 = std::mem::size_of::<ClockOffset>() as u32 | (1 << 24);

/// nvmlPciInfo_t
#[repr(C)]
struct PciInfo {
    bus_id_legacy: [c_char; 16],
    domain: u32,
    bus: u32,
    device: u32,
    pci_device_id: u32,
    pci_subsystem_id: u32,
    bus_id: [c_char; 32],
}

macro_rules! nvml_fns {
    ($($name:ident : $sym:literal => fn($($a:ty),*);)*) => {
        #[allow(non_snake_case)]
        #[derive(Default)]
        struct Fns { $($name: Option<unsafe extern "C" fn($($a),*) -> Ret>,)* }
        impl Fns {
            fn load(lib: &libloading::Library) -> Self {
                // SAFETY: each symbol is looked up by its exact NVML name and
                // given the signature from nvml.h.
                unsafe { Fns { $($name: lib.get::<unsafe extern "C" fn($($a),*) -> Ret>($sym).ok().map(|s| *s),)* } }
            }
        }
    };
}

nvml_fns! {
    init: b"nvmlInit_v2\0" => fn();
    shutdown: b"nvmlShutdown\0" => fn();
    count: b"nvmlDeviceGetCount_v2\0" => fn(*mut u32);
    by_index: b"nvmlDeviceGetHandleByIndex_v2\0" => fn(u32, *mut Dev);
    name: b"nvmlDeviceGetName\0" => fn(Dev, *mut c_char, u32);
    pci: b"nvmlDeviceGetPciInfo_v3\0" => fn(Dev, *mut PciInfo);
    power_get: b"nvmlDeviceGetPowerManagementLimit\0" => fn(Dev, *mut u32);
    power_range: b"nvmlDeviceGetPowerManagementLimitConstraints\0" => fn(Dev, *mut u32, *mut u32);
    power_default: b"nvmlDeviceGetPowerManagementDefaultLimit\0" => fn(Dev, *mut u32);
    power_set: b"nvmlDeviceSetPowerManagementLimit\0" => fn(Dev, u32);
    offsets_get: b"nvmlDeviceGetClockOffsets\0" => fn(Dev, *mut ClockOffset);
    offsets_set: b"nvmlDeviceSetClockOffsets\0" => fn(Dev, *mut ClockOffset);
    gpc_vf_get: b"nvmlDeviceGetGpcClkVfOffset\0" => fn(Dev, *mut i32);
    gpc_vf_range: b"nvmlDeviceGetGpcClkMinMaxVfOffset\0" => fn(Dev, *mut i32, *mut i32);
    gpc_vf_set: b"nvmlDeviceSetGpcClkVfOffset\0" => fn(Dev, i32);
    mem_vf_get: b"nvmlDeviceGetMemClkVfOffset\0" => fn(Dev, *mut i32);
    mem_vf_range: b"nvmlDeviceGetMemClkMinMaxVfOffset\0" => fn(Dev, *mut i32, *mut i32);
    mem_vf_set: b"nvmlDeviceSetMemClkVfOffset\0" => fn(Dev, i32);
    max_clock: b"nvmlDeviceGetMaxClockInfo\0" => fn(Dev, u32, *mut u32);
    mem_clocks: b"nvmlDeviceGetSupportedMemoryClocks\0" => fn(Dev, *mut u32, *mut u32);
    gr_clocks: b"nvmlDeviceGetSupportedGraphicsClocks\0" => fn(Dev, u32, *mut u32, *mut u32);
    lock_clocks: b"nvmlDeviceSetGpuLockedClocks\0" => fn(Dev, u32, u32);
    unlock_clocks: b"nvmlDeviceResetGpuLockedClocks\0" => fn(Dev);
    fans: b"nvmlDeviceGetNumFans\0" => fn(Dev, *mut u32);
    fan_range: b"nvmlDeviceGetMinMaxFanSpeed\0" => fn(Dev, *mut u32, *mut u32);
    fan_set: b"nvmlDeviceSetFanSpeed_v2\0" => fn(Dev, u32, u32);
    fan_auto: b"nvmlDeviceSetDefaultFanSpeed_v2\0" => fn(Dev, u32);
    temp_get: b"nvmlDeviceGetTemperature\0" => fn(Dev, u32, *mut u32);
    threshold: b"nvmlDeviceGetTemperatureThreshold\0" => fn(Dev, u32, *mut u32);
}

/// NVML, initialised; shut down on drop.
pub struct Nvml {
    f: Fns,
    err: Option<unsafe extern "C" fn(Ret) -> *const c_char>,
    _lib: libloading::Library,
}

impl Nvml {
    pub fn open() -> Result<Self, String> {
        let name = crate::env_str("ORYN_NVML").unwrap_or_else(|| "libnvidia-ml.so.1".into());
        // SAFETY: loading NVIDIA's NVML runs its (trusted, driver-shipped)
        // initialisers only.
        let lib = unsafe { libloading::Library::new(&name) }.map_err(|e| format!("{name} not available ({e})"))?;
        let f = Fns::load(&lib);
        // SAFETY: exact symbol name, signature from nvml.h.
        let err = unsafe { lib.get::<unsafe extern "C" fn(Ret) -> *const c_char>(b"nvmlErrorString\0").ok().map(|s| *s) };
        let n = Nvml { f, err, _lib: lib };
        let init = n.f.init.ok_or("nvmlInit_v2 missing")?;
        // SAFETY: no arguments.
        n.check(unsafe { init() }).map_err(|e| format!("NVML init: {e}"))?;
        Ok(n)
    }

    fn check(&self, r: Ret) -> Result<(), String> {
        if r == NVML_SUCCESS {
            return Ok(());
        }
        let msg = self.err.and_then(|e| {
            // SAFETY: nvmlErrorString returns a static NUL-terminated string.
            let p = unsafe { e(r) };
            (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        });
        let mut s = msg.unwrap_or_else(|| format!("NVML error {r}"));
        if r == 4 && !crate::nvapi::is_root() {
            s.push_str(" (run oryn with sudo)");
        }
        Err(s)
    }

    /// Every NVIDIA GPU, as (PCI address, name, backend).
    pub fn gpus(self) -> Vec<NvGpu> {
        let nv = std::rc::Rc::new(self);
        let mut n = 0u32;
        let Some(count) = nv.f.count else { return Vec::new() };
        // SAFETY: valid out pointer.
        if unsafe { count(&mut n) } != NVML_SUCCESS {
            return Vec::new();
        }
        (0..n)
            .filter_map(|i| {
                let mut d: Dev = std::ptr::null_mut();
                // SAFETY: index below the count, valid out pointer.
                (unsafe { nv.f.by_index?(i, &mut d) } == NVML_SUCCESS).then(|| NvGpu { nv: nv.clone(), dev: d })
            })
            .collect()
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        if let Some(s) = self.f.shutdown {
            // SAFETY: matches the successful nvmlInit_v2 in open().
            unsafe { s() };
        }
    }
}

/// One NVIDIA GPU through NVML.
pub struct NvGpu {
    nv: std::rc::Rc<Nvml>,
    dev: Dev,
}

macro_rules! call {
    ($s:expr, $f:ident ( $($a:expr),* )) => {{
        match $s.nv.f.$f {
            // SAFETY: a device handle from NVML, out pointers to live locals,
            // signature from nvml.h.
            Some(f) => $s.nv.check(unsafe { f($s.dev, $($a),*) }),
            None => Err(concat!(stringify!($f), ": not in this driver's NVML").to_string()),
        }
    }};
}

impl NvGpu {
    pub fn pci(&self) -> String {
        // SAFETY: PciInfo is plain data; all-zero is a valid value.
        let mut p: PciInfo = unsafe { std::mem::zeroed() };
        if call!(self, pci(&mut p)).is_err() {
            return String::new();
        }
        // SAFETY: NVML NUL-terminates busId within its 32 bytes; the last
        // byte is forced to NUL in case it didn't.
        p.bus_id[31] = 0;
        unsafe { CStr::from_ptr(p.bus_id.as_ptr()) }.to_string_lossy().into_owned()
    }

    pub fn name(&self) -> String {
        let mut buf = [0 as c_char; 96];
        if call!(self, name(buf.as_mut_ptr(), buf.len() as u32)).is_err() {
            return "NVIDIA GPU".into();
        }
        buf[95] = 0;
        // SAFETY: NUL-terminated (forced above).
        unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }

    fn offset(&self, kind: u32) -> Option<Range<i32>> {
        let mut o = ClockOffset { version: CLOCK_OFFSET_V1, kind, pstate: PSTATE_0, ..Default::default() };
        if call!(self, offsets_get(&mut o)).is_ok() && o.max > o.min {
            return Some(Range { min: o.min, max: o.max, cur: o.offset, default: 0 });
        }
        // Older drivers: the VF offset calls.
        let (mut cur, mut lo, mut hi) = (0i32, 0i32, 0i32);
        let ok = if kind == CLOCK_GRAPHICS {
            call!(self, gpc_vf_get(&mut cur)).and(call!(self, gpc_vf_range(&mut lo, &mut hi)))
        } else {
            call!(self, mem_vf_get(&mut cur)).and(call!(self, mem_vf_range(&mut lo, &mut hi)))
        };
        (ok.is_ok() && hi > lo).then_some(Range { min: lo, max: hi, cur, default: 0 })
    }

    fn set_offset(&mut self, kind: u32, mhz: i32) -> Result<(), String> {
        let mut o = ClockOffset { version: CLOCK_OFFSET_V1, kind, pstate: PSTATE_0, offset: mhz, ..Default::default() };
        match call!(self, offsets_set(&mut o)) {
            Ok(()) => Ok(()),
            Err(e) => {
                let old = if kind == CLOCK_GRAPHICS { call!(self, gpc_vf_set(mhz)) } else { call!(self, mem_vf_set(mhz)) };
                old.map_err(|_| e)
            }
        }
    }

    fn lock(&mut self, cap: Option<u32>) -> Result<(), String> {
        match cap {
            None => call!(self, unlock_clocks()),
            Some(cap) => {
                let (lo, _) = self.clock_range().ok_or("the card reports no clock range")?;
                call!(self, lock_clocks(lo, cap))
            }
        }
    }

    /// Lowest and highest GPU clock the card supports.
    fn clock_range(&self) -> Option<(u32, u32)> {
        let mut max = 0u32;
        call!(self, max_clock(CLOCK_GRAPHICS, &mut max)).ok()?;
        let mut n = 64u32;
        let mut mem = [0u32; 64];
        call!(self, mem_clocks(&mut n, mem.as_mut_ptr())).ok()?;
        let top_mem = *mem[..(n as usize).min(64)].iter().max()?;
        let mut n = 512u32;
        let mut gr = vec![0u32; 512];
        call!(self, gr_clocks(top_mem, &mut n, gr.as_mut_ptr())).ok()?;
        let min = *gr[..(n as usize).min(512)].iter().filter(|&&c| c > 0).min()?;
        (max > min).then_some((min, max))
    }
}

/// NVIDIA-style clocks: offsets and a locked range.
fn nv_clocks(g: &mut NvGpu, c: &Caps, t: &Tune) -> Vec<Result<String, String>> {
    let mut out = Vec::new();
    if let Some(r) = c.gpc_offset {
        let v = t.gpc_offset.unwrap_or(0);
        out.push(within("GPU clock offset", v, (r.min, r.max), " MHz").and_then(|v| g.set_offset(CLOCK_GRAPHICS, v).map(|_| format!("GPU clock offset {v:+} MHz"))));
    } else if t.gpc_offset.is_some() {
        out.push(Err("GPU clock offset: not supported on this GPU".into()));
    }
    if let Some(r) = c.mem_offset {
        let v = t.mem_offset.unwrap_or(0);
        out.push(within("memory clock offset", v, (r.min, r.max), " MHz").and_then(|v| g.set_offset(CLOCK_MEM, v).map(|_| format!("memory clock offset {v:+} MHz"))));
    } else if t.mem_offset.is_some() {
        out.push(Err("memory clock offset: not supported on this GPU".into()));
    }
    if t.mem_max.is_some() {
        out.push(Err("memory clock maximum: AMD only (NVIDIA uses an offset)".into()));
    }
    match (c.clock, t.clock_cap) {
        (Some(r), Some(cap)) => out.push(within("GPU clock cap", cap, r, " MHz").and_then(|v| g.lock(Some(v)).map(|_| {
            note_cap(&c.pci, Some(v));
            format!("GPU clock capped at {v} MHz")
        }))),
        (Some(_), None) => out.push(g.lock(None).map(|_| {
            note_cap(&c.pci, None);
            "GPU clock not capped".into()
        })),
        (None, Some(_)) => out.push(Err("GPU clock cap: not supported on this GPU".into())),
        (None, None) => {}
    }
    out
}

impl Backend for NvGpu {
    fn caps(&mut self) -> Caps {
        let pci = self.pci();
        let mut c = Caps { key: format!("nv:{pci}"), clock_now: known_cap(&pci), pci, name: self.name(), ..Default::default() };
        let (mut cur, mut lo, mut hi, mut def) = (0u32, 0u32, 0u32, 0u32);
        if call!(self, power_get(&mut cur)).is_ok()
            && call!(self, power_range(&mut lo, &mut hi)).is_ok()
            && call!(self, power_default(&mut def)).is_ok()
            && hi > lo
        {
            // NVML counts milliwatts.
            c.power = Some(Range { min: lo.div_ceil(1000), max: hi / 1000, cur: (cur + 500) / 1000, default: (def + 500) / 1000 });
        }
        c.gpc_offset = self.offset(CLOCK_GRAPHICS);
        c.mem_offset = self.offset(CLOCK_MEM);
        c.clock = self.clock_range();
        let mut fans = 0u32;
        if call!(self, fans(&mut fans)).is_ok() && fans > 0 {
            let (mut a, mut b) = (0u32, 100u32);
            if call!(self, fan_range(&mut a, &mut b)).is_ok() && b > a && b <= 100 {
                c.fans = fans;
                c.fan_range = (a, b);
            }
        }
        c.temp = self.temp();
        let mut s = 0u32;
        if call!(self, threshold(THRESHOLD_SLOWDOWN, &mut s)).is_ok() && (40..=130).contains(&s) {
            c.slowdown = Some(s as i32);
        }
        c
    }

    fn temp(&mut self) -> Option<i32> {
        let mut t = 0u32;
        call!(self, temp_get(TEMPERATURE_GPU, &mut t)).ok()?;
        (t < 150).then_some(t as i32)
    }

    fn set_power(&mut self, w: u32) -> Result<(), String> {
        call!(self, power_set(w * 1000))
    }

    fn set_clocks(&mut self, c: &Caps, t: &Tune) -> Vec<Result<String, String>> {
        nv_clocks(self, c, t)
    }

    fn set_fan(&mut self, pct: Option<u32>) -> Result<(), String> {
        let mut n = 0u32;
        call!(self, fans(&mut n))?;
        for fan in 0..n {
            match pct {
                Some(p) => call!(self, fan_set(fan, p))?,
                None => call!(self, fan_auto(fan))?,
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------- AMD / Intel --

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// What `pp_od_clk_voltage` offers (amdgpu overdrive), parsed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AmdOd {
    /// RDNA1-3: top GPU clock (`OD_SCLK` level 1) and its range.
    pub sclk_max: Option<Range<u32>>,
    /// RDNA4: GPU clock offset (`OD_SCLK_OFFSET`) and its range.
    pub sclk_offset: Option<Range<i32>>,
    /// Top memory clock (`OD_MCLK` level 1) and its range.
    pub mclk_max: Option<Range<u32>>,
}

#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(dead_code))]
pub fn mhz(s: &str) -> Option<i64> {
    s.trim().trim_end_matches(|c: char| c.is_ascii_alphabetic()).trim().parse().ok()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// Parse `pp_od_clk_voltage` (formats from the kernel's smu11/13/14 code):
///
/// ```text
/// OD_SCLK:            OD_SCLK_OFFSET:     OD_MCLK:
/// 0: 500Mhz           0Mhz                0: 97Mhz
/// 1: 2800Mhz                              1: 1249MHz
/// OD_RANGE:
/// SCLK:     500Mhz   3150Mhz   (or SCLK_OFFSET: -500Mhz 1000Mhz)
/// MCLK:      97Mhz   1500Mhz
/// ```
pub fn parse_od(text: &str) -> AmdOd {
    let mut sec = "";
    let (mut sclk1, mut off, mut mclk1) = (None, None, None);
    let (mut sr, mut or, mut mr) = (None, None, None);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(h) = line.strip_suffix(':')
            && h.chars().all(|c| c.is_ascii_uppercase() || c == '_')
        {
            sec = match h {
                "OD_SCLK" | "OD_SCLK_OFFSET" | "OD_MCLK" | "OD_RANGE" => h,
                _ => "",
            };
            continue;
        }
        let (k, v) = line.split_once(':').map_or(("", line), |(k, v)| (k.trim(), v.trim()));
        match sec {
            "OD_SCLK" if k == "1" => sclk1 = mhz(v),
            "OD_SCLK_OFFSET" if k.is_empty() => off = mhz(v),
            "OD_MCLK" if k == "1" => mclk1 = mhz(v),
            "OD_RANGE" => {
                let mut it = v.split_whitespace().filter_map(mhz);
                if let (Some(a), Some(b)) = (it.next(), it.next()) {
                    match k {
                        "SCLK" => sr = Some((a, b)),
                        "SCLK_OFFSET" => or = Some((a, b)),
                        "MCLK" => mr = Some((a, b)),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let ru = |cur: Option<i64>, r: Option<(i64, i64)>| {
        let (c, (a, b)) = (cur?, r?);
        (b > a && a >= 0).then_some(Range { min: a as u32, max: b as u32, cur: c as u32, default: c as u32 })
    };
    AmdOd {
        sclk_max: ru(sclk1, sr),
        sclk_offset: match (off, or) {
            (Some(c), Some((a, b))) if b > a => Some(Range { min: a as i32, max: b as i32, cur: c as i32, default: 0 }),
            _ => None,
        },
        mclk_max: ru(mclk1, mr),
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// Parse `gpu_od/fan_ctrl/fan_curve` (RDNA3+):
/// "OD_FAN_CURVE:\n0: 25C 30%\n...OD_RANGE:\nFAN_CURVE(hotspot temp): 25C 100C\nFAN_CURVE(fan speed): 15% 100%"
pub fn parse_fan_curve(text: &str) -> Option<HwCurve> {
    let mut points = 0;
    let (mut temp, mut pct) = (None, None);
    for l in text.lines().map(str::trim) {
        let num = |s: &str| s.trim().trim_end_matches(['C', '%']).parse::<i64>().ok();
        if let Some((k, v)) = l.split_once(':') {
            let vs: Vec<i64> = v.split_whitespace().filter_map(num).collect();
            if k.chars().all(|c| c.is_ascii_digit()) && !k.is_empty() && vs.len() == 2 {
                points += 1;
            } else if k.starts_with("FAN_CURVE(hotspot temp)") && vs.len() == 2 {
                temp = Some((vs[0] as i32, vs[1] as i32));
            } else if k.starts_with("FAN_CURVE(fan speed)") && vs.len() == 2 {
                pct = Some((vs[0].max(0) as u32, vs[1].clamp(0, 100) as u32));
            }
        }
    }
    let (temp, pct) = (temp?, pct?);
    (points >= 2 && temp.1 > temp.0 && pct.1 > pct.0).then_some(HwCurve { points, temp, pct })
}

/// An AMD (amdgpu) or Intel (i915/xe) card on Linux, through sysfs.
#[cfg(target_os = "linux")]
pub struct SysfsGpu {
    /// "card0".
    card: String,
    pub pci: String,
    pub name: String,
    amd: bool,
    dev: std::path::PathBuf,
    hwmon: Option<std::path::PathBuf>,
    /// Overdrive values as first read: what "default" means in the UI.
    od_boot: Option<AmdOd>,
}

#[cfg(target_os = "linux")]
fn write_sys(p: &std::path::Path, v: &str) -> Result<(), String> {
    std::fs::write(p, v).map_err(|e| {
        let f = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => format!("{f}: permission denied (run oryn with sudo)"),
            _ => format!("{f} <- {:?}: {e}", v.trim()),
        }
    })
}

#[cfg(target_os = "linux")]
impl SysfsGpu {
    pub fn all() -> Vec<SysfsGpu> {
        let root = std::path::Path::new("/sys/class/drm");
        let mut cards: Vec<String> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.strip_prefix("card").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
            .collect();
        cards.sort_by_key(|n| n[4..].parse::<u32>().unwrap_or(0));
        let mut namer = crate::devnames::Namer::new(std::path::Path::new("/"));
        cards
            .into_iter()
            .filter_map(|card| {
                let dev = root.join(&card).join("device");
                let amd = match std::fs::read_to_string(dev.join("vendor")).ok()?.trim() {
                    "0x1002" => true,
                    "0x8086" => false,
                    _ => return None,
                };
                let hwmon = std::fs::read_dir(dev.join("hwmon")).ok().and_then(|mut r| r.find_map(|e| e.ok())).map(|e| e.path());
                let pci = std::fs::canonicalize(&dev).ok()?.file_name()?.to_string_lossy().into_owned();
                let name = namer.pci_name(&dev).unwrap_or_else(|| if amd { "AMD GPU" } else { "Intel GPU" }.into());
                let mut g = SysfsGpu { card: card.clone(), pci, name, amd, dev, hwmon, od_boot: None };
                g.od_boot = g.od();
                Some(g)
            })
            .collect()
    }

    fn hw(&self, f: &str) -> Option<std::path::PathBuf> {
        self.hwmon.as_ref().map(|h| h.join(f)).filter(|p| p.exists())
    }

    fn read_num(p: &std::path::Path) -> Option<i64> {
        std::fs::read_to_string(p).ok()?.trim().parse().ok()
    }

    fn od(&self) -> Option<AmdOd> {
        if !self.amd {
            return None;
        }
        let t = std::fs::read_to_string(self.dev.join("pp_od_clk_voltage")).ok()?;
        let od = parse_od(&t);
        (od != AmdOd::default()).then_some(od)
    }

    fn curve_file(&self) -> std::path::PathBuf {
        self.dev.join("gpu_od/fan_ctrl/fan_curve")
    }

    /// Overdrive edits: the driver wants manual performance level while the
    /// table is edited; the old level is put back after the commit.
    fn od_write(&self, cmds: &[String]) -> Result<(), String> {
        let lvl = self.dev.join("power_dpm_force_performance_level");
        let old = std::fs::read_to_string(&lvl).unwrap_or_else(|_| "auto".into());
        let old = old.trim();
        if old != "manual" {
            write_sys(&lvl, "manual\n")?;
        }
        let od = self.dev.join("pp_od_clk_voltage");
        let mut res = Ok(());
        for c in cmds.iter().map(String::as_str).chain(["c"]) {
            res = write_sys(&od, &format!("{c}\n"));
            if res.is_err() {
                break;
            }
        }
        if old != "manual" {
            let _ = write_sys(&lvl, &format!("{old}\n"));
        }
        res
    }
}

#[cfg(target_os = "linux")]
impl Backend for SysfsGpu {
    fn caps(&mut self) -> Caps {
        let key = format!("{}:{}", if self.amd { "amd" } else { "intel" }, self.card);
        let mut c = Caps { key, pci: self.pci.clone(), name: self.name.clone(), ..Default::default() };
        let w = |uw: i64| ((uw.max(0) as u64 + 500_000) / 1_000_000) as u32;
        let (file, min, max, def) = if self.amd {
            ("power1_cap", "power1_cap_min", "power1_cap_max", "power1_cap_default")
        } else {
            // i915/xe: no minimum file; the rated maximum is the default.
            ("power1_max", "", "power1_rated_max", "power1_rated_max")
        };
        if let Some(cur) = self.hw(file).and_then(|p| Self::read_num(&p)) {
            let lo = if min.is_empty() { Some(1_000_000) } else { self.hw(min).and_then(|p| Self::read_num(&p)) };
            let hi = self.hw(max).and_then(|p| Self::read_num(&p));
            if let (Some(lo), Some(hi)) = (lo, hi)
                && hi > lo
            {
                let d = self.hw(def).and_then(|p| Self::read_num(&p)).unwrap_or(hi);
                c.power = Some(Range { min: w(lo).max(1), max: w(hi), cur: w(cur), default: w(d) });
            }
        }
        if let Some(od) = self.od() {
            let boot = self.od_boot.clone().unwrap_or_default();
            c.clock = od.sclk_max.map(|r| (r.min, r.max));
            // AMD reads its top clock back: "capped" when below the boot value.
            c.clock_now = od.sclk_max.map(|r| (Some(r.cur) != boot.sclk_max.map(|b| b.default)).then_some(r.cur));
            c.gpc_offset = od.sclk_offset;
            c.mem_max = od.mclk_max.map(|r| Range { default: boot.mclk_max.map_or(r.cur, |b| b.default), ..r });
        }
        if self.amd {
            if let Some(hw) = std::fs::read_to_string(self.curve_file()).ok().and_then(|t| parse_fan_curve(&t)) {
                c.hw_curve = Some(hw);
                c.fans = 1;
                c.fan_range = hw.pct;
            } else if self.hw("pwm1").is_some() && self.hw("pwm1_enable").is_some() {
                c.fans = 1;
                c.fan_range = (0, 100);
            }
        }
        c.temp = self.temp();
        // Junction/hotspot critical temperature, else the edge one.
        c.slowdown = self.hw("temp2_crit").or_else(|| self.hw("temp1_crit")).and_then(|p| Self::read_num(&p)).map(|m| (m / 1000) as i32).filter(|t| (60..=130).contains(t));
        c
    }

    fn temp(&mut self) -> Option<i32> {
        // amdgpu: temp2 = junction (hotspot), which its fan curve uses too.
        let label = self.hw("temp2_label").and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let f = if label.trim() == "junction" { "temp2_input" } else { "temp1_input" };
        self.hw(f).and_then(|p| Self::read_num(&p)).map(|m| (m / 1000) as i32).filter(|t| (-40..150).contains(t))
    }

    fn set_power(&mut self, w: u32) -> Result<(), String> {
        let f = self.hw(if self.amd { "power1_cap" } else { "power1_max" }).ok_or("no power cap file")?;
        write_sys(&f, &format!("{}\n", w as u64 * 1_000_000))
    }

    fn set_clocks(&mut self, c: &Caps, t: &Tune) -> Vec<Result<String, String>> {
        let none = t.gpc_offset.is_none() && t.clock_cap.is_none() && t.mem_max.is_none();
        let mut out = Vec::new();
        if t.mem_offset.is_some() {
            out.push(Err("memory clock offset: NVIDIA only (AMD sets a maximum)".into()));
        }
        let Some(od) = self.od() else {
            if !none {
                out.push(Err(if self.amd {
                    "clocks: overdrive is off; boot with amdgpu.ppfeaturemask=0xffffffff to allow it".into()
                } else {
                    "clocks: not adjustable on Intel GPUs here".into()
                }));
            }
            return out;
        };
        // Start from the driver's defaults, then set what's wanted.
        let mut cmds = vec!["r".to_string()];
        let mut msgs = Vec::new();
        let mut errs = Vec::new();
        match (od.sclk_offset, t.gpc_offset) {
            (Some(r), Some(v)) => match within("GPU clock offset", v, (r.min, r.max), " MHz") {
                Ok(v) => {
                    cmds.push(format!("s {v}"));
                    msgs.push(format!("GPU clock offset {v:+} MHz"));
                }
                Err(e) => errs.push(e),
            },
            (None, Some(_)) => errs.push("GPU clock offset: not on this GPU (it sets a top clock)".into()),
            _ => {}
        }
        match (c.clock, t.clock_cap) {
            (Some(r), Some(v)) => match within("GPU clock top", v, r, " MHz") {
                Ok(v) => {
                    cmds.push(format!("s 1 {v}"));
                    msgs.push(format!("GPU clock top {v} MHz"));
                }
                Err(e) => errs.push(e),
            },
            (None, Some(_)) => errs.push("GPU clock top: not on this GPU (it uses an offset)".into()),
            _ => {}
        }
        match (od.mclk_max, t.mem_max) {
            (Some(r), Some(v)) => match within("memory clock top", v, (r.min, r.max), " MHz") {
                Ok(v) => {
                    cmds.push(format!("m 1 {v}"));
                    msgs.push(format!("memory clock top {v} MHz"));
                }
                Err(e) => errs.push(e),
            },
            (None, Some(_)) => errs.push("memory clock top: not adjustable on this GPU".into()),
            _ => {}
        }
        out.extend(errs.into_iter().map(Err));
        let r = self.od_write(&cmds);
        out.push(match r {
            Ok(()) if msgs.is_empty() => Ok("clocks: driver defaults".into()),
            Ok(()) => Ok(msgs.join(", ")),
            Err(e) => Err(format!("clocks: {e}")),
        });
        out
    }

    fn set_fan(&mut self, pct: Option<u32>) -> Result<(), String> {
        if !self.amd {
            return match pct {
                None => Ok(()),
                Some(_) => Err("fan control: not on Intel GPUs".into()),
            };
        }
        let (Some(en), Some(pwm)) = (self.hw("pwm1_enable"), self.hw("pwm1")) else {
            return match pct {
                None => Ok(()),
                Some(_) => Err("fan control: no pwm1 on this GPU".into()),
            };
        };
        match pct {
            // 2 = automatic (the firmware's curve).
            None => write_sys(&en, "2\n"),
            Some(p) => {
                write_sys(&en, "1\n")?;
                write_sys(&pwm, &format!("{}\n", (p.min(100) * 255 + 50) / 100))
            }
        }
    }

    fn set_hw_curve(&mut self, curve: Option<&[(i32, u32)]>) -> Result<(), String> {
        let f = self.curve_file();
        let hw = std::fs::read_to_string(&f).ok().and_then(|t| parse_fan_curve(&t)).ok_or("this GPU has no fan curve of its own")?;
        match curve {
            None => {
                write_sys(&f, "r\n")?;
                write_sys(&f, "c\n")
            }
            Some(pts) => {
                let pts = if pts.len() == hw.points { pts.to_vec() } else { resample(pts, &hw) };
                for (i, (t, p)) in pts.iter().enumerate() {
                    let t = within("fan curve temperature", *t, hw.temp, " °C")?;
                    let p = within("fan curve speed", *p, hw.pct, " %")?;
                    write_sys(&f, &format!("{i} {t} {p}\n"))?;
                }
                write_sys(&f, "c\n")
            }
        }
    }
}

/// The tuning in effect, for the GPU panel: GPUs opened once, read every 5 s.
#[derive(Default)]
pub struct Live {
    gpus: Option<Vec<Box<dyn Backend>>>,
    caps: Vec<Caps>,
    next: Option<std::time::Instant>,
}

impl Live {
    pub fn refresh(&mut self, force: bool) {
        let now = Instant::now();
        if !force && self.next.is_some_and(|n| now < n) {
            return;
        }
        self.next = Some(now + Duration::from_secs(5));
        let gpus = self.gpus.get_or_insert_with(|| backends().0);
        self.caps = gpus.iter_mut().map(|g| g.caps()).collect();
    }

    /// Fill the GPU panel's tuning fields.
    pub fn fill(&self, views: &mut [crate::gpustats::GpuView]) {
        for v in views.iter_mut() {
            let Some(c) = self.caps.iter().find(|c| c.key.eq_ignore_ascii_case(&v.key)) else { continue };
            v.gpc_offset = c.gpc_offset.map(|r| r.cur);
            v.mem_offset = c.mem_offset.map(|r| r.cur);
            v.mem_top = c.mem_max.map(|r| r.cur);
            v.clock_cap = if c.clock.is_some() { c.clock_now } else { None };
        }
    }
}

/// Every GPU that can be tuned.
pub fn backends() -> (Vec<Box<dyn Backend>>, Vec<String>) {
    let mut out: Vec<Box<dyn Backend>> = Vec::new();
    let mut notes = Vec::new();
    match Nvml::open() {
        Ok(nv) => out.extend(nv.gpus().into_iter().map(|g| Box::new(g) as Box<dyn Backend>)),
        Err(e) => notes.push(e),
    }
    #[cfg(target_os = "freebsd")]
    {
        let (gpus, note) = crate::amddrm::AmdTune::all();
        out.extend(gpus.into_iter().map(|g| Box::new(g) as Box<dyn Backend>));
        // First: the window shows only one note, and this is the useful one.
        note.into_iter().for_each(|n| notes.insert(0, n));
    }
    #[cfg(target_os = "linux")]
    out.extend(SysfsGpu::all().into_iter().map(|g| Box::new(g) as Box<dyn Backend>));
    (out, notes)
}

// --------------------------------------------------------- command line --

fn fmt_caps(c: &Caps) -> String {
    use std::fmt::Write;
    let mut s = format!("{}  ({})\n", c.name, c.pci);
    let na = "not adjustable";
    match c.power {
        Some(p) => writeln!(s, "  power limit      {} W  (range {}-{} W, default {} W)", p.cur, p.min, p.max, p.default),
        None => writeln!(s, "  power limit      {na}"),
    }
    .ok();
    for (label, r) in [("GPU clock offset", c.gpc_offset), ("memory offset", c.mem_offset)] {
        match r {
            Some(r) => writeln!(s, "  {label:<16} {:+} MHz  (range {:+} to {:+} MHz)", r.cur, r.min, r.max),
            None => writeln!(s, "  {label:<16} {na}"),
        }
        .ok();
    }
    match c.clock {
        Some((lo, hi)) => {
            let now = c.clock_now.map(|n| n.map_or(", now none".into(), |n| format!(", now {n} MHz"))).unwrap_or_default();
            writeln!(s, "  GPU clock cap    settable {lo}-{hi} MHz{now}")
        }
        None => writeln!(s, "  GPU clock cap    {na}"),
    }
    .ok();
    if let Some(m) = c.mem_max {
        writeln!(s, "  memory top       {} MHz  (range {}-{} MHz, default {} MHz)", m.cur, m.min, m.max, m.default).ok();
    }
    if let Some(h) = c.hw_curve {
        writeln!(s, "  fan curve        the GPU's own: {} points, {}-{} °C, {}-{} %", h.points, h.temp.0, h.temp.1, h.pct.0, h.pct.1).ok();
    } else if c.fans > 0 {
        writeln!(s, "  fans             {} (settable {}-{} %)", c.fans, c.fan_range.0, c.fan_range.1).ok();
    } else {
        writeln!(s, "  fans             {na}").ok();
    }
    if let Some(t) = c.temp {
        writeln!(s, "  temperature      {t} °C{}", c.slowdown.map(|x| format!(" (slows down at {x} °C)")).unwrap_or_default()).ok();
    }
    if let Some(w) = c.watts {
        writeln!(s, "  power now        {w} W").ok();
    }
    for l in c.note.iter().flat_map(|n| n.lines()) {
        writeln!(s, "  {l}").ok();
    }
    s
}

/// `--gpu-status`: what can be tuned, and the saved boot settings.
pub fn print_status() -> i32 {
    let (mut gpus, notes) = backends();
    for n in notes {
        eprintln!("oryn: {n}");
    }
    if gpus.is_empty() {
        eprintln!("oryn: no GPU with tunable settings found");
        return 1;
    }
    for g in gpus.iter_mut() {
        print!("{}", fmt_caps(&g.caps()));
    }
    match load_config() {
        Ok(t) if t.is_empty() => println!("\nno boot settings ({})", config_path().display()),
        Ok(t) => println!("\nboot settings ({}):\n{}", config_path().display(), render_config(&t).trim_end()),
        Err(e) => println!("\nboot settings: {e}"),
    }
    0
}

/// `--gpu-apply` / `--gpu-reset`: apply the saved settings (or defaults) once.
/// A fan curve or fixed speed is not set here: nothing would watch it.
pub fn apply_once(reset: bool) -> i32 {
    if !crate::nvapi::is_root() {
        eprintln!("oryn: changing GPU settings needs root");
        return 1;
    }
    let tunes = if reset {
        Vec::new()
    } else {
        match load_config() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("oryn: {e}");
                return 1;
            }
        }
    };
    let (mut gpus, _) = backends();
    let mut rc = 0;
    for g in gpus.iter_mut() {
        let c = g.caps();
        let mut t = match tunes.iter().find(|t| t.pci == c.pci) {
            Some(t) if !t.name.is_empty() && t.name != c.name => {
                eprintln!("{} ({}): saved for {:?}, skipped (different card)", c.name, c.pci, t.name);
                continue;
            }
            Some(t) => t.clone(),
            None if reset => Tune::new(&c.pci, &c.name),
            None => continue,
        };
        if t.fan != Fan::Auto && c.hw_curve.is_none() {
            eprintln!("{} ({}): fan {}: needs `oryn --gpu-daemon`; fans left automatic", c.name, c.pci, if matches!(t.fan, Fan::Curve(_)) { "curve" } else { "speed" });
            t.fan = Fan::Auto;
        }
        for r in apply(g.as_mut(), &t) {
            match r {
                Ok(m) => println!("{} ({}): {m}", c.name, c.pci),
                Err(e) => {
                    eprintln!("{} ({}): {e}", c.name, c.pci);
                    rc = 1;
                }
            }
        }
    }
    rc
}

/// The running daemon writes its pid here, so the TUI can tell it to reload.
const PID_FILE: &str = "/var/run/oryn-gpu.pid";

/// The pid of a running `oryn --gpu-daemon`, if any.
pub fn daemon_pid() -> Option<libc::pid_t> {
    let pid: libc::pid_t = std::fs::read_to_string(PID_FILE).ok()?.trim().parse().ok()?;
    // SAFETY: signal 0 only checks that the process exists.
    (pid > 1 && unsafe { libc::kill(pid, 0) } == 0).then_some(pid)
}

fn write_pid() -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::remove_file(PID_FILE);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(PID_FILE)
        .map_err(|e| format!("{PID_FILE}: {e}"))?;
    writeln!(f, "{}", std::process::id()).map_err(|e| e.to_string())
}

static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RELOAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_signal(sig: libc::c_int) {
    if sig == libc::SIGHUP {
        RELOAD.store(true, std::sync::atomic::Ordering::SeqCst);
    } else {
        STOP.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// `--gpu-daemon`: apply the saved settings, then run fan curves until
/// SIGTERM/SIGINT (fans back to automatic); SIGHUP re-reads the settings.
pub fn daemon() -> i32 {
    if !crate::nvapi::is_root() {
        eprintln!("oryn: the GPU daemon needs root");
        return 1;
    }
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only stores to atomics.
        unsafe { libc::signal(s, on_signal as *const () as libc::sighandler_t) };
    }
    let log = |m: &str| eprintln!("oryn-gpu: {m}");
    if let Some(pid) = daemon_pid() {
        log(&format!("already running (pid {pid})"));
        return 1;
    }
    if let Err(e) = write_pid() {
        log(&e);
    }
    // At boot the GPU driver may not be ready yet: wait up to a minute.
    let (mut gpus, mut notes) = backends();
    for _ in 0..30 {
        if !gpus.is_empty() || STOP.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        (gpus, notes) = backends();
    }
    for n in notes {
        log(&n);
    }
    if gpus.is_empty() {
        log("no GPU with tunable settings found");
    }
    let mut ctls: Vec<Option<FanCtl>> = Vec::new();
    let load = |gpus: &mut Vec<Box<dyn Backend>>, ctls: &mut Vec<Option<FanCtl>>| {
        let tunes = load_config().unwrap_or_else(|e| {
            log(&format!("{e}; using defaults"));
            Vec::new()
        });
        for (i, g) in gpus.iter_mut().enumerate() {
            if let Some(Some(old)) = ctls.get_mut(i) {
                old.release(g.as_mut());
            }
            let c = g.caps();
            let t = match tunes.iter().find(|t| t.pci == c.pci) {
                Some(t) if !t.name.is_empty() && t.name != c.name => {
                    log(&format!("{} ({}): saved for {:?}, skipped", c.name, c.pci, t.name));
                    Tune::new(&c.pci, &c.name)
                }
                Some(t) => t.clone(),
                None => Tune::new(&c.pci, &c.name),
            };
            let mut stat = t.clone();
            stat.fan = Fan::Auto;
            for r in apply(g.as_mut(), &stat) {
                match r {
                    Ok(m) => log(&format!("{} ({}): {m}", c.name, c.pci)),
                    Err(e) => log(&format!("{} ({}): {e}", c.name, c.pci)),
                }
            }
            // The GPU runs its own curve (AMD RDNA3+): set it once, no loop.
            let ctl = if c.hw_curve.is_some() {
                let mut f = Tune::new(&c.pci, &c.name);
                f.fan = t.fan.clone();
                f.power_w = c.power.map(|p| p.cur);
                if let Some(Err(e)) = apply(g.as_mut(), &f).pop() {
                    log(&format!("{} ({}): {e}", c.name, c.pci));
                }
                None
            } else {
                (t.fan != Fan::Auto && c.fans > 0).then(|| FanCtl::new(t.fan.clone(), &c))
            };
            if i < ctls.len() {
                ctls[i] = ctl;
            } else {
                ctls.push(ctl);
            }
        }
    };
    load(&mut gpus, &mut ctls);
    let mut last_log = Instant::now() - Duration::from_secs(60);
    while !STOP.load(std::sync::atomic::Ordering::SeqCst) {
        if RELOAD.swap(false, std::sync::atomic::Ordering::SeqCst) {
            log("reloading settings");
            load(&mut gpus, &mut ctls);
        }
        for (g, ctl) in gpus.iter_mut().zip(ctls.iter_mut()) {
            if let Some(ctl) = ctl
                && let Some(m) = ctl.step(g.as_mut())
                && (m.contains("automatic") || m.contains("failed") || last_log.elapsed() >= Duration::from_secs(60))
            {
                log(&m);
                last_log = Instant::now();
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    for (g, ctl) in gpus.iter_mut().zip(ctls.iter_mut()) {
        if let Some(ctl) = ctl
            && let Some(e) = ctl.release(g.as_mut())
        {
            log(&format!("giving the fans back failed: {e}"));
        }
    }
    let _ = std::fs::remove_file(PID_FILE);
    log("stopped; fans automatic");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_layouts_match_nvml_h() {
        assert_eq!(std::mem::size_of::<ClockOffset>(), 24);
        assert_eq!(CLOCK_OFFSET_V1, 24 | (1 << 24));
        assert_eq!(std::mem::size_of::<PciInfo>(), 16 + 5 * 4 + 32);
    }

    #[test]
    fn amd_overdrive_formats() {
        // RDNA3 (smu13): top clock levels.
        let r3 = "OD_SCLK:\n0: 500Mhz\n1: 2900Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1250MHz\nOD_VDDGFX_OFFSET:\n0mV\nOD_RANGE:\nSCLK:     500Mhz       3150Mhz\nMCLK:      97Mhz       1500Mhz\n";
        let od = parse_od(r3);
        assert_eq!(od.sclk_max, Some(Range { min: 500, max: 3150, cur: 2900, default: 2900 }));
        assert_eq!(od.mclk_max.map(|r| (r.min, r.max, r.cur)), Some((97, 1500, 1250)));
        assert_eq!(od.sclk_offset, None);
        // RDNA4 (smu14): an offset.
        let r4 = "OD_SCLK_OFFSET:\n-50Mhz\nOD_MCLK:\n0: 97Mhz\n1: 1258MHz\nOD_RANGE:\nSCLK_OFFSET:    -500Mhz       1000Mhz\nMCLK:      97Mhz       1500Mhz\n";
        let od = parse_od(r4);
        assert_eq!(od.sclk_offset, Some(Range { min: -500, max: 1000, cur: -50, default: 0 }));
        assert_eq!(od.sclk_max, None);
        assert_eq!(parse_od(""), AmdOd::default());
        let fc = "OD_FAN_CURVE:\n0: 0C 0%\n1: 0C 0%\n2: 0C 0%\n3: 0C 0%\n4: 0C 0%\nOD_RANGE:\nFAN_CURVE(hotspot temp): 25C 100C\nFAN_CURVE(fan speed): 15% 100%\n";
        let hw = parse_fan_curve(fc).unwrap();
        assert_eq!(hw, HwCurve { points: 5, temp: (25, 100), pct: (15, 100) });
        let pts = resample(&DEFAULT_CURVE, &hw);
        assert_eq!(pts.len(), 5);
        assert_eq!(pts.first(), Some(&(40, 30)));
        assert_eq!(pts.last(), Some(&(83, 100)));
        assert!(pts.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 >= w[0].1));
    }

    #[test]
    fn curve_interpolates_and_clamps() {
        let c = vec![(40, 30), (60, 50), (80, 100)];
        assert_eq!(curve_pct(&c, 20), 30);
        assert_eq!(curve_pct(&c, 40), 30);
        assert_eq!(curve_pct(&c, 50), 40);
        assert_eq!(curve_pct(&c, 70), 75);
        assert_eq!(curve_pct(&c, 95), 100);
    }

    #[test]
    fn bad_curves_are_refused() {
        assert!(check_curve(vec![(50, 40)]).is_err());
        assert!(check_curve(vec![(50, 60), (70, 40)]).is_err(), "slower when hotter");
        assert!(check_curve(vec![(50, 40), (50, 60)]).is_err());
        assert!(check_curve(vec![(50, 40), (70, 140)]).is_err());
        assert_eq!(check_curve(vec![(70, 80), (40, 30)]).unwrap(), vec![(40, 30), (70, 80)]);
    }

    #[test]
    fn config_round_trip() {
        let mut a = Tune::new("00000000:01:00.0", "NVIDIA GeForce RTX 5080");
        a.power_w = Some(300);
        a.gpc_offset = Some(150);
        a.mem_offset = Some(-200);
        a.clock_cap = Some(2600);
        a.fan = Fan::Curve(DEFAULT_CURVE.to_vec());
        let mut b = Tune::new("00000000:02:00.0", "x");
        b.fan = Fan::Fixed(55);
        let text = render_config(&[a.clone(), b.clone(), Tune::new("00000000:03:00.0", "idle")]);
        let back = parse_config(&text).unwrap();
        assert_eq!(back, vec![a, b], "defaults aren't saved");
        assert!(parse_config("{\"gpus\":[{\"pci\":\"x\",\"fan\":{\"mode\":\"curve\",\"curve\":[[60,80],[70,20]]}}]}").is_err());
        assert!(parse_config("{}").is_err());
    }

    /// A fake GPU recording what was set.
    #[derive(Default)]
    struct Fake {
        temp: Option<i32>,
        set: Vec<String>,
        fail_fan: bool,
    }

    impl Backend for Fake {
        fn caps(&mut self) -> Caps {
            Caps {
                pci: "p".into(),
                name: "fake".into(),
                power: Some(Range { min: 250, max: 396, cur: 360, default: 360 }),
                gpc_offset: Some(Range { min: -1000, max: 1000, cur: 0, default: 0 }),
                mem_offset: None,
                mem_max: None,
                clock: Some((210, 3000)),
                clock_now: None,
                key: "nv:p".into(),
                hw_curve: None,
                fans: 2,
                fan_range: (30, 100),
                temp: self.temp,
                slowdown: Some(90),
                ..Default::default()
            }
        }
        fn temp(&mut self) -> Option<i32> {
            self.temp
        }
        fn set_power(&mut self, w: u32) -> Result<(), String> {
            self.set.push(format!("power {w}"));
            Ok(())
        }
        fn set_clocks(&mut self, c: &Caps, t: &Tune) -> Vec<Result<String, String>> {
            let mut out = Vec::new();
            if let Some(r) = c.gpc_offset {
                let v = t.gpc_offset.unwrap_or(0);
                out.push(within("GPU clock offset", v, (r.min, r.max), " MHz").map(|v| {
                    self.set.push(format!("gpc {v}"));
                    String::new()
                }));
            }
            if t.mem_offset.is_some() && c.mem_offset.is_none() {
                out.push(Err("memory clock offset: not supported".into()));
            }
            if let Some(r) = c.clock {
                match t.clock_cap {
                    Some(v) => out.push(within("cap", v, r, " MHz").map(|v| {
                        self.set.push(format!("cap Some({v})"));
                        String::new()
                    })),
                    None => self.set.push("cap None".into()),
                }
            }
            out
        }
        fn set_fan(&mut self, p: Option<u32>) -> Result<(), String> {
            if self.fail_fan && p.is_some() {
                return Err("boom".into());
            }
            self.set.push(format!("fan {p:?}"));
            Ok(())
        }
    }

    #[test]
    fn apply_checks_ranges_and_sends_defaults() {
        let mut g = Fake { temp: Some(50), ..Default::default() };
        let mut t = Tune::new("p", "fake");
        t.power_w = Some(500);
        t.mem_offset = Some(100);
        let r = apply(&mut g, &t);
        assert!(r[0].as_ref().is_err_and(|e| e.contains("250-396")), "{r:?}");
        assert!(r.iter().any(|x| x.as_ref().is_err_and(|e| e.contains("memory"))));
        assert_eq!(g.set, ["gpc 0", "cap None", "fan None"], "nothing out of range was sent");
        let mut g = Fake { temp: Some(50), ..Default::default() };
        t.power_w = Some(300);
        t.mem_offset = None;
        t.clock_cap = Some(2500);
        t.fan = Fan::Fixed(10);
        let r = apply(&mut g, &t);
        assert!(r.last().unwrap().is_err(), "10 % is below the card's 30 % floor");
        assert_eq!(g.set, ["power 300", "gpc 0", "cap Some(2500)"]);
    }

    #[test]
    fn fan_control_is_safe() {
        let mut g = Fake { temp: Some(60), ..Default::default() };
        let c = g.caps();
        let mut f = FanCtl::new(Fan::Curve(vec![(40, 30), (80, 70)]), &c);
        assert_eq!(f.step(&mut g).as_deref(), Some("fans 50 % at 60 °C"));
        // Small drop: hysteresis keeps the speed.
        g.temp = Some(58);
        assert_eq!(f.step(&mut g), None);
        g.temp = Some(55);
        assert!(f.step(&mut g).unwrap().starts_with("fans 45 %"));
        // Near slowdown (90 - 5): full speed whatever the curve says.
        g.temp = Some(86);
        assert!(f.step(&mut g).unwrap().starts_with("fans 100 %"));
        // Lost temperature: after 3 misses the driver gets the fans back.
        g.temp = None;
        assert_eq!(f.step(&mut g), None);
        assert_eq!(f.step(&mut g), None);
        assert!(f.step(&mut g).unwrap().contains("automatic"));
        assert_eq!(g.set.last().unwrap(), "fan None");
        assert!(!f.active);
        // A failing set: fans back to automatic straight away.
        let mut g = Fake { temp: Some(60), fail_fan: true, ..Default::default() };
        let mut f = FanCtl::new(Fan::Fixed(50), &c);
        assert!(f.step(&mut g).unwrap().contains("failed"));
        assert!(!f.active);
    }
}

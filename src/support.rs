//! `oryn --report`: everything needed to find out why something is missing,
//! in one text file to attach to a bug report.
//!
//! Oryn's own checks (`--list`, `--gpu-info`…) run as child processes with a
//! time limit, so one that hangs or crashes becomes a line in the report
//! instead of ending it. Left out on purpose: running programs, network
//! addresses and serial numbers. The user, host and home directory names are
//! replaced wherever they appear (see [`Private`]). Nothing is sent anywhere.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::cmd::output_within;

/// Kernel modules and messages that matter to what Oryn reads.
const DRIVERS: [&str; 16] = [
    "amdgpu", "radeon", "i915", "xe", "nouveau", "nvidia", "drm", "coretemp", "amdtemp", "k10temp", "zenpower",
    "drivetemp", "spd5118", "jc42", "cpuctl", "amdsmn",
];
/// Kernel messages kept, from the end.
const KERNEL_LINES: usize = 60;

/// What the hints are based on.
#[derive(Default)]
struct Facts {
    root: bool,
    /// PCI vendor IDs of the display controllers.
    gpus: Vec<u16>,
    /// Names from kldstat or /proc/modules.
    modules: Vec<String>,
    /// Built into the Linux kernel or loaded: the driver is bound to a card.
    amd_bound: bool,
    /// Render nodes in /dev/dri, and those this user may open.
    nodes: usize,
    open_nodes: usize,
    has_smartctl: bool,
    has_nvidia_smi: bool,
    cpu_temp: bool,
    /// Sensors `--list` marks as readable by root only.
    need_root: usize,
}

/// Likely causes in plain words.
fn hints(f: &Facts) -> Vec<String> {
    let freebsd = cfg!(target_os = "freebsd");
    let loaded = |m: &str| f.modules.iter().any(|x| x == m || x == &format!("{m}.ko"));
    let mut out = Vec::new();
    if f.root {
        out.push("This report ran as root. If you normally start Oryn without root, make one that way too: what it may read differs.".into());
    }
    if f.gpus.contains(&0x1002) {
        if !(f.amd_bound || loaded("amdgpu")) {
            out.push(if loaded("radeon") || loaded("radeonkms") {
                "AMD GPU: driven by the older `radeon` driver; Oryn reads GPUs through `amdgpu`.".into()
            } else if freebsd {
                "AMD GPU: the `amdgpu` driver isn't loaded (package drm-kmod, then `kldload amdgpu`).".into()
            } else {
                "AMD GPU: the `amdgpu` driver isn't loaded.".into()
            });
        } else if freebsd && f.nodes > f.open_nodes {
            out.push("AMD GPU: this user may not open /dev/dri, so its readings are missing. As root: `pw groupmod video -m <user>`, then log out and back in.".into());
        }
    }
    if f.gpus.contains(&0x10de) && !f.has_nvidia_smi {
        out.push("NVIDIA GPU: `nvidia-smi` wasn't found; it comes with NVIDIA's driver.".into());
    }
    if f.need_root > 0 && !f.root {
        out.push(format!("{} sensor(s) can only be read by root (`needs root` below): start Oryn with `sudo oryn` to see them.", f.need_root));
    }
    if !f.cpu_temp {
        out.push(
            if freebsd {
                "CPU: no temperature. Load `amdtemp` (AMD) or `coretemp` (Intel)."
            } else {
                "CPU: no temperature. Load `k10temp` (AMD) or `coretemp` (Intel)."
            }
            .into(),
        );
    }
    if !f.has_smartctl {
        out.push("Drives: `smartctl` wasn't found (package smartmontools); some drive temperatures need it.".into());
    }
    out
}

/// Names that identify the person or the machine, and what replaces them.
struct Private(Vec<(String, &'static str)>);

impl Private {
    fn new() -> Self {
        let env = |k: &str| std::env::var(k).ok();
        let mut names = Vec::new();
        // The home directory first: it usually contains the user name.
        for h in [env("HOME"), env("USERPROFILE")].into_iter().flatten() {
            if h.len() > 1 && h != "/root" {
                names.push((h, "<home>"));
            }
        }
        for u in [env("USER"), env("LOGNAME"), env("SUDO_USER"), env("DOAS_USER"), env("USERNAME")].into_iter().flatten() {
            names.push((u, "<user>"));
        }
        if let Some(h) = sysinfo::System::host_name() {
            if let Some((short, _)) = h.split_once('.') {
                let short = short.to_string();
                names.push((h, "<host>"));
                names.push((short, "<host>"));
            } else {
                names.push((h, "<host>"));
            }
        }
        // System accounts and generic host names say nothing about anyone,
        // and replacing them would garble the report.
        names.retain(|(n, _)| !n.is_empty() && !["root", "wheel", "video", "localhost", "freebsd", "linux"].contains(&n.as_str()));
        Private(names)
    }

    fn clean(&self, text: &str) -> String {
        let mut t = text.to_string();
        for (name, with) in &self.0 {
            t = replace_word(&t, name, with);
        }
        t.split_inclusive(char::is_whitespace).map(mask_ids).collect()
    }
}

/// Replace `name` where it stands on its own ("al", not the "al" in "total").
fn replace_word(text: &str, name: &str, with: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (i, _) in text.match_indices(name) {
        if i < from {
            continue;
        }
        let before = text[..i].chars().next_back().is_some_and(word) && name.starts_with(word);
        let after = text[i + name.len()..].chars().next().is_some_and(word) && name.ends_with(word);
        if !before && !after {
            out.push_str(&text[from..i]);
            out.push_str(with);
            from = i + name.len();
        }
    }
    out.push_str(&text[from..]);
    out
}

/// Hide a UUID (NVIDIA prints "GPU-1b2c…") or a MAC address in one word.
fn mask_ids(word: &str) -> String {
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    let core = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let id = core.strip_prefix("GPU-").unwrap_or(core);
    let parts: Vec<&str> = id.split('-').collect();
    let uuid = parts.len() == 5 && parts.iter().zip([8, 4, 4, 4, 12]).all(|(p, n)| hex(p, n));
    let octets: Vec<&str> = core.split(':').collect();
    let mac = octets.len() == 6 && octets.iter().all(|p| hex(p, 2));
    match (uuid, mac) {
        (true, _) => word.replace(core, "<uuid>"),
        (_, true) => word.replace(core, "<mac>"),
        _ => word.to_string(),
    }
}

fn section(out: &mut String, title: &str, body: &str) {
    let body = body.trim_end();
    let _ = write!(out, "\n== {title} ==\n{}\n", if body.is_empty() { "(nothing)" } else { body });
}

/// A command's output, or why there is none. Never an error: that is a finding.
fn run(program: impl AsRef<std::ffi::OsStr>, args: &[&str], secs: u64) -> String {
    let mut c = Command::new(&program);
    // Messages in English, so the report can be read by whoever gets it.
    c.args(args).env("LC_ALL", "C.UTF-8");
    let Some(o) = output_within(&mut c, Duration::from_secs(secs)) else {
        return format!("(couldn't be started, or took longer than {secs} s)\n");
    };
    let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
    let err = String::from_utf8_lossy(&o.stderr);
    if !err.trim().is_empty() {
        let _ = write!(t, "{}[messages]\n{}\n", if t.is_empty() || t.ends_with('\n') { "" } else { "\n" }, err.trim_end());
    }
    if !o.status.success() {
        let _ = writeln!(t, "[{}]", o.status);
    }
    t
}

fn in_path(program: &str) -> Option<PathBuf> {
    // sbin holds smartctl and isn't in every user's PATH.
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/local/sbin", "/usr/sbin", "/sbin"].map(PathBuf::from))
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

/// Lines of `text` that mention one of the drivers.
fn about_drivers(text: &str) -> Vec<&str> {
    let word = |c: char| c.is_ascii_alphanumeric();
    text.lines()
        .filter(|l| {
            let l = l.to_ascii_lowercase();
            // "xe" and "drm" only at the start of a word ("xenon" is fine to
            // keep, "fixed" is not).
            l.contains("nvrm")
                || DRIVERS.iter().any(|d| {
                    l.match_indices(d).any(|(i, _)| {
                        let end = l[i + d.len()..].chars().next();
                        !l[..i].chars().next_back().is_some_and(word) && (d.len() > 2 || !end.is_some_and(word))
                    })
                })
        })
        .collect()
}

fn may_open(p: &Path) -> bool {
    std::fs::File::options().read(true).write(true).open(p).is_ok()
}

/// The render nodes, and whether each can be opened.
fn render_nodes() -> Vec<(PathBuf, bool)> {
    let mut v: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD")))
        .collect();
    v.sort();
    v.into_iter().map(|p| { let ok = may_open(&p); (p, ok) }).collect()
}

#[cfg(target_os = "freebsd")]
fn system(f: &mut Facts, out: &mut String) {
    section(out, "System", &(run("freebsd-version", &["-kru"], 5) + &run("uname", &["-srm"], 5) + &run("sysctl", &["hw.model", "hw.ncpu", "hw.physmem"], 5)));
    f.gpus = crate::freebsd::display_vendors();
    let mut cards = String::new();
    for n in 0..16 {
        for key in ["%desc", "%pnpinfo"] {
            if let Some(v) = crate::freebsd::sysctl_str(&format!("dev.vgapci.{n}.{key}")) {
                let _ = writeln!(cards, "vgapci{n} {v}");
            }
        }
    }
    section(out, "Display controllers", &cards);
    let mods = run("kldstat", &[], 5);
    f.modules = mods.lines().filter_map(|l| l.split_whitespace().last()).map(str::to_string).collect();
    section(out, "Kernel modules", &about_drivers(&mods).join("\n"));
    section(
        out,
        "Driver settings",
        &["hw.amdgpu.ppfeaturemask", "hw.nvidiadrm.modeset", "hw.dri.0.name", "hw.dri.1.name", "dev.cpu.0.temperature", "dev.amdtemp.0.core0.sensor0"]
            .iter()
            .map(|k| {
                // -i: an unknown name prints nothing.
                let v = run("sysctl", &["-ni", k], 5);
                format!("{k}: {}", if v.trim().is_empty() { "not there" } else { v.trim() })
            })
            .collect::<Vec<_>>()
            .join("\n"),
    );
}

#[cfg(target_os = "linux")]
fn system(f: &mut Facts, out: &mut String) {
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
    let dirs = |p: &str| -> Vec<PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        v.sort();
        v
    };
    let os = read(Path::new("/etc/os-release"));
    let cpu = read(Path::new("/proc/cpuinfo"));
    let mut sys = run("uname", &["-srm"], 5);
    for l in os.lines().filter(|l| l.starts_with("PRETTY_NAME=")).chain(cpu.lines().find(|l| l.starts_with("model name"))) {
        let _ = writeln!(sys, "{l}");
    }
    section(out, "System", &sys);

    let mut cards = String::new();
    for d in dirs("/sys/bus/pci/devices") {
        if !read(&d.join("class")).starts_with("0x03") {
            continue;
        }
        let (vendor, device) = (read(&d.join("vendor")), read(&d.join("device")));
        let driver = std::fs::read_link(d.join("driver")).ok().and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned()));
        if let Ok(v) = u16::from_str_radix(vendor.trim().trim_start_matches("0x"), 16) {
            f.gpus.push(v);
        }
        f.amd_bound |= driver.as_deref() == Some("amdgpu");
        let _ = writeln!(
            cards,
            "{} vendor {} device {} driver {}",
            d.file_name().unwrap_or_default().to_string_lossy(),
            vendor.trim(),
            device.trim(),
            driver.as_deref().unwrap_or("none")
        );
    }
    section(out, "Display controllers", &cards);
    let mods = read(Path::new("/proc/modules"));
    f.modules = mods.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect();
    section(out, "Kernel modules", &about_drivers(&mods).iter().filter_map(|l| l.split_whitespace().next()).collect::<Vec<_>>().join("\n"));

    // Every channel as the kernel gives it, next to what `--list` makes of it.
    let mut hw = String::new();
    for d in dirs("/sys/class/hwmon") {
        let _ = writeln!(hw, "{} {}", d.file_name().unwrap_or_default().to_string_lossy(), read(&d.join("name")).trim());
        for p in dirs(&d.to_string_lossy()) {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if n.starts_with("temp") && (n.ends_with("_input") || n.ends_with("_label") || n.ends_with("_crit")) {
                let v = std::fs::read_to_string(&p).map(|s| s.trim().to_string()).unwrap_or_else(|e| format!("({e})"));
                let _ = writeln!(hw, "  {n:<14} {v}");
            }
        }
    }
    section(out, "Kernel sensors", &hw);
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn system(_: &mut Facts, out: &mut String) {
    section(out, "System", &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH));
}

/// Who runs it, and in which terminal.
fn session(root: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Root:     {}", if root { "yes" } else { "no" });
    #[cfg(unix)]
    let _ = writeln!(s, "Groups:   {}", run("id", &["-Gn"], 5).trim());
    for (what, k) in [("Terminal", "TERM"), ("Program", "TERM_PROGRAM"), ("Colors", "COLORTERM"), ("Language", "LANG"), ("Session", "XDG_SESSION_TYPE"), ("Desktop", "XDG_CURRENT_DESKTOP")] {
        if let Ok(v) = std::env::var(k) {
            let _ = writeln!(s, "{:<9} {v}", format!("{what}:"));
        }
    }
    if let Ok((w, h)) = crossterm::terminal::size() {
        let _ = writeln!(s, "Size:     {w} x {h}");
    }
    let mut own: Vec<String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
        .filter(|(k, _)| k.starts_with("ORYN_") || k.starts_with("TEMPMON_"))
        .map(|(k, v)| format!("{k}={}", v.to_string_lossy()))
        .collect();
    own.sort();
    for o in own {
        let _ = writeln!(s, "{o}");
    }
    s
}

fn is_root() -> bool {
    #[cfg(unix)]
    // SAFETY: geteuid has no arguments and can't fail.
    return unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    false
}

/// Collect everything. `step` is told what is being checked.
fn collect(step: &mut dyn FnMut(&str)) -> String {
    let mut f = Facts { root: is_root(), ..Default::default() };
    let mut body = String::new();
    step("system and drivers");
    section(&mut body, "Session", &session(f.root));
    system(&mut f, &mut body);

    let nodes = render_nodes();
    f.nodes = nodes.len();
    f.open_nodes = nodes.iter().filter(|(_, ok)| *ok).count();
    let mut dev = String::new();
    #[cfg(unix)]
    if Path::new("/dev/dri").exists() {
        dev += &run("ls", &["-lL", "/dev/dri/"], 5);
    }
    for (p, ok) in &nodes {
        let _ = writeln!(dev, "{}: {}", p.display(), if *ok { "can be opened" } else { "can NOT be opened by this user" });
    }
    section(&mut body, "Graphics devices (/dev/dri)", &dev);

    let mut tools = String::new();
    for (name, args, lines) in [
        ("smartctl", &["--version"][..], 1), // the rest is licence text
        ("nvidia-smi", &["--query-gpu=name,driver_version,pci.bus_id,temperature.gpu", "--format=csv"][..], 17),
    ] {
        let found = in_path(name);
        let _ = match &found {
            Some(p) => writeln!(tools, "{}\n  {}", p.display(), run(p, args, 10).lines().take(lines).collect::<Vec<_>>().join("\n  ")),
            None => writeln!(tools, "{name}: not found"),
        };
        match name {
            "smartctl" => f.has_smartctl = found.is_some(),
            _ => f.has_nvidia_smi = found.is_some(),
        }
    }
    section(&mut body, "Helper programs", &tools);

    // Oryn's own checks, each in its own process.
    match std::env::current_exe() {
        Ok(me) => {
            for (flag, what, secs) in [
                ("--list", "sensors", 60),
                ("--gpu-info", "GPU details", 20),
                ("--gpu-status", "GPU settings", 20),
                ("--ram-info", "memory details", 20),
            ] {
                step(what);
                let t = run(&me, &[flag], secs);
                if flag == "--list" {
                    f.need_root = t.lines().filter(|l| l.contains("[needs root]")).count();
                    f.cpu_temp = t.lines().any(|l| l.contains("°C  CPU"));
                }
                section(&mut body, &format!("oryn {flag}"), &t);
            }
        }
        Err(e) => section(&mut body, "Oryn's own checks", &format!("(can't find my own program file: {e})")),
    }

    #[cfg(unix)]
    {
        step("kernel messages");
        let log = run("dmesg", &[], 10);
        let lines = about_drivers(&log);
        let text = match lines.len() {
            // Linux often lets only root read them; say that, not "(nothing)".
            0 if log.contains("[messages]") => log.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"),
            n => lines[n.saturating_sub(KERNEL_LINES)..].join("\n"),
        };
        section(&mut body, "Kernel messages about graphics and sensors", &text);
    }

    let mut out = format!("Oryn {} troubleshooting report — {}\n", env!("CARGO_PKG_VERSION"), chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z"));
    let h = hints(&f);
    let h = if h.is_empty() { "Nothing obvious found.".into() } else { h.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n") };
    section(&mut out, "Hints", &h);
    out + &body
}

/// `oryn --report`: write the report, say where it is. The exit status.
pub fn report() -> i32 {
    use std::io::Write;
    println!("Collecting information (up to a minute)…");
    let text = collect(&mut |what| {
        println!("  {what}");
        let _ = std::io::stdout().flush();
    });
    match crate::report::write_new("oryn-report", "txt", &Private::new().clean(&text)) {
        Ok(p) => {
            println!(
                "\nReport: {}\n\nIt has your hardware, drivers and Oryn's readings. Running programs, network\n\
                 addresses and serial numbers aren't collected, and your user, host and home\n\
                 directory names are replaced. Please read it before you share it. Nothing was sent.",
                p.display()
            );
            0
        }
        Err(e) => {
            eprintln!("oryn: can't write the report: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_names_are_replaced_whole_words_only() {
        let p = Private(vec![("/home/al".into(), "<home>"), ("al".into(), "<user>"), ("box1".into(), "<host>")]);
        assert_eq!(p.clean("/home/al/oryn total al box1.lan box12 (al)"), "<home>/oryn total <user> <host>.lan box12 (<user>)");
        assert_eq!(p.clean("Groups: al wheel\n"), "Groups: <user> wheel\n");
    }

    #[test]
    fn uuids_and_macs_are_hidden_but_not_pci_addresses() {
        let p = Private(Vec::new());
        assert_eq!(
            p.clean("NVRM: GPU-1b2c3d4e-0000-1111-2222-0123456789ab, at 00000000:07:00.0\n"),
            "NVRM: <uuid>, at 00000000:07:00.0\n"
        );
        assert_eq!(p.clean("ether 58:9c:fc:00:11:22"), "ether <mac>");
    }

    #[test]
    fn driver_lines() {
        let log = "amdgpu 0000:07:00.0: ready\nda0: fixed drive\n[drm] Initialized\nNVRM: loading\nxe0: on pci\nxenon lamp\nusb hub\n";
        assert_eq!(about_drivers(log), ["amdgpu 0000:07:00.0: ready", "[drm] Initialized", "NVRM: loading"]);
    }

    #[test]
    fn hints_name_the_cause() {
        let ok = Facts { gpus: vec![0x1002, 0x10de], modules: vec!["amdgpu.ko".into(), "amdgpu".into()], nodes: 1, open_nodes: 1, has_smartctl: true, has_nvidia_smi: true, cpu_temp: true, ..Default::default() };
        assert!(hints(&ok).is_empty(), "{:?}", hints(&ok));
        let has = |f: Facts, s: &str| assert!(hints(&f).iter().any(|h| h.contains(s)), "{s}: {:?}", hints(&f));
        has(Facts { modules: Vec::new(), gpus: vec![0x1002], ..Default::default() }, "isn't loaded");
        has(Facts { modules: vec!["radeonkms.ko".into(), "radeon".into()], gpus: vec![0x1002], ..Default::default() }, "older `radeon`");
        has(Facts { gpus: vec![0x10de], ..Default::default() }, "nvidia-smi");
        has(Facts { root: true, ..Default::default() }, "ran as root");
        has(Facts { need_root: 8, ..Default::default() }, "8 sensor(s)");
        #[cfg(target_os = "freebsd")]
        has(Facts { gpus: vec![0x1002], modules: vec!["amdgpu.ko".into()], nodes: 1, ..Default::default() }, "groupmod video");
    }

    #[test]
    fn a_command_that_fails_or_is_missing_is_a_line_not_an_error() {
        assert!(run("/nonexistent/program", &[], 1).contains("couldn't be started"));
        #[cfg(unix)]
        {
            let t = run("/bin/sh", &["-c", "echo out; echo problem >&2; exit 3"], 5);
            assert!(t.starts_with("out\n[messages]\nproblem\n") && t.contains('3'), "{t}");
        }
    }
}

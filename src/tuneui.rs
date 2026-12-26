//! The `o` popup: GPU power limit, clocks and fans (see gpuctl.rs).
//!
//! Values are edited here and sent with Enter (now) or `s` (now and at
//! boot). A software fan speed or curve is never run by the TUI itself: if
//! oryn stopped or crashed the fans would stay where it left them. Those go
//! to the `oryn --gpu-daemon` service (saved, then SIGHUP); a fan curve the
//! GPU runs itself (AMD RDNA3+) is set directly.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::gpuctl::{self, Backend, Caps, Fan, Tune, DEFAULT_CURVE};
use crate::themes::{self, Theme};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Power,
    GpcOffset,
    MemOffset,
    MemMax,
    ClockCap,
    FanMode,
    FanFixed,
    Curve(usize),
}

/// Settings as they are now (nothing saved): what's in effect, not defaults.
fn current(c: &Caps) -> Tune {
    let mut t = Tune::new(&c.pci, &c.name);
    t.power_w = c.power.filter(|p| p.cur != p.default).map(|p| p.cur);
    t.gpc_offset = c.gpc_offset.filter(|r| r.cur != 0).map(|r| r.cur);
    t.mem_offset = c.mem_offset.filter(|r| r.cur != 0).map(|r| r.cur);
    t.mem_max = c.mem_max.filter(|r| r.cur != r.default).map(|r| r.cur);
    t.clock_cap = c.clock_now.flatten();
    t
}

pub struct TuneUi {
    gpus: Vec<Box<dyn Backend>>,
    caps: Vec<Caps>,
    tunes: Vec<Tune>,
    gpu: usize,
    row: usize,
    /// Last result: text and whether it is an error.
    pub msg: Option<(String, bool)>,
    root: bool,
    /// Counts sends, so the GPU panel can refresh after one.
    pub applied: u32,
}

impl TuneUi {
    pub fn open() -> Result<Self, String> {
        let (mut gpus, notes) = gpuctl::backends();
        if gpus.is_empty() {
            return Err(notes.into_iter().next().unwrap_or_else(|| "no GPU with tunable settings found".into()));
        }
        let saved = gpuctl::load_config().unwrap_or_default();
        let caps: Vec<Caps> = gpus.iter_mut().map(|g| g.caps()).collect();
        let tunes = caps
            .iter()
            .map(|c| saved.iter().find(|t| t.pci == c.pci && (t.name.is_empty() || t.name == c.name)).cloned().unwrap_or_else(|| current(c)))
            .collect();
        let root = crate::nvapi::is_root();
        let msg = (!root).then(|| ("read-only: start oryn with sudo to change these".to_string(), true));
        Ok(TuneUi { gpus, caps, tunes, gpu: 0, row: 0, msg, root, applied: 0 })
    }

    #[cfg(test)]
    fn with(gpus: Vec<Box<dyn Backend>>, root: bool) -> Self {
        let mut gpus = gpus;
        let caps: Vec<Caps> = gpus.iter_mut().map(|g| g.caps()).collect();
        let tunes = caps.iter().map(current).collect();
        TuneUi { gpus, caps, tunes, gpu: 0, row: 0, msg: None, root, applied: 0 }
    }

    fn rows(&self) -> Vec<Row> {
        let c = &self.caps[self.gpu];
        let t = &self.tunes[self.gpu];
        let mut r = Vec::new();
        if c.power.is_some() {
            r.push(Row::Power);
        }
        if c.gpc_offset.is_some() {
            r.push(Row::GpcOffset);
        }
        if c.clock.is_some() {
            r.push(Row::ClockCap);
        }
        if c.mem_offset.is_some() {
            r.push(Row::MemOffset);
        }
        if c.mem_max.is_some() {
            r.push(Row::MemMax);
        }
        if c.fans > 0 {
            r.push(Row::FanMode);
            match &t.fan {
                Fan::Fixed(_) => r.push(Row::FanFixed),
                Fan::Curve(pts) => r.extend((0..pts.len()).map(Row::Curve)),
                Fan::Auto => {}
            }
        }
        r
    }

    /// Change the selected row by `steps` (negative = down).
    fn adjust(&mut self, row: Row, steps: i32, temp: bool) {
        let c = self.caps[self.gpu].clone();
        let t = &mut self.tunes[self.gpu];
        match row {
            Row::Power => {
                if let Some(p) = c.power {
                    let v = t.power_w.unwrap_or(p.cur) as i64 + 5 * steps as i64;
                    t.power_w = Some(v.clamp(p.min as i64, p.max as i64) as u32);
                }
            }
            Row::GpcOffset => {
                if let Some(r) = c.gpc_offset {
                    t.gpc_offset = Some((t.gpc_offset.unwrap_or(r.cur) + 10 * steps).clamp(r.min, r.max));
                }
            }
            Row::MemOffset => {
                if let Some(r) = c.mem_offset {
                    t.mem_offset = Some((t.mem_offset.unwrap_or(r.cur) + 50 * steps).clamp(r.min, r.max));
                }
            }
            Row::MemMax => {
                if let Some(r) = c.mem_max {
                    let v = t.mem_max.unwrap_or(r.cur) as i64 + 10 * steps as i64;
                    t.mem_max = Some(v.clamp(r.min as i64, r.max as i64) as u32);
                }
            }
            Row::ClockCap => {
                if let Some((lo, hi)) = c.clock {
                    let v = t.clock_cap.unwrap_or(hi) as i64 + 15 * steps as i64;
                    t.clock_cap = Some(v.clamp(lo as i64, hi as i64) as u32);
                }
            }
            Row::FanMode => {
                let modes = [Fan::Auto, Fan::Fixed(50), Fan::Curve(DEFAULT_CURVE.to_vec())];
                let i: i32 = match t.fan {
                    Fan::Auto => 0,
                    Fan::Fixed(_) => 1,
                    Fan::Curve(_) => 2,
                };
                t.fan = modes[(i + steps.signum()).rem_euclid(3) as usize].clone();
                if let Fan::Fixed(p) = &mut t.fan {
                    *p = (*p).clamp(c.fan_range.0, c.fan_range.1);
                }
            }
            Row::FanFixed => {
                if let Fan::Fixed(p) = &mut t.fan {
                    *p = (*p as i32 + 5 * steps).clamp(c.fan_range.0 as i32, c.fan_range.1 as i32) as u32;
                }
            }
            Row::Curve(i) => {
                if let Fan::Curve(pts) = &mut t.fan {
                    // Keep the curve valid: temperatures rising, speeds not falling.
                    let lo_t = if i > 0 { pts[i - 1].0 + 1 } else { 20 };
                    let hi_t = pts.get(i + 1).map_or(105, |p| p.0 - 1);
                    let lo_p = if i > 0 { pts[i - 1].1 } else { c.fan_range.0 };
                    let hi_p = pts.get(i + 1).map_or(c.fan_range.1, |p| p.1);
                    if temp {
                        pts[i].0 = (pts[i].0 + steps).clamp(lo_t, hi_t.max(lo_t));
                    } else {
                        pts[i].1 = (pts[i].1 as i32 + 5 * steps).clamp(lo_p as i32, hi_p.max(lo_p) as i32) as u32;
                    }
                }
            }
        }
    }

    fn set_default(&mut self, row: Row) {
        let t = &mut self.tunes[self.gpu];
        match row {
            Row::Power => t.power_w = None,
            Row::GpcOffset => t.gpc_offset = None,
            Row::MemOffset => t.mem_offset = None,
            Row::MemMax => t.mem_max = None,
            Row::ClockCap => t.clock_cap = None,
            Row::FanMode | Row::FanFixed | Row::Curve(_) => t.fan = Fan::Auto,
        }
    }

    /// Settings with values equal to the driver default turned back into None,
    /// so "default" stays default if the driver's default changes later.
    fn normalized(&self, i: usize) -> Tune {
        let (c, mut t) = (&self.caps[i], self.tunes[i].clone());
        if t.power_w.is_some() && t.power_w == c.power.map(|p| p.default) {
            t.power_w = None;
        }
        if t.gpc_offset == Some(0) {
            t.gpc_offset = None;
        }
        if t.mem_offset == Some(0) {
            t.mem_offset = None;
        }
        if t.mem_max.is_some() && t.mem_max == c.mem_max.map(|m| m.default) {
            t.mem_max = None;
        }
        if t.clock_cap.is_some() && c.clock.is_some_and(|(_, hi)| t.clock_cap == Some(hi)) {
            t.clock_cap = None;
        }
        t
    }

    /// Send the selected GPU's settings. A software fan setting goes to the
    /// daemon when one runs (`save` = also keep it for boot).
    fn send(&mut self, save: bool) {
        if !self.root {
            self.msg = Some(("needs root: start oryn with sudo".into(), true));
            return;
        }
        let i = self.gpu;
        let t = self.normalized(i);
        if let Fan::Curve(pts) = &t.fan
            && let Err(e) = gpuctl::check_curve(pts.clone())
        {
            self.msg = Some((e, true));
            return;
        }
        let hw = self.caps[i].hw_curve.is_some();
        let daemon = gpuctl::daemon_pid();
        let mut now = t.clone();
        let software_fan = !hw && t.fan != Fan::Auto;
        if software_fan {
            // The daemon applies the fans once it has the saved settings.
            now.fan = Fan::Auto;
        }
        let res = gpuctl::apply(self.gpus[i].as_mut(), &now);
        let errs: Vec<String> = res.iter().filter_map(|r| r.as_ref().err().cloned()).collect();
        let mut text = if errs.is_empty() { "applied".to_string() } else { errs.join("; ") };
        let mut bad = !errs.is_empty();
        if save || (software_fan && daemon.is_some()) {
            let mut all = gpuctl::load_config().unwrap_or_default();
            all.retain(|s| s.pci != t.pci);
            all.push(t.clone());
            match gpuctl::save_config(&all) {
                Ok(p) => {
                    text.push_str(&format!("; saved to {}", p.display()));
                    if let Some(pid) = daemon {
                        // SAFETY: plain kill(2) on the daemon's pid.
                        unsafe { libc::kill(pid, libc::SIGHUP) };
                        text.push_str("; service told");
                    }
                }
                Err(e) => {
                    text.push_str(&format!("; not saved: {e}"));
                    bad = true;
                }
            }
        } else if errs.is_empty() && unsaved(&t, &gpuctl::load_config().unwrap_or_default()) {
            text.push_str(" until the next reboot; s keeps it at boot");
        }
        if software_fan && daemon.is_none() {
            text.push_str("; fans left automatic: a fan curve or fixed speed needs the oryn GPU service running (see man oryn)");
            bad = true;
        } else if save && daemon.is_none() && !t.is_default() {
            text.push_str("; enable the oryn GPU service to apply at boot");
        }
        self.msg = Some((text, bad));
        self.caps[i] = self.gpus[i].caps();
        self.applied += 1;
    }

    /// Back to the driver's defaults (and not at boot either).
    fn reset(&mut self) {
        let i = self.gpu;
        self.tunes[i] = Tune::new(&self.caps[i].pci, &self.caps[i].name);
        self.send(true);
    }

    /// Returns false when the popup should close.
    pub fn key(&mut self, k: KeyEvent) -> bool {
        let rows = self.rows();
        self.row = self.row.min(rows.len().saturating_sub(1));
        let big = k.modifiers.contains(KeyModifiers::SHIFT);
        let n = if big { 10 } else { 1 };
        let row = rows.get(self.row).copied();
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('o') => return false,
            KeyCode::Up | KeyCode::Char('k') => self.row = self.row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.row = (self.row + 1).min(rows.len().saturating_sub(1)),
            KeyCode::Left | KeyCode::Char('h') => row.into_iter().for_each(|r| self.adjust(r, -n, false)),
            KeyCode::Right | KeyCode::Char('l') => row.into_iter().for_each(|r| self.adjust(r, n, false)),
            KeyCode::Char('-') => row.into_iter().for_each(|r| self.adjust(r, -n, true)),
            KeyCode::Char('+' | '=') => row.into_iter().for_each(|r| self.adjust(r, n, true)),
            KeyCode::Char('d') => row.into_iter().for_each(|r| self.set_default(r)),
            KeyCode::Char('n') if self.gpus.len() > 1 => {
                self.gpu = (self.gpu + 1) % self.gpus.len();
                self.row = 0;
            }
            KeyCode::Enter => self.send(false),
            KeyCode::Char('s') => self.send(true),
            KeyCode::Char('R') => self.reset(),
            _ => {}
        }
        true
    }

    /// Refresh the live values (temperature, current settings) now and then.
    pub fn tick(&mut self) {
        let i = self.gpu;
        self.caps[i].temp = self.gpus[i].temp();
        self.caps[i].watts = self.gpus[i].watts();
    }

    pub fn lines(&self, th: &Theme) -> (String, Vec<Line<'static>>) {
        let c = &self.caps[self.gpu];
        let t = &self.tunes[self.gpu];
        let dim = Style::new().fg(th.dim);
        let mut lines = Vec::new();
        let title = format!(
            " GPU tuning: {}{} ",
            c.name,
            if self.gpus.len() > 1 { format!(" ({}/{}, n next)", self.gpu + 1, self.gpus.len()) } else { String::new() }
        );
        // A row: label, the value (with ◀ ▶ when selected: ←→ change it),
        // then the range with the default and the value in effect lit.
        let hi_def = Style::new().fg(th.ok).bold();
        let hi_now = Style::new().fg(th.accent).bold();
        let row_line = |sel: bool, label: String, val: String, note: Vec<Span<'static>>| {
            let st = if sel { Style::new().fg(th.fg).bg(th.sel_bg).bold() } else { Style::new().fg(th.fg) };
            let arrow = Style::new().fg(th.accent).bold();
            let mut v = vec![
                Span::styled(format!(" {label:<18}"), if sel { Style::new().fg(th.accent).bold() } else { Style::new().fg(th.fg) }),
                Span::styled(if sel { " ◀" } else { "  " }, arrow),
                Span::styled(format!(" {val:^16} "), st),
                Span::styled(if sel { "▶ " } else { "  " }, arrow),
            ];
            v.extend(note);
            Line::from(v)
        };
        // "250-396 W · default 360 W · now 250 W"
        let note = |range: String, default: Option<String>, now: Option<String>| -> Vec<Span<'static>> {
            let mut v = vec![Span::styled(range, dim)];
            if let Some(d) = default {
                v.push(Span::styled(" · default ", dim));
                v.push(Span::styled(d, hi_def));
            }
            if let Some(n) = now {
                v.push(Span::styled(" · now ", dim));
                v.push(Span::styled(n, hi_now));
            }
            v
        };
        let plain = |t: &str| vec![Span::styled(t.to_string(), dim)];
        let def = |is_def: bool| if is_def { " (default)" } else { "" };
        for (k, r) in self.rows().iter().enumerate() {
            let sel = k == self.row;
            let l = match *r {
                Row::Power => {
                    let p = c.power.unwrap_or_default();
                    let v = t.power_w.unwrap_or(p.default);
                    row_line(sel, "Power limit".into(), format!("{v} W{}", def(t.power_w.is_none())), note(format!("{}-{} W", p.min, p.max), Some(format!("{} W", p.default)), Some(format!("{} W", p.cur))))
                }
                Row::GpcOffset => {
                    let o = c.gpc_offset.unwrap_or_default();
                    row_line(sel, "GPU clock offset".into(), format!("{:+} MHz", t.gpc_offset.unwrap_or(0)), note(format!("{:+} to {:+} MHz", o.min, o.max), Some("+0".into()), Some(format!("{:+}", o.cur))))
                }
                Row::MemOffset => {
                    let o = c.mem_offset.unwrap_or_default();
                    row_line(sel, "Memory offset".into(), format!("{:+} MHz", t.mem_offset.unwrap_or(0)), note(format!("{:+} to {:+} MHz", o.min, o.max), Some("+0".into()), Some(format!("{:+}", o.cur))))
                }
                Row::MemMax => {
                    let m = c.mem_max.unwrap_or_default();
                    let v = t.mem_max.unwrap_or(m.default);
                    row_line(sel, "Memory clock top".into(), format!("{v} MHz{}", def(t.mem_max.is_none())), note(format!("{}-{} MHz", m.min, m.max), Some(format!("{} MHz", m.default)), Some(format!("{} MHz", m.cur))))
                }
                Row::ClockCap => {
                    let (lo, hi) = c.clock.unwrap_or_default();
                    let label = if c.gpc_offset.is_some() || c.mem_offset.is_some() { "GPU clock cap" } else { "GPU clock top" };
                    let v = match t.clock_cap {
                        Some(v) => format!("{v} MHz"),
                        None => "none".into(),
                    };
                    let now = c.clock_now.map(|n| n.map_or("none".into(), |n| format!("{n} MHz")));
                    row_line(sel, label.into(), v, note(format!("{lo}-{hi} MHz"), Some("none".into()), now))
                }
                Row::FanMode => {
                    let v = match &t.fan {
                        Fan::Auto => "automatic",
                        Fan::Fixed(_) => "fixed",
                        Fan::Curve(_) => "curve",
                    };
                    let n = match c.hw_curve {
                        Some(_) => "run by the GPU itself".to_string(),
                        None => format!("{} fan{}, {}-{} %", c.fans, if c.fans == 1 { "" } else { "s" }, c.fan_range.0, c.fan_range.1),
                    };
                    row_line(sel, "Fans".into(), v.into(), note(n, Some("automatic".into()), None))
                }
                Row::FanFixed => {
                    let p = if let Fan::Fixed(p) = t.fan { p } else { 0 };
                    row_line(sel, "  speed".into(), format!("{p} %"), Vec::new())
                }
                Row::Curve(i) => {
                    let (tc, p) = if let Fan::Curve(pts) = &t.fan { pts[i] } else { (0, 0) };
                    row_line(sel, format!("  point {}", i + 1), format!("{tc} °C → {p} %"), if sel { plain("←→ %, -/+ °C") } else { Vec::new() })
                }
            };
            lines.push(l);
        }
        lines.extend(c.note.iter().flat_map(|n| n.lines()).map(|l| Line::styled(format!(" {l}"), Style::new().fg(th.warn))));
        let watts = c.watts.map(|w| format!("power now {w} W"));
        let temp = c.temp.map(|t| format!("temperature {t} °C{}", c.slowdown.map(|s| format!(", slows down at {s} °C")).unwrap_or_default()));
        if temp.is_some() || watts.is_some() {
            lines.push(Line::styled(format!(" {}", temp.into_iter().chain(watts).collect::<Vec<_>>().join(" · ")), dim));
        }
        if let Some((m, bad)) = &self.msg {
            lines.push(Line::styled(format!(" {m}"), Style::new().fg(if *bad { th.warn } else { th.ok })));
        }
        lines.push(Line::default());
        let mut keys = vec![Span::raw(" ")];
        keys.extend(themes::key_badge("↑↓", "row", themes::move_color(th), th));
        keys.extend(themes::key_badge("←→", "set the value (Shift ×10)", themes::move_color(th), th));
        keys.extend(themes::key_badge("d", "default", th.crit, th));
        keys.extend(themes::key_badge("Enter", "apply", th.ok, th));
        lines.push(Line::from(keys));
        lines.push(Line::default());
        let mut keys = vec![Span::raw(" ")];
        keys.extend(themes::key_badge("s", "apply + keep at boot", th.ok, th));
        keys.extend(themes::key_badge("R", "reset all", th.crit, th));
        keys.extend(themes::key_badge("Esc", "close", themes::close_color(th), th));
        lines.push(Line::from(keys));
        (title, lines)
    }
}

/// Does a reboot bring back other settings than `t`: what is saved for its GPU,
/// or the driver's defaults?
fn unsaved(t: &Tune, saved: &[Tune]) -> bool {
    saved.iter().find(|s| s.pci == t.pci).map_or(!t.is_default(), |s| s != t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpuctl::Range;

    struct Card(Vec<String>);

    impl Backend for Card {
        fn caps(&mut self) -> Caps {
            Caps {
                pci: "00000000:01:00.0".into(),
                name: "card".into(),
                power: Some(Range { min: 250, max: 396, cur: 360, default: 360 }),
                gpc_offset: Some(Range { min: -1000, max: 1000, cur: 0, default: 0 }),
                mem_offset: Some(Range { min: -2000, max: 6000, cur: 0, default: 0 }),
                clock: Some((180, 3180)),
                fans: 2,
                fan_range: (30, 100),
                temp: Some(40),
                slowdown: Some(90),
                ..Default::default()
            }
        }
        fn temp(&mut self) -> Option<i32> {
            Some(40)
        }
        fn set_power(&mut self, w: u32) -> Result<(), String> {
            self.0.push(format!("power {w}"));
            Ok(())
        }
        fn set_clocks(&mut self, _: &Caps, t: &Tune) -> Vec<Result<String, String>> {
            self.0.push(format!("clocks {:?} {:?} {:?}", t.gpc_offset, t.mem_offset, t.clock_cap));
            vec![]
        }
        fn set_fan(&mut self, p: Option<u32>) -> Result<(), String> {
            self.0.push(format!("fan {p:?}"));
            Ok(())
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn values_stay_in_range_and_curves_stay_valid() {
        let mut u = TuneUi::with(vec![Box::new(Card(vec![]))], true);
        // Power: 360 + 10*5*... Shift+Right goes up 50 W a press, capped at 396.
        for _ in 0..3 {
            u.key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
        }
        assert_eq!(u.tunes[0].power_w, Some(396));
        u.key(key(KeyCode::Char('d')));
        assert_eq!(u.tunes[0].power_w, None);
        // Fans: automatic -> fixed -> curve.
        let fans = u.rows().iter().position(|r| *r == Row::FanMode).unwrap();
        u.row = fans;
        u.key(key(KeyCode::Right));
        assert_eq!(u.tunes[0].fan, Fan::Fixed(50));
        u.key(key(KeyCode::Right));
        assert!(matches!(u.tunes[0].fan, Fan::Curve(_)));
        // Raising a point's speed stops at the next point's; its temperature
        // can't pass the neighbours either.
        u.row = fans + 1;
        for _ in 0..20 {
            u.key(key(KeyCode::Right));
            u.key(key(KeyCode::Char('+')));
        }
        let Fan::Curve(pts) = &u.tunes[0].fan else { panic!() };
        assert!(gpuctl::check_curve(pts.clone()).is_ok(), "{pts:?}");
        assert_eq!(pts[0], (54, 40));
        // Esc closes.
        assert!(!u.key(key(KeyCode::Esc)));
    }

    #[test]
    fn save_reset_and_close_have_their_own_colors() {
        let u = TuneUi::with(vec![Box::new(Card(vec![]))], true);
        for th in crate::themes::THEMES.iter() {
            let (_, lines) = u.lines(th);
            let keys = lines.last().unwrap();
            assert_eq!(keys.to_string().trim_end(), " s apply + keep at boot  R reset all  Esc close");
            let c: Vec<_> = keys.spans.iter().filter_map(|s| s.style.bg).collect();
            assert_eq!(c.len(), 3);
            let mv = themes::move_color(th);
            assert!(c.iter().all(|&c| themes::distinct(c, mv)), "{}: {mv:?} {c:?}", th.name);
            assert!(themes::distinct(c[0], c[1]) && themes::distinct(c[1], c[2]) && themes::distinct(c[0], c[2]), "{}: {c:?}", th.name);
        }
    }

    #[test]
    fn says_when_a_reboot_undoes_it() {
        let default = Tune::new("00000000:01:00.0", "card");
        let limit = Tune { power_w: Some(250), ..default.clone() };
        let other = Tune { pci: "00000000:02:00.0".into(), ..limit.clone() };
        assert!(unsaved(&limit, &[]));
        assert!(unsaved(&limit, &[other]));
        assert!(!unsaved(&limit, std::slice::from_ref(&limit)));
        assert!(!unsaved(&default, &[]));
        assert!(unsaved(&default, &[limit]), "the saved limit comes back");
    }

    #[test]
    fn opens_with_what_is_in_effect() {
        let c = Caps { power: Some(gpuctl::Range { min: 250, max: 396, cur: 250, default: 360 }), clock_now: Some(Some(2600)), ..Default::default() };
        let t = current(&c);
        assert_eq!((t.power_w, t.clock_cap, t.gpc_offset), (Some(250), Some(2600), None));
    }

    #[test]
    fn read_only_without_root_and_defaults_normalised() {
        let mut u = TuneUi::with(vec![Box::new(Card(vec![]))], false);
        u.key(key(KeyCode::Right));
        u.key(key(KeyCode::Enter));
        assert!(u.msg.as_ref().is_some_and(|(m, bad)| *bad && m.contains("root")));
        // 365 W then back to 360 (the default) is saved as "default".
        u.key(key(KeyCode::Left));
        assert_eq!(u.tunes[0].power_w, Some(360));
        assert_eq!(u.normalized(0).power_w, None);
        u.tunes[0].clock_cap = Some(3180);
        assert_eq!(u.normalized(0).clock_cap, None, "the top of the range = no cap");
    }
}

//! Recording: from a start to an end date and time, one CSV row per sample
//! with the figures Oryn shows (every sensor's temperature, CPU usage, clock
//! and power, memory, each GPU, disk and network rates). A full snapshot
//! log (as `l` → snapshot writes) is saved when the recording starts.
//!
//! Oryn has to keep running for the recording to happen; quitting stops it
//! (what was written so far stays).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};

use crate::App;

/// Where a recording is in its life.
#[derive(Debug, PartialEq)]
pub enum State {
    /// Before its start time.
    Waiting,
    Recording,
    /// Past its end time: the file is complete.
    Done,
}

pub struct Recording {
    pub start: DateTime<Local>,
    pub end: DateTime<Local>,
    pub every: Duration,
    pub path: PathBuf,
    /// The snapshot written when recording began.
    pub snapshot: Option<PathBuf>,
    pub rows: u64,
    file: BufWriter<File>,
    /// Column keys, fixed by the first row (sensors that appear later are
    /// left out; ones that disappear leave their cells empty).
    keys: Vec<String>,
    last: Option<Instant>,
}

impl Recording {
    /// Create the CSV file now (so a problem shows up right away), in /tmp
    /// like the snapshot log, readable by its owner only.
    pub fn new(start: DateTime<Local>, end: DateTime<Local>, every: Duration) -> io::Result<Self> {
        #[cfg(unix)]
        let dir = PathBuf::from("/tmp");
        #[cfg(not(unix))]
        let dir = std::env::temp_dir();
        Self::new_in(&dir, start, end, every)
    }

    fn new_in(dir: &Path, start: DateTime<Local>, end: DateTime<Local>, every: Duration) -> io::Result<Self> {
        let stamp = start.format("%Y%m%d-%H%M%S");
        for n in 1.. {
            let name =
                if n == 1 { format!("oryn-record-{stamp}.csv") } else { format!("oryn-record-{stamp}-{n}.csv") };
            let path = dir.join(name);
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            match opts.open(&path) {
                Ok(f) => {
                    crate::themes::give_back(&path);
                    return Ok(Self {
                        start,
                        end,
                        every,
                        path,
                        snapshot: None,
                        rows: 0,
                        file: BufWriter::new(f),
                        keys: Vec::new(),
                        last: None,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 100 => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    /// Called after every refresh: writes a row when it's time.
    pub fn tick(&mut self, app: &App, now: DateTime<Local>) -> io::Result<State> {
        if now < self.start {
            return Ok(State::Waiting);
        }
        if now >= self.end {
            self.file.flush()?;
            return Ok(State::Done);
        }
        if self.last.is_some_and(|t| t.elapsed() + Duration::from_millis(50) < self.every) {
            return Ok(State::Recording);
        }
        self.last = Some(Instant::now());
        let cells = row(app);
        if self.keys.is_empty() {
            self.keys = cells.iter().map(|c| c.0.clone()).collect();
            let head: Vec<String> =
                std::iter::once("time".to_string()).chain(cells.iter().map(|c| c.1.clone())).collect();
            writeln!(self.file, "{}", csv_line(&head))?;
        }
        let by_key: HashMap<&str, &str> = cells.iter().map(|c| (c.0.as_str(), c.2.as_str())).collect();
        let line: Vec<String> = std::iter::once(now.format("%Y-%m-%d %H:%M:%S").to_string())
            .chain(self.keys.iter().map(|k| by_key.get(k.as_str()).copied().unwrap_or("").to_string()))
            .collect();
        writeln!(self.file, "{}", csv_line(&line))?;
        self.rows += 1;
        // Flush now and then, so a crash or power cut loses little.
        if self.rows.is_multiple_of(10) {
            self.file.flush()?;
        }
        Ok(State::Recording)
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// One sample: (stable key, column header, value) for every figure.
fn row(app: &App) -> Vec<(String, String, String)> {
    let mut v = Vec::new();
    let mut add = |key: String, head: String, val: String| v.push((key, head, val));
    let f1 = |x: f64| format!("{x:.1}");
    let s = &app.stats;
    add("cpu%".into(), "CPU usage %".into(), f1(s.cpu_total as f64));
    add("cpu_mhz".into(), "CPU clock avg MHz".into(), s.cpu_freq_mhz.to_string());
    add("cpu_mhz_max".into(), "CPU clock fastest core MHz".into(), s.cpu_freq_max_mhz.to_string());
    add("cpu_w".into(), "CPU power W".into(), app.cpu_power.watts.map(|w| f1(w as f64)).unwrap_or_default());
    add("load1".into(), "Load 1 min".into(), format!("{:.2}", s.load.0));
    add("mem_used".into(), "Memory used bytes".into(), s.mem.used.to_string());
    add("mem_avail".into(), "Memory available bytes".into(), s.mem.available.to_string());
    add("swap_used".into(), "Swap used bytes".into(), s.mem.swap_used.to_string());
    for (i, g) in app.gpu.gpus.iter().enumerate() {
        let opt = |x: Option<f32>| x.map(|x| f1(x as f64)).unwrap_or_default();
        add(format!("gpu{i}_util"), format!("GPU{i} {} usage %", g.name), opt(g.util));
        add(format!("gpu{i}_temp"), format!("GPU{i} {} temp C", g.name), opt(g.temp));
        add(format!("gpu{i}_w"), format!("GPU{i} {} power W", g.name), opt(g.power_w));
    }
    for d in &s.disks {
        add(format!("disk_r {}", d.mount), format!("Disk {} read B/s", d.mount), format!("{:.0}", d.read_rate));
        add(format!("disk_w {}", d.mount), format!("Disk {} write B/s", d.mount), format!("{:.0}", d.write_rate));
    }
    for n in &s.nets {
        add(format!("net_rx {}", n.name), format!("Net {} down B/s", n.name), format!("{:.0}", n.rx_rate));
        add(format!("net_tx {}", n.name), format!("Net {} up B/s", n.name), format!("{:.0}", n.tx_rate));
    }
    for t in &app.sensors {
        add(
            format!("sensor {}", t.id),
            format!("{} {} {} C", t.kind, t.device, t.label),
            t.current.map(|c| f1(c as f64)).unwrap_or_default(),
        );
    }
    v
}

/// A CSV line: fields with a comma, quote or line break are quoted.
fn csv_line(fields: &[String]) -> String {
    fields
        .iter()
        .map(|f| {
            if f.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", f.replace('"', "\"\""))
            } else {
                f.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A local date and time; Err when it doesn't exist (DST gap).
fn local(d: NaiveDate, t: NaiveTime) -> Result<DateTime<Local>, String> {
    let n = NaiveDateTime::new(d, t);
    Local.from_local_datetime(&n).earliest().ok_or_else(|| format!("{n} doesn't exist here (clock change)"))
}

/// Fixed-format boxes of the record form: `#` is a digit, anything else
/// is a separator that stays put while typing.
pub const DATE_MASK: &str = "####-##-##";
pub const TIME_MASK: &str = "##:##";

/// Character positions of the digits in `mask`.
pub fn digit_slots(mask: &str) -> Vec<usize> {
    mask.chars().enumerate().filter(|(_, c)| *c == '#').map(|(i, _)| i).collect()
}

/// ↑/↓ in a date or time box: step the part under the cursor (year, month
/// or day; hour or minute) by `delta`, carrying over like a calendar or a
/// clock (Dec 31 + 1 day = Jan 1, 23:59 + 1 min = 00:00). A value that
/// isn't a real date or time yet is left alone.
pub fn mask_step(value: &mut String, mask: &str, slot: usize, delta: i32) {
    use chrono::{Datelike, Months};
    if mask == DATE_MASK {
        let Ok(d) = parse_date(value) else { return };
        let stepped = match slot {
            // Year: same month and day (Feb 29 -> Feb 28).
            0..=3 => {
                let m = Months::new(12 * delta.unsigned_abs());
                if delta >= 0 { d.checked_add_months(m) } else { d.checked_sub_months(m) }
            }
            4 | 5 => {
                let m = Months::new(delta.unsigned_abs());
                if delta >= 0 { d.checked_add_months(m) } else { d.checked_sub_months(m) }
            }
            _ => d.checked_add_signed(chrono::Duration::days(delta as i64)),
        };
        if let Some(n) = stepped.filter(|n| (1000..=9999).contains(&n.year())) {
            *value = n.format("%Y-%m-%d").to_string();
        }
    } else if mask == TIME_MASK {
        let Ok(t) = parse_time(value) else { return };
        let step = if slot <= 1 { chrono::Duration::hours(delta as i64) } else { chrono::Duration::minutes(delta as i64) };
        *value = t.overflowing_add_signed(step).0.format("%H:%M").to_string();
    }
}

/// Type `digit` into slot `slot` of a masked value (the slot-th digit),
/// keeping the separators. Returns the next slot (== number of slots when
/// the box is full).
pub fn mask_put(value: &mut String, mask: &str, slot: usize, digit: char) -> usize {
    let slots = digit_slots(mask);
    let Some(&pos) = slots.get(slot) else { return slots.len() };
    let mut chars: Vec<char> = value.chars().collect();
    // Repair a value that lost its shape (shouldn't happen): back to the mask.
    if chars.len() != mask.chars().count() {
        chars = mask.chars().map(|c| if c == '#' { '0' } else { c }).collect();
    }
    chars[pos] = digit;
    *value = chars.into_iter().collect();
    slot + 1
}

fn parse_date(s: &str) -> Result<NaiveDate, String> {
    let p: Vec<&str> = s.split('-').collect();
    let n = |x: &str| x.parse::<u32>().map_err(|_| format!("bad date {s:?}, use YYYY-MM-DD"));
    match p.as_slice() {
        [y, m, d] => {
            NaiveDate::from_ymd_opt(n(y)? as i32, n(m)?, n(d)?).ok_or_else(|| format!("no such date {s:?}"))
        }
        _ => Err(format!("bad date {s:?}, use YYYY-MM-DD")),
    }
}

fn parse_time(s: &str) -> Result<NaiveTime, String> {
    let p: Vec<&str> = s.split(':').collect();
    let n = |x: &str| x.parse::<u32>().map_err(|_| format!("bad time {s:?}, use HH:MM"));
    let t = match p.as_slice() {
        [h, m] => NaiveTime::from_hms_opt(n(h)?, n(m)?, 0),
        [h, m, sec] => NaiveTime::from_hms_opt(n(h)?, n(m)?, n(sec)?),
        _ => None,
    };
    t.ok_or_else(|| format!("bad time {s:?}, use HH:MM"))
}

/// "1s", "500ms", "5m", "2h", "1d"; a bare number is seconds.
pub fn parse_duration(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    let bad = || format!("bad duration {s:?}, e.g. 1s, 5m, 2h");
    let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(digits);
    let n: u64 = num.parse().map_err(|_| bad())?;
    let secs = match unit.trim() {
        "" | "s" | "sec" => n,
        "ms" => return Ok(Duration::from_millis(n)),
        "m" | "min" => n * 60,
        "h" => n * 3600,
        "d" => n * 86400,
        _ => return Err(bad()),
    };
    Ok(Duration::from_secs(secs))
}

/// Check the whole form: start date and time, end date and time,
/// interval. A start that is already past means "now".
pub fn parse_form(
    start_date: &str,
    start_time: &str,
    end_date: &str,
    end_time: &str,
    every: &str,
    now: DateTime<Local>,
) -> Result<(DateTime<Local>, DateTime<Local>, Duration), String> {
    let s = local(parse_date(start_date)?, parse_time(start_time)?)?.max(now);
    let e = local(parse_date(end_date)?, parse_time(end_time)?)?;
    if e <= s {
        return Err("the end must be after the start".into());
    }
    let every = parse_duration(every)?;
    if every < Duration::from_millis(100) {
        return Err("sample at most every 100 ms".into());
    }
    Ok((s, e, every))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1s").unwrap(), Duration::from_secs(1));
        assert_eq!(parse_duration("5").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("2h").unwrap(), Duration::from_secs(7200));
        assert_eq!(parse_duration("1d").unwrap(), Duration::from_secs(86400));
        assert!(parse_duration("x").is_err() && parse_duration("3w").is_err() && parse_duration("").is_err());
    }

    #[test]
    fn masked_boxes_keep_their_separators() {
        let mut d = "2026-12-18".to_string();
        let mut slot = 0;
        for c in "20270102".chars() {
            slot = mask_put(&mut d, DATE_MASK, slot, c);
        }
        assert_eq!((d.as_str(), slot), ("2027-01-02", 8));
        // Past the last slot nothing changes.
        assert_eq!(mask_put(&mut d, DATE_MASK, 8, '9'), 8);
        assert_eq!(d, "2027-01-02");
        let mut t = "14:05".to_string();
        assert_eq!(mask_put(&mut t, TIME_MASK, 2, '3'), 3);
        assert_eq!(t, "14:35");
        assert_eq!(digit_slots(TIME_MASK), [0, 1, 3, 4]);
    }

    #[test]
    fn arrows_step_dates_and_times() {
        let step = |v: &str, mask: &str, slot: usize, d: i32| {
            let mut s = v.to_string();
            mask_step(&mut s, mask, slot, d);
            s
        };
        // Day, with month and year carry.
        assert_eq!(step("2026-12-31", DATE_MASK, 7, 1), "2027-01-01");
        assert_eq!(step("2026-03-01", DATE_MASK, 6, -1), "2026-02-28");
        // Month and year keep the day where they can.
        assert_eq!(step("2026-01-31", DATE_MASK, 5, 1), "2026-02-28");
        assert_eq!(step("2026-12-18", DATE_MASK, 4, 1), "2027-01-18");
        assert_eq!(step("2028-02-29", DATE_MASK, 2, 1), "2029-02-28");
        assert_eq!(step("2026-12-18", DATE_MASK, 0, -1), "2025-12-18");
        // Hours wrap, minutes carry into the hour.
        assert_eq!(step("23:30", TIME_MASK, 0, 1), "00:30");
        assert_eq!(step("12:59", TIME_MASK, 3, 1), "13:00");
        assert_eq!(step("00:00", TIME_MASK, 4, -1), "23:59");
        // Not a real date yet: unchanged.
        assert_eq!(step("2026-02-30", DATE_MASK, 7, 1), "2026-02-30");
    }

    #[test]
    fn form_checks() {
        let now = Local::now();
        let fmt = |t: DateTime<Local>| (t.format("%Y-%m-%d").to_string(), t.format("%H:%M").to_string());
        let (sd, st) = fmt(now);
        let (ed, et) = fmt(now + chrono::Duration::hours(1));
        let (s, e, every) = parse_form(&sd, &st, &ed, &et, "1s", now).unwrap();
        // A start in the current minute (already begun) means now.
        assert_eq!(s, now);
        assert_eq!(e.format("%H:%M").to_string(), et);
        assert_eq!(every, Duration::from_secs(1));
        // Later start is kept.
        let (ld, lt) = fmt(now + chrono::Duration::hours(2));
        let (l2d, l2t) = fmt(now + chrono::Duration::hours(3));
        let (s, _, _) = parse_form(&ld, &lt, &l2d, &l2t, "1m", now).unwrap();
        assert_eq!(s.format("%H:%M").to_string(), lt);
        assert!(parse_form(&ld, &lt, &ed, &et, "1s", now).is_err(), "end before start");
        assert!(parse_form(&sd, &st, &ed, &et, "10ms", now).is_err(), "too fast");
        let (pd, pt) = fmt(now - chrono::Duration::hours(2));
        assert!(parse_form(&pd, &pt, &pd, &pt, "1s", now).is_err(), "already over");
        for (d, t) in [("2027-13-01", "10:00"), ("2027-02-30", "10:00"), ("2027-01-01", "25:00"), ("2027-01-01", "10:60")] {
            assert!(parse_form(d, t, "2099-01-01", "00:00", "1s", now).is_err(), "{d} {t}");
        }
    }

    #[test]
    fn csv_quoting() {
        let l = csv_line(&["a".into(), "b,c".into(), "say \"hi\"".into()]);
        assert_eq!(l, "a,\"b,c\",\"say \"\"hi\"\"\"");
    }

    #[test]
    fn records_between_start_and_end() {
        let dir = std::env::temp_dir().join(format!("oryn-rec-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = crate::App::for_tests();
        let now = Local::now();
        let mut r = Recording::new_in(
            &dir,
            now + chrono::Duration::seconds(10),
            now + chrono::Duration::seconds(20),
            Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(r.tick(&app, now).unwrap(), State::Waiting);
        assert_eq!(r.tick(&app, now + chrono::Duration::seconds(11)).unwrap(), State::Recording);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(r.tick(&app, now + chrono::Duration::seconds(12)).unwrap(), State::Recording);
        // Too soon after the last row: nothing written.
        r.tick(&app, now + chrono::Duration::seconds(12)).unwrap();
        assert_eq!(r.tick(&app, now + chrono::Duration::seconds(20)).unwrap(), State::Done);
        assert_eq!(r.rows, 2);
        let text = std::fs::read_to_string(&r.path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].starts_with("time,CPU usage %,"));
        let cols = lines[0].split(',').count();
        assert!(lines[1..].iter().all(|l| l.split(',').count() == cols));
        let _ = std::fs::remove_file(&r.path);
        let _ = std::fs::remove_dir(&dir);
    }
}

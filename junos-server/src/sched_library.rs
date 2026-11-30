//! The scheduler's calibration library: an index of the darks and bias in
//! the library folder (`LibraryRules::dir`, empty: `<captures>/Calibration`;
//! a relative one is under the captures folder), read from their FITS
//! headers (`files.rs`' parser).
//!
//! The index is incremental: a file is read again only when its (path,
//! mtime, size) changed, and it is kept in `~/.junos-scheduler/library.json`
//! so a restart re-reads nothing. A scan walks the folder recursively (dot
//! folders and symlinked folders skipped, `.fits` / `.fit` / `.fts` only)
//! in `spawn_blocking`; the scheduler's task asks for one at startup, on
//! `junos_sched_library {action:"rescan"}`, when the plan changes and every
//! 10 min while a run is on (the frames it shoots land there), and when the
//! engine asks (`Out::LibraryRescan`: a Library job or the dark filler
//! stopped). Each scan publishes the `junos_sched_library` sticky
//! (`calib::summary` plus the folder, `dir`), answers the rescans it covers
//! with `junos_sched_reply {req, ok}`, and hands the engine its frames
//! (`Input::Library`, with when the scan began).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use junos_sched::calib::{self, CalFrame};
use junos_sched::engine::{Input, Out, RunState};
use junos_sched::model::Plan;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, warn};

use crate::files::{extension, find_header_end, header_get, is_fits_ext, mtime_secs, parse_fits_header, FITS_BLOCK};
use crate::sched::{now_ms, Msg};
use crate::taskqueue::write_atomic;

/// A run rescans this often.
const RUN_RESCAN: Duration = Duration::from_secs(10 * 60);

/// A header longer than this many blocks is not read.
const MAX_HEADER_BLOCKS: usize = 64;

/// What the library folder held at the last scan, by absolute path.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Index {
    files: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    /// Unix seconds.
    mtime: i64,
    size:  u64,
    /// `None`: not a library frame (a light, a master, an unreadable header).
    frame: Option<CalFrame>,
}

pub(crate) struct Library {
    cache:    PathBuf,
    captures: PathBuf,
    /// `None` while a scan holds it.
    index:    Option<Index>,
    /// The rescans the running scan answers.
    reqs:     Vec<Value>,
    /// Asked for while a scan runs: one more scan, these answered by it.
    next:     Option<Vec<Value>>,
    last:     Option<Instant>,
    /// When the running scan began, unix ms.
    started:  i64,
}

impl Library {
    /// The index saved in `cache`, if any.
    pub(crate) fn new(cache: PathBuf, captures: PathBuf) -> Library {
        let index = std::fs::read(&cache)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).map_err(|e| warn!("Library index {} unreadable: {e}", cache.display())).ok())
            .unwrap_or_default();
        Library { cache, captures, index: Some(index), reqs: Vec::new(), next: None, last: None, started: 0 }
    }

    /// The library folder.
    pub(crate) fn root(&self, plan: &Plan) -> PathBuf {
        match plan.settings.library.dir.trim() {
            "" => self.captures.join("Calibration"),
            d => self.captures.join(d),
        }
    }

    /// Whether a run is on and the last scan is old enough for another.
    pub(crate) fn due(&self, run: RunState) -> bool {
        matches!(run, RunState::Running | RunState::Waiting) && self.last.is_none_or(|t| t.elapsed() >= RUN_RESCAN)
    }

    /// A browser's `junos_sched_library {req, action}`.
    pub(crate) fn asked(&mut self, req: Value, action: &str, plan: &Plan, tx: &UnboundedSender<Msg>) -> Vec<Out> {
        if action != "rescan" {
            let text = format!("unknown library action '{action}'");
            return vec![reply(&req, plan, false, json!([{"job": null, "level": "error", "code": "bad_action", "text": text}]))];
        }
        self.scan(Some(req), plan, tx);
        Vec::new()
    }

    /// Scan the folder; `req` is answered when the scan is over.
    pub(crate) fn scan(&mut self, req: Option<Value>, plan: &Plan, tx: &UnboundedSender<Msg>) {
        let Some(index) = self.index.take() else {
            self.next.get_or_insert_with(Vec::new).extend(req);
            return;
        };
        self.reqs.extend(req);
        self.last = Some(Instant::now());
        self.started = now_ms();
        let (root, cache, tx) = (self.root(plan), self.cache.clone(), tx.clone());
        tokio::task::spawn_blocking(move || {
            let index = scan(index, &root);
            match serde_json::to_vec(&index) {
                Ok(b) => {
                    if let Err(e) = write_atomic(&cache, &b, false) {
                        warn!("Cannot write the library index {}: {e}", cache.display());
                    }
                }
                Err(e) => warn!("Library index not saved: {e}"),
            }
            let _ = tx.send(Msg::Scanned(index));
        });
    }

    /// A scan is over: publish the summary, answer its rescans, start the
    /// next one if one was asked for meanwhile; the frames go to the engine.
    pub(crate) fn scanned(&mut self, index: Index, plan: &Plan, now_ms: i64, tx: &UnboundedSender<Msg>) -> (Vec<Out>, Input) {
        let frames: Vec<CalFrame> = index.files.values().filter_map(|e| e.frame.clone()).collect();
        self.index = Some(index);
        let root = self.root(plan);
        let input = Input::Library { dir: root.to_string_lossy().into_owned(), frames: frames.clone(), since: self.started };
        debug!("Library {}: {} frame(s)", root.display(), frames.len());
        let mut payload = serde_json::to_value(calib::summary(&frames, plan, now_ms)).unwrap_or_else(|_| json!({}));
        payload["dir"] = json!(root.to_string_lossy());
        let mut outs = vec![Out::Publish { text: json!({"type": "junos_sched_library", "payload": payload}).to_string() }];
        outs.extend(self.reqs.drain(..).map(|req| reply(&req, plan, true, json!([]))));
        if let Some(reqs) = self.next.take() {
            self.scan(None, plan, tx);
            self.reqs = reqs;
        }
        (outs, input)
    }
}

fn reply(req: &Value, plan: &Plan, ok: bool, errors: Value) -> Out {
    let payload = json!({"req": req, "ok": ok, "errors": errors, "rev": plan.rev});
    Out::Publish { text: json!({"type": "junos_sched_reply", "payload": payload}).to_string() }
}

/// The folder under `root` as it is now; a file `old` already holds with
/// the same mtime and size is not read again.
fn scan(mut old: Index, root: &Path) -> Index {
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
                continue;
            }
            if !is_fits_ext(&extension(&path)) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if !meta.is_file() {
                continue;
            }
            let key = path.to_string_lossy().into_owned();
            let (mtime, size) = (mtime_secs(&meta) as i64, meta.len());
            let entry = match old.files.remove(&key) {
                Some(e) if e.mtime == mtime && e.size == size => e,
                _ => Entry { mtime, size, frame: read_frame(&path, key.clone(), mtime, size) },
            };
            files.insert(key, entry);
        }
    }
    Index { files }
}

/// The frame a FITS file's header describes, reading only the header.
fn read_frame(path: &Path, key: String, mtime: i64, size: u64) -> Option<CalFrame> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    let mut block = [0u8; FITS_BLOCK];
    while find_header_end(&buf).is_err() {
        if buf.len() >= MAX_HEADER_BLOCKS * FITS_BLOCK {
            return None;
        }
        file.read_exact(&mut block).ok()?;
        buf.extend_from_slice(&block);
    }
    let cards = parse_fits_header(&buf).ok()?;
    CalFrame::from_header(key, mtime, size, |k| header_get(&cards, k).map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;
    use junos_sched::calib::CalKind;
    use junos_sched::model::{Frame, Job, Rig};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("junos-lib-{tag}-{}-{nanos}", std::process::id()))
    }

    /// A tiny FITS file: one header block holding `cards`, then a 4 × 4
    /// 16-bit image in one data block.
    fn write_fits(path: &Path, cards: &[(&str, &str)]) {
        let mut h = String::new();
        let mut card = |k: &str, v: &str| h.push_str(&format!("{:<80}", format!("{k:<8}= {v}")));
        for (k, v) in [("SIMPLE", "T"), ("BITPIX", "16"), ("NAXIS", "2"), ("NAXIS1", "4"), ("NAXIS2", "4")] {
            card(k, v);
        }
        for (k, v) in cards {
            card(k, v);
        }
        h.push_str(&format!("{:<80}", "END"));
        let mut bytes = h.into_bytes();
        bytes.resize(FITS_BLOCK, b' ');
        bytes.resize(2 * FITS_BLOCK, 0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn dark(exposure: &str) -> Vec<(&'static str, String)> {
        vec![("IMAGETYP", "'Dark Frame'".into()), ("INSTRUME", "'CCD Simulator'".into()), ("EXPTIME", exposure.into()),
             ("GAIN", "100".into()), ("CCD-TEMP", "-10.1".into()), ("DATE-OBS", "'2026-11-29T22:00:00.000'".into())]
    }

    fn write(path: &Path, cards: &[(&'static str, String)]) {
        let cards: Vec<(&str, &str)> = cards.iter().map(|(k, v)| (*k, v.as_str())).collect();
        write_fits(path, &cards);
    }

    #[test]
    fn scan_reads_headers_once() {
        let root = temp_dir("scan");
        write(&root.join("Dark/300/a.fits"), &dark("300"));
        write(&root.join("Dark/300/b.FIT"), &dark("300"));
        write(&root.join("bias.fts"), &[("FRAME", "'Bias'".into()), ("INSTRUME", "'CCD Simulator'".into())]);
        write(&root.join("light.fits"), &[("IMAGETYP", "'Light Frame'".into())]);
        write(&root.join(".junos-thumbs/c.fits"), &dark("300"));
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        std::fs::write(root.join("broken.fits"), "SIMPLE  =").unwrap();

        let index = scan(Index::default(), &root);
        assert_eq!(index.files.len(), 5, "FITS files only, dot folders skipped");
        let frames: Vec<&CalFrame> = index.files.values().filter_map(|e| e.frame.as_ref()).collect();
        let kinds: Vec<(CalKind, Option<f64>)> = frames.iter().map(|f| (f.kind, f.exposure)).collect();
        assert_eq!(kinds, [(CalKind::Dark, Some(300.0)), (CalKind::Dark, Some(300.0)), (CalKind::Bias, None)]);
        assert_eq!(frames[1].camera, "CCD Simulator");
        assert_eq!((frames[1].gain, frames[1].temp, frames[1].dims), (Some(100.0), Some(-10.1), (4, 4)));
        assert!(frames[1].date_obs.is_some());

        // Unchanged files are not read again; a changed or new one is, a
        // deleted one goes.
        let mut index = index;
        let a = root.join("Dark/300/a.fits").to_string_lossy().into_owned();
        index.files.get_mut(&a).unwrap().frame.as_mut().unwrap().exposure = Some(1.0);
        let b = root.join("Dark/300/b.FIT");
        write(&b, &[("IMAGETYP", "'Bias Frame'".into())]);
        let mut bytes = std::fs::read(&b).unwrap();
        bytes.resize(3 * FITS_BLOCK, 0);
        std::fs::write(&b, bytes).unwrap();
        write(&root.join("Dark/60/c.fits"), &dark("60"));
        std::fs::remove_file(root.join("bias.fts")).unwrap();
        let index = scan(index, &root);
        let frames: Vec<(CalKind, Option<f64>)> =
            index.files.values().filter_map(|e| e.frame.as_ref()).map(|f| (f.kind, f.exposure)).collect();
        assert_eq!(frames, [(CalKind::Dark, Some(1.0)), (CalKind::Bias, None), (CalKind::Dark, Some(60.0))]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rescans_publish_the_summary_and_answer() {
        let dir = temp_dir("task");
        let captures = dir.join("captures");
        write(&captures.join("Calibration/d1.fits"), &dark("300"));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut lib = Library::new(dir.join("library.json"), captures.clone());
        let plan = Plan {
            rev: 4,
            rigs: vec![Rig { profile: "Sim".into(), camera: "CCD Simulator".into(), ..Rig::default() }],
            jobs: vec![Job {
                id: "m31".into(),
                rig: "Sim".into(),
                frames: vec![Frame { exposure: 300.0, count: 5, gain: Some(100.0), temp: Some(-10.0), ..Frame::default() }],
                ..Job::default()
            }],
            ..Plan::default()
        };
        assert_eq!(lib.root(&plan), captures.join("Calibration"));

        assert!(lib.asked(json!("r1"), "rescan", &plan, &tx).is_empty());
        // Asked again while scanning: answered by a second scan.
        assert!(lib.asked(json!("r2"), "rescan", &plan, &tx).is_empty());
        let Some(Msg::Scanned(index)) = rx.recv().await else { panic!("scanned") };
        let (outs, input) = lib.scanned(index, &plan, 1_764_460_000_000, &tx);
        let Input::Library { dir: lib_dir, frames, since } = input else { panic!("{input:?}") };
        assert_eq!((lib_dir.as_str(), frames.len()), (captures.join("Calibration").to_string_lossy().as_ref(), 1));
        assert!(since > 0);
        let texts: Vec<Value> = outs.iter().map(|o| match o {
            Out::Publish { text } => serde_json::from_str(text).unwrap(),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(texts[0]["type"], "junos_sched_library");
        let p = &texts[0]["payload"];
        assert_eq!(p["dir"], captures.join("Calibration").to_string_lossy().as_ref());
        assert_eq!((p["sets"][0]["count"].as_u64(), p["sets"][0]["key"]["kind"].as_str()), (Some(1), Some("dark")));
        assert_eq!((p["missing"][1]["have"].as_u64(), p["missing"][1]["need"].as_u64()), (Some(1), Some(20)));
        assert_eq!(texts[1]["payload"], json!({"req": "r1", "ok": true, "errors": [], "rev": 4}));
        assert_eq!(texts.len(), 2);

        let Some(Msg::Scanned(index)) = rx.recv().await else { panic!("second scan") };
        let (outs, _) = lib.scanned(index, &plan, 0, &tx);
        assert_eq!(outs.len(), 2, "summary and r2's reply");
        assert!(dir.join("library.json").exists());

        let outs = lib.asked(json!("r3"), "forget", &plan, &tx);
        assert!(matches!(&outs[..], [Out::Publish { text }] if text.contains("bad_action")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

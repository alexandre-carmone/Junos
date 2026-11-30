//! ESQ (KStars capture sequence) XML for `SeqFrame` rows: maps the editor's
//! rows and limits onto `junos_sched::esq`'s typed `EsqRow` / `EsqHead`,
//! which writes the document.
//!
//! Callers feed the result into KStars via `capture_load_sequence_file`
//! (Imaging) or `scheduler_save_sequence_file` (Scheduler, Mosaic).

use junos_sched::esq::{build_esq, EsqRow, FlatDuration};

use crate::compat::CameraSnapshot;

use super::limits::SeqLimits;
use super::model::SeqFrame;

/// Generate a minimal ESQ XML from a list of sequence frames.
///
/// `fits_dir` is written into every job's `<FITSDirectory>` (KStars parses it
/// into `SJ_LocalDirectory`, then combines it with the placeholder path). When
/// empty, the element is left empty so KStars keeps its own default location.
/// `target_folder` controls whether the capture path derives its per-target
/// subfolder from the `%t` (target name) placeholder. The scheduler flow bakes
/// the sanitized name straight into `fits_dir` instead, so it passes `false` to
/// drop the `%t` folder and avoid a doubled-up subfolder.
///
/// `limits` is the sequence-wide head (refocus, HFR check, guide drift),
/// which KStars applies to its global options on load. `post_script` is run
/// by KStars after the last frame (`SeqEnd::post_job_script`).
///
/// `camera` resolves what the rows leave to the camera (an unset format) and
/// what KStars wants as an index (ISO). Numbers are written as parsed, so a
/// stray space or decimal can't turn into 0 on KStars' side. Rows must pass
/// `SeqFrame::is_valid` (every caller checks): an unusable exposure or count
/// is written as 0.
pub fn build_esq_xml(
    job_name: &str,
    fits_dir: &str,
    frames: &[SeqFrame],
    limits: &SeqLimits,
    post_script: Option<&str>,
    target_folder: bool,
    camera: &CameraSnapshot,
) -> String {
    let rows: Vec<EsqRow> = frames.iter().enumerate().map(|(i, f)| EsqRow {
        exposure: f.exposure_secs().unwrap_or(0.0),
        // <Format> is a CCD_CAPTURE_FORMAT label, which KStars sets on every
        // frame (`setCaptureFormat` turns all switches off first, so a label
        // the camera doesn't list leaves none on). Unset → the camera's
        // current one; unknown too → no element, KStars leaves it alone.
        format: Some(f.format.trim()).filter(|v| !v.is_empty())
            .or(camera.capture_format.as_deref()).map(str::to_string),
        encoding: match f.encoding.trim() {
            "" => "FITS".to_string(),
            e => e.to_string(),
        },
        bin_x: SeqFrame::bin_n(&f.bin_x).unwrap_or(1),
        bin_y: SeqFrame::bin_n(&f.bin_y).unwrap_or(1),
        temperature: None,
        // KStars looks the name up in the filter wheel's labels (`<Filter>`
        // absent: the wheel stays where it is).
        filter: Some(f.filter.clone()).filter(|v| !v.is_empty()),
        frame_type: f.frame_type.clone(),
        count: f.count_n().unwrap_or(0),
        delay: f.delay_secs().unwrap_or(0),
        target_name: Some(job_name.to_string()).filter(|v| !v.is_empty()),
        post_job_script: post_script.filter(|_| i + 1 == frames.len()).map(str::to_string),
        // 0 follows the Guide module's DitherFrames, N dithers every N frames,
        // -1 never (camerastate.cpp checkDithering / resetDitherCounter).
        guide_dither_per_job: f.dither_per_job().unwrap_or(0),
        fits_directory: fits_dir.to_string(),
        // %t = target name (per-tile job name for mosaics), %F = Filter,
        // %T = frame Type, %e = exposure (adds "_secs"), %D = datetime.
        // The target folder must use %t, NOT %T — %T expands to the frame type
        // (e.g. "Light"), so it never carries the target/mosaic name. Filename
        // pattern: target_filter_type_exposure_date.
        // Without a target folder: Type/Filter/type_filter_exposure, KStars'
        // own ordering — flats land in `Flat/<filter>/`, darks/bias (no filter,
        // so `%F` collapses) in `Dark/` / `Bias/`. Don't add `_secs` (%e
        // already does) nor printf-style `%04d` (not a KStars tag, kept
        // literally); the frame counter comes from <PlaceholderSuffix>.
        placeholder_format: if target_folder { "/%t/%t_%F_%T_%e_%D" } else { "/%T/%F/%T_%F_%e" }.to_string(),
        // KStars auto-appends a `_%s<suffix>` frame counter to every filename;
        // the suffix value is its zero-padding width. Use 4 → `_0001`, `_0002`, …
        placeholder_suffix: 4,
        upload_mode: 0,
        // <ISOIndex> is the position in the camera's CCD_ISO list
        // (`CameraChip::setISOIndex`), not the ISO itself.
        iso_index: camera.iso_options.iter().position(|o| *o == f.iso).map(|i| i as u32),
        // Gain and offset live in a standalone CCD_GAIN / CCD_OFFSET on some
        // drivers, in CCD_CONTROLS ("Gain" / "Offset") on others (ZWO…), and
        // KStars only reads the one the camera has (`cameraGain(propertyMap)`).
        // Both are written: the vector the camera lacks is skipped when the
        // job applies its properties.
        gain: f.gain_value().ok().flatten(),
        offset: f.offset_value().ok().flatten(),
        pre_action: None,
        // KStars switches a job to ADU flat duration as soon as a <Value>
        // element is present (sequencejob.cpp), so only ADU flats carry one;
        // every other row stays Manual.
        flat_duration: match f.flat_adu_target() {
            Some((value, tolerance)) => FlatDuration::Adu { value, tolerance, sky_flat: false },
            None => FlatDuration::Manual,
        },
    }).collect();
    build_esq(&limits.esq_head(), &rows)
}

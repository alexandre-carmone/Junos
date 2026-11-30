//! KStars capture sequence (`.esq`) writer: a typed head and one typed row
//! per `<Job>`, written as KStars' loader reads them
//! (`SequenceQueue::load`, `SequenceJob` constructor, sequencejob.cpp).
//!
//! The layout is the one junos-web has always written (its
//! `sequence_editor::build_esq_xml` is an adapter over `build_esq`), so the
//! output is byte for byte what the Imaging, Mosaic and Scheduler tabs send.
//! The scheduler's own fields (`temperature`, `pre_action`, `sky_flat`) add
//! elements only when set.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// Escape text-node content, so a folder path like `/data/M81 & M82` or an
/// odd filter name can't break the document. Every value lands in element
/// text (never an attribute), where only `&`, `<` and `>` matter — quotes
/// stay literal.
pub fn esc(s: &str) -> Cow<'_, str> {
    if !s.contains(['&', '<', '>']) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

/// A head limit: `<Name enabled='true|false'>value</Name>`. KStars reads the
/// value even when disabled, so a disabled limit still carries one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit<T> {
    pub enabled: bool,
    pub value:   T,
}

impl<T: Default> Default for Limit<T> {
    fn default() -> Self {
        Self { enabled: false, value: T::default() }
    }
}

/// `<HFRCheck>`: the in-sequence HFR check (sequencequeue.cpp).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HfrCheck {
    pub enabled:   bool,
    /// `<HFRDeviation>`: the fixed HFR (algorithm 1).
    pub deviation: f64,
    /// `<HFRCheckAlgorithm>`: 0 last autofocus, 1 fixed, 2 median measure.
    pub algorithm: u8,
    /// `<HFRCheckThreshold>`, in %.
    pub threshold: f64,
    /// `<HFRCheckFrames>`.
    pub frames:    u32,
}

impl Default for HfrCheck {
    fn default() -> Self {
        Self { enabled: false, deviation: 0.5, algorithm: 0, threshold: 10.0, frames: 1 }
    }
}

/// The sequence-wide head. KStars copies it into its global options on every
/// load (`SequenceQueue::setOptions`) and a missing element re-applies the
/// last loaded file's value, so every element is always written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EsqHead {
    /// `<GuideDeviation>`: abort the exposure past this drift, in arcsec.
    pub guide_deviation:              Limit<f64>,
    /// `<GuideStartDeviation>`: wait for the drift to drop below this, arcsec.
    pub guide_start_deviation:        Limit<f64>,
    pub hfr_check:                    HfrCheck,
    /// `<RefocusOnTemperatureDelta>`, in °C.
    pub refocus_on_temperature_delta: Limit<f64>,
    /// `<RefocusEveryN>`, in whole minutes.
    pub refocus_every_n:              Limit<u32>,
    /// `<RefocusOnMeridianFlip enabled='…'/>`.
    pub refocus_on_meridian_flip:     bool,
}

/// KStars' own defaults (kstars.kcfg): everything off.
impl Default for EsqHead {
    fn default() -> Self {
        Self {
            guide_deviation:              Limit { enabled: false, value: 2.0 },
            guide_start_deviation:        Limit { enabled: false, value: 2.0 },
            hfr_check:                    HfrCheck::default(),
            refocus_on_temperature_delta: Limit { enabled: false, value: 1.0 },
            refocus_every_n:              Limit { enabled: false, value: 60 },
            refocus_on_meridian_flip:     false,
        }
    }
}

/// `<Calibration><PreAction>`: what Capture does before a calibration frame
/// (`CAPTURE_PREACTION_*`, capturetypes.h).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreAction {
    /// 2: slew to a wall position, in degrees.
    Wall { az: f64, alt: f64 },
    /// 4: park the mount.
    ParkMount,
}

/// `<FlatDuration>`. KStars switches to ADU as soon as a `<Value>` is present.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlatDuration {
    Manual,
    /// The exposure adapts until the frame mean reaches `value` ± `tolerance`;
    /// `sky_flat` makes KStars follow the sky's brightness (`SJ_SkyFlat`).
    Adu { value: f64, tolerance: f64, sky_flat: bool },
}

/// One `<Job>` row.
#[derive(Clone, Debug, PartialEq)]
pub struct EsqRow {
    /// `<Exposure>`, in seconds.
    pub exposure:           f64,
    /// `<Format>`: a `CCD_CAPTURE_FORMAT` label; `None` leaves the camera's.
    pub format:             Option<String>,
    /// `<Encoding>`: "FITS", "XISF" or "Native".
    pub encoding:           String,
    pub bin_x:              u32,
    pub bin_y:              u32,
    /// `<Temperature force='true'>`: the cooler target, in °C (KStars ignores
    /// the element without `force`).
    pub temperature:        Option<f64>,
    /// `<Filter>`: a filter wheel label; `None` leaves the wheel alone.
    pub filter:             Option<String>,
    /// `<Type>`: "Light", "Dark", "Bias" or "Flat".
    pub frame_type:         String,
    pub count:              u32,
    /// `<Delay>` between frames, in whole seconds (KStars reads it `toInt`).
    pub delay:              u32,
    pub target_name:        Option<String>,
    pub post_job_script:    Option<String>,
    /// `<GuideDitherPerJob>`: 0 the Guide module's frequency, N, -1 never.
    pub guide_dither_per_job: i32,
    pub fits_directory:     String,
    pub placeholder_format: String,
    /// The zero-padding width of the frame counter KStars appends.
    pub placeholder_suffix: u32,
    pub upload_mode:        u32,
    /// `<ISOIndex>`: the position in the camera's `CCD_ISO` list.
    pub iso_index:          Option<u32>,
    /// Written to `CCD_GAIN` / `CCD_OFFSET` and to `CCD_CONTROLS`: KStars
    /// reads the one the camera has.
    pub gain:               Option<f64>,
    pub offset:             Option<f64>,
    /// `None` writes the legacy `<FlatSource>` Manual (no pre-action).
    pub pre_action:         Option<PreAction>,
    pub flat_duration:      FlatDuration,
}

impl Default for EsqRow {
    fn default() -> Self {
        Self {
            exposure:             0.0,
            format:               None,
            encoding:             "FITS".into(),
            bin_x:                1,
            bin_y:                1,
            temperature:          None,
            filter:               None,
            frame_type:           "Light".into(),
            count:                1,
            delay:                0,
            target_name:          None,
            post_job_script:      None,
            guide_dither_per_job: 0,
            fits_directory:       String::new(),
            placeholder_format:   "/%T/%F/%T_%F_%e".into(),
            placeholder_suffix:   4,
            upload_mode:          0,
            iso_index:            None,
            gain:                 None,
            offset:               None,
            pre_action:           None,
            flat_duration:        FlatDuration::Manual,
        }
    }
}

/// The `.esq` head, one element per line.
pub fn head_xml(h: &EsqHead) -> String {
    let flag = |on: bool| if on { "true" } else { "false" };
    format!(
        "<GuideDeviation enabled='{}'>{}</GuideDeviation>\n\
         <GuideStartDeviation enabled='{}'>{}</GuideStartDeviation>\n\
         <HFRCheck enabled='{}'><HFRDeviation>{}</HFRDeviation>\
         <HFRCheckAlgorithm>{}</HFRCheckAlgorithm><HFRCheckThreshold>{}</HFRCheckThreshold>\
         <HFRCheckFrames>{}</HFRCheckFrames></HFRCheck>\n\
         <RefocusOnTemperatureDelta enabled='{}'>{}</RefocusOnTemperatureDelta>\n\
         <RefocusEveryN enabled='{}'>{}</RefocusEveryN>\n\
         <RefocusOnMeridianFlip enabled='{}'/>\n",
        flag(h.guide_deviation.enabled), h.guide_deviation.value,
        flag(h.guide_start_deviation.enabled), h.guide_start_deviation.value,
        flag(h.hfr_check.enabled), h.hfr_check.deviation, h.hfr_check.algorithm,
        h.hfr_check.threshold, h.hfr_check.frames,
        flag(h.refocus_on_temperature_delta.enabled), h.refocus_on_temperature_delta.value,
        flag(h.refocus_every_n.enabled), h.refocus_every_n.value,
        flag(h.refocus_on_meridian_flip),
    )
}

/// One `<PropertyVector>` with a single number element.
fn vector(xml: &mut String, name: &str, element: &str, value: f64) {
    xml.push_str(&format!(
        "<PropertyVector name='{name}'><OneElement name='{element}'>{value}</OneElement></PropertyVector>\n"));
}

fn row_xml(xml: &mut String, r: &EsqRow) {
    xml.push_str("<Job>\n");
    xml.push_str(&format!("<Exposure>{}</Exposure>\n", r.exposure));
    if let Some(format) = &r.format {
        xml.push_str(&format!("<Format>{}</Format>\n", esc(format)));
    }
    xml.push_str(&format!("<Encoding>{}</Encoding>\n", esc(&r.encoding)));
    xml.push_str(&format!("<Binning><X>{}</X><Y>{}</Y></Binning>\n", r.bin_x, r.bin_y));
    xml.push_str("<Frame><X>0</X><Y>0</Y><W>0</W><H>0</H></Frame>\n");
    if let Some(t) = r.temperature {
        xml.push_str(&format!("<Temperature force='true'>{t}</Temperature>\n"));
    }
    if let Some(filter) = &r.filter {
        xml.push_str(&format!("<Filter>{}</Filter>\n", esc(filter)));
    }
    xml.push_str(&format!("<Type>{}</Type>\n", esc(&r.frame_type)));
    xml.push_str(&format!("<Count>{}</Count>\n", r.count));
    xml.push_str(&format!("<Delay>{}</Delay>\n", r.delay));
    if let Some(name) = &r.target_name {
        xml.push_str(&format!("<TargetName>{}</TargetName>\n", esc(name)));
    }
    if let Some(script) = &r.post_job_script {
        xml.push_str(&format!("<PostJobScript>{}</PostJobScript>\n", esc(script)));
    }
    xml.push_str(&format!("<GuideDitherPerJob>{}</GuideDitherPerJob>\n", r.guide_dither_per_job));
    xml.push_str(&format!("<FITSDirectory>{}</FITSDirectory>\n", esc(&r.fits_directory)));
    xml.push_str(&format!("<PlaceholderFormat>{}</PlaceholderFormat>\n", esc(&r.placeholder_format)));
    xml.push_str(&format!("<PlaceholderSuffix>{}</PlaceholderSuffix>\n", r.placeholder_suffix));
    xml.push_str(&format!("<UploadMode>{}</UploadMode>\n", r.upload_mode));
    if let Some(i) = r.iso_index {
        xml.push_str(&format!("<ISOIndex>{i}</ISOIndex>\n"));
    }
    if r.gain.is_some() || r.offset.is_some() {
        xml.push_str("<Properties>\n");
        if let Some(g) = r.gain {
            vector(xml, "CCD_GAIN", "GAIN", g);
        }
        if let Some(o) = r.offset {
            vector(xml, "CCD_OFFSET", "OFFSET", o);
        }
        xml.push_str("<PropertyVector name='CCD_CONTROLS'>");
        if let Some(g) = r.gain {
            xml.push_str(&format!("<OneElement name='Gain'>{g}</OneElement>"));
        }
        if let Some(o) = r.offset {
            xml.push_str(&format!("<OneElement name='Offset'>{o}</OneElement>"));
        }
        xml.push_str("</PropertyVector>\n</Properties>\n");
    } else {
        xml.push_str("<Properties/>\n");
    }
    // KStars reads <PreAction> first, then a <FlatSource> resets the action
    // to none (sequencejob.cpp), so the two never go together.
    let source = match r.pre_action {
        None => "<FlatSource><Type>Manual</Type></FlatSource>".to_string(),
        Some(PreAction::Wall { az, alt }) => format!("<PreAction><Type>2</Type><Az>{az}</Az><Alt>{alt}</Alt></PreAction>"),
        Some(PreAction::ParkMount) => "<PreAction><Type>4</Type></PreAction>".to_string(),
    };
    let duration = match r.flat_duration {
        FlatDuration::Manual => "<FlatDuration><Type>Manual</Type></FlatDuration>".to_string(),
        FlatDuration::Adu { value, tolerance, sky_flat } => format!(
            "<FlatDuration><Type>ADU</Type><Value>{value}</Value><Tolerance>{tolerance}</Tolerance>{}</FlatDuration>",
            if sky_flat { "<SkyFlat>true</SkyFlat>" } else { "" }),
    };
    let legacy_park = if r.pre_action.is_none() {
        "<PreMountPark>false</PreMountPark><PreDomePark>false</PreDomePark>"
    } else {
        ""
    };
    xml.push_str(&format!("<Calibration>{source}{duration}{legacy_park}</Calibration>\n"));
    xml.push_str("</Job>\n");
}

/// The whole `.esq` document.
pub fn build_esq(head: &EsqHead, rows: &[EsqRow]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<SequenceQueue version='2.1'>\n");
    xml.push_str(&head_xml(head));
    for r in rows {
        row_xml(&mut xml, r);
    }
    xml.push_str("</SequenceQueue>\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    // The goldens were written by junos-web's `build_esq_xml` before it
    // became an adapter over `build_esq`; the typed rows below are what the
    // adapter maps those editor rows to.

    fn light(filter: &str, exposure: f64, count: u32) -> EsqRow {
        EsqRow {
            exposure,
            filter: Some(filter.to_string()).filter(|f| !f.is_empty()),
            count,
            target_name: Some("M81 & M82".into()),
            fits_directory: "/data/A&B".into(),
            placeholder_format: "/%t/%t_%F_%T_%e_%D".into(),
            gain: Some(100.0),
            offset: Some(20.0),
            ..EsqRow::default()
        }
    }

    #[test]
    fn lights_golden() {
        let head = EsqHead {
            guide_deviation: Limit { enabled: true, value: 1.5 },
            hfr_check: HfrCheck { enabled: true, deviation: 1.25, algorithm: 2, threshold: 12.5, frames: 3 },
            refocus_on_temperature_delta: Limit { enabled: true, value: 0.5 },
            refocus_every_n: Limit { enabled: true, value: 45 },
            refocus_on_meridian_flip: true,
            ..EsqHead::default()
        };
        let rows = [
            EsqRow { bin_x: 2, bin_y: 2, guide_dither_per_job: 3, ..light("Ha", 300.0, 12) },
            EsqRow { delay: 5, guide_dither_per_job: -1, gain: None, offset: None, ..light("OIII", 180.5, 6) },
            EsqRow {
                format: Some("Mono".into()),
                gain: Some(139.5),
                offset: None,
                post_job_script: Some("/q/junos_panel_off.sh".into()),
                ..light("", 0.25, 3)
            },
        ];
        assert_eq!(build_esq(&head, &rows), include_str!("testdata/esq_lights.esq"));
    }

    #[test]
    fn calibration_golden() {
        let calib = |frame_type: &str, exposure: f64, count: u32| EsqRow {
            exposure,
            count,
            frame_type: frame_type.into(),
            format: Some("Raw 16".into()),
            fits_directory: "/home/u/caps/NGC_7000".into(),
            ..EsqRow::default()
        };
        let rows = [
            EsqRow {
                filter: Some("L".into()),
                flat_duration: FlatDuration::Adu { value: 25000.0, tolerance: 1000.0, sky_flat: false },
                ..calib("Flat", 1.5, 20)
            },
            EsqRow { filter: Some("OIII".into()), gain: Some(100.0), offset: Some(20.0), ..calib("Flat", 0.5, 15) },
            EsqRow { iso_index: Some(1), gain: Some(139.0), ..calib("Dark", 300.0, 20) },
            EsqRow { delay: 3, offset: Some(10.0), post_job_script: Some("/q/a<b>.sh".into()), ..calib("Bias", 0.0, 50) },
        ];
        assert_eq!(build_esq(&EsqHead::default(), &rows), include_str!("testdata/esq_calibration.esq"));
    }

    /// The `<Job>` element of a one-row document.
    fn job(row: EsqRow) -> String {
        let xml = build_esq(&EsqHead::default(), &[row]);
        let start = xml.find("<Job>").unwrap();
        xml[start..xml.find("</SequenceQueue>").unwrap()].to_string()
    }

    #[test]
    fn temperature_is_forced_before_the_filter() {
        let xml = job(EsqRow { temperature: Some(-10.5), filter: Some("L".into()), ..EsqRow::default() });
        assert!(xml.contains("</Frame>\n<Temperature force='true'>-10.5</Temperature>\n<Filter>L</Filter>\n"));
        assert!(!job(EsqRow::default()).contains("<Temperature"));
    }

    #[test]
    fn sky_flat_rides_in_the_adu_duration() {
        let xml = job(EsqRow {
            frame_type: "Flat".into(),
            flat_duration: FlatDuration::Adu { value: 30000.0, tolerance: 1500.0, sky_flat: true },
            ..EsqRow::default()
        });
        assert!(xml.contains(
            "<FlatDuration><Type>ADU</Type><Value>30000</Value><Tolerance>1500</Tolerance><SkyFlat>true</SkyFlat></FlatDuration>"));
    }

    #[test]
    fn pre_action_replaces_the_legacy_flat_source() {
        let wall = job(EsqRow { pre_action: Some(PreAction::Wall { az: 123.5, alt: 75.0 }), ..EsqRow::default() });
        assert!(wall.contains(
            "<Calibration><PreAction><Type>2</Type><Az>123.5</Az><Alt>75</Alt></PreAction>\
             <FlatDuration><Type>Manual</Type></FlatDuration></Calibration>\n"));
        let park = job(EsqRow { pre_action: Some(PreAction::ParkMount), ..EsqRow::default() });
        assert!(park.contains(
            "<Calibration><PreAction><Type>4</Type></PreAction><FlatDuration><Type>Manual</Type></FlatDuration></Calibration>\n"));
        for xml in [wall, park] {
            assert!(!xml.contains("FlatSource") && !xml.contains("PreMountPark"));
        }
    }

    #[test]
    fn dither_never_is_minus_one() {
        assert!(job(EsqRow { guide_dither_per_job: -1, ..EsqRow::default() })
            .contains("<GuideDitherPerJob>-1</GuideDitherPerJob>\n"));
    }

    #[test]
    fn head_round_trips_through_json() {
        let head = EsqHead { refocus_every_n: Limit { enabled: true, value: 30 }, ..EsqHead::default() };
        let json = serde_json::to_string(&head).unwrap();
        assert_eq!(serde_json::from_str::<EsqHead>(&json).unwrap(), head);
        // A partial head keeps KStars' defaults for the rest.
        let partial: EsqHead = serde_json::from_str(r#"{"refocus_on_meridian_flip":true}"#).unwrap();
        assert_eq!(partial, EsqHead { refocus_on_meridian_flip: true, ..EsqHead::default() });
    }
}

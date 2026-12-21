//! `get_radar_nowcast`: the Keflavík ("South West") precipitation radar on en.vedur.is, with
//! eldri.vedur.is as the fallback when the English host does not answer.
//!
//! Frames are the public 540×383 PNGs at `/photos/radar_sv/YYMMDD_HHMM.png` (UTC, every five
//! minutes). They carry no georeference. The projection below is a one-standard-parallel Lambert
//! conformal conic fitted to the coastline and the graticule: about 0.54 km per pixel, median
//! coastline error 0 px, 90th percentile about 2.5 px (about 1.3 km). Every frame is checked for
//! size, legend colours and coastline landmarks before any reading is returned.
//!
//! The pictures are reflectivity, not precipitation at the ground, and they cannot tell sleet
//! from rain. IMO's website terms allow reuse, including commercial use, when the office and the
//! download time are credited. That is not the CC BY 4.0 licence of the documented APIs.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use mcp_runtime::Fail;
use serde_json::{Map, Value, json};

use crate::http::{self, FetchError, Fetched, VEDUR_ELDRI, VEDUR_EN};
use crate::output::{self, Output, fetch_failure, timestamp};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;

const HTML: &str = "text/html, application/xhtml+xml;q=0.9, */*;q=0.8";

const PNG: &str = "image/png, */*;q=0.8";

const FRAME_W: usize = 540;

const FRAME_H: usize = 383;

/// Rows above this are the title strip and are not radar.
const MAP_TOP: usize = 16;

/// Rows from here down are the legend, the logo and the date.
const MAP_BOTTOM: usize = 335;

const LEGEND_Y: usize = 358;

/// A legend swatch may differ from the reference colour by at most this L1 distance.
const LEGEND_TOLERANCE: i32 = 24;

/// Motion is one shift over this many kilometres around the point, as in the reference fit.
const MOTION_MARGIN_KM: f64 = 65.0;

const ECHO_DBZ: f32 = 13.0;

const HEAVY_DBZ: f32 = 20.0;

/// Below this ground speed an arrival time is not estimated.
const MIN_SPEED_KMH: f64 = 5.0;

const ETA_MINUTES: i32 = 120;

/// WGS84. `SCALE` is pixels per metre of the projected coordinates.
const LON0: f64 = -19.791141310347765;
const LAT1: f64 = 63.979109577679765;
const SCALE: f64 = 0.0018570089795469156;
const X0: f64 = 437.38976030576436;
const Y0: f64 = 234.16625938676628;
const EARTH_A: f64 = 6_378_137.0;
const FLATTENING: f64 = 1.0 / 298.257223563;

/// `(x, red, green, blue, centre dBZ)` of the seven legend swatches.
const LEGEND: [(usize, u8, u8, u8, f64); 7] = [
    (269, 2, 2, 124, 5.0),
    (306, 19, 141, 251, 10.5),
    (344, 7, 249, 213, 16.5),
    (381, 83, 173, 8, 25.0),
    (418, 248, 249, 0, 32.5),
    (456, 254, 102, 0, 40.0),
    (493, 170, 0, 0, 50.0),
];

/// Coastline pixels that must stay black. A moved or cropped map fails the landmark check.
const LANDMARKS: [(usize, usize); 64] = [
    (63, 41),
    (72, 61),
    (82, 26),
    (85, 66),
    (98, 59),
    (100, 33),
    (107, 51),
    (121, 20),
    (128, 49),
    (131, 28),
    (143, 21),
    (160, 57),
    (170, 244),
    (170, 257),
    (171, 221),
    (174, 205),
    (175, 59),
    (175, 233),
    (184, 215),
    (187, 228),
    (189, 62),
    (191, 19),
    (193, 258),
    (200, 57),
    (200, 229),
    (202, 87),
    (208, 100),
    (209, 77),
    (213, 218),
    (217, 110),
    (217, 124),
    (225, 216),
    (229, 260),
    (230, 159),
    (232, 125),
    (234, 202),
    (236, 111),
    (236, 140),
    (244, 120),
    (245, 162),
    (246, 148),
    (247, 175),
    (251, 109),
    (253, 195),
    (254, 253),
    (257, 153),
    (260, 185),
    (262, 104),
    (266, 262),
    (274, 149),
    (286, 148),
    (293, 254),
    (300, 243),
    (308, 252),
    (316, 239),
    (339, 270),
    (352, 264),
    (354, 276),
    (365, 288),
    (375, 296),
    (382, 307),
    (404, 324),
    (430, 324),
    (443, 326),
];

const COMPASS_EN: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];

const COMPASS_IS: [&str; 8] = [
    "norðan",
    "norðaustan",
    "austan",
    "suðaustan",
    "sunnan",
    "suðvestan",
    "vestan",
    "norðvestan",
];

/// `(minimum dBZ, category, rough rain mm/h)`. Marshall–Palmer `Z = 200 R^1.6`, rain only.
const CLASSES: [(f64, &str, &str); 8] = [
    (
        45.0,
        "very heavy precipitation, possibly thunderstorm",
        ">24",
    ),
    (35.0, "very heavy precipitation", "6-24"),
    (30.0, "heavy precipitation", "3-6"),
    (20.0, "moderate precipitation", "0.6-3"),
    (13.0, "light precipitation", "0.15-0.6"),
    (8.0, "very light precipitation", "0.07-0.15"),
    (2.0, "weak echo", "<0.07"),
    (-99.0, "no echo", "0"),
];

const LIMITATIONS: [&str; 3] = [
    "Radar shows reflectivity (dBZ), not precipitation at the ground, and cannot tell sleet from rain.",
    "The Keflavík beam is high above the ground at long range; mountain clutter (Reykjanes, Esja) can look like precipitation.",
    "Motion is one shift for the area around the point. Precipitation can form and fade. ETA is minutes after the frame time, not after now.",
];

const RADAR_NAME: &str = "Keflavík (Miðnesheiði), South West";

const NOT_PNG: Fail =
    Fail::Safe("The Keflavík radar frame was not a readable PNG. No reading was made.");

const SIZE: Fail = Fail::Safe(
    "The Keflavík radar image is no longer 540 by 383. The source format changed; no reading was made.",
);

const COLOUR_SCALE: Fail =
    Fail::Safe("The Keflavík radar colour scale changed. No reading was made.");

const COAST: Fail = Fail::Safe(
    "The Keflavík radar coastline no longer matches the map reference. The image may have moved; no reading was made.",
);

const PAGE: Fail = Fail::Safe(
    "The Keflavík radar page no longer lists South West frames in the expected way. No reading was made.",
);

const COVERAGE: Fail =
    Fail::Safe("That point is outside the Keflavík (South West) radar image. No reading was made.");

const FUTURE: Fail = Fail::Safe(
    "That radar time is in the future. Frames are published a few minutes after their UTC timestamp.",
);

const NO_FRAME: Fail = Fail::Safe(
    "That Keflavík radar frame is not available. Frames are published a few minutes after their UTC timestamp and older frames are removed.",
);

const REFUSED: Fail = Fail::Safe("Veðurstofa Íslands refused the Keflavík radar request.");

const FEW_FRAMES: &str = "Fewer than two radar frames, so motion was not estimated.";

const NO_MOTION: &str = "The radar frames are not comparable (no clear motion).";

pub struct Query {
    pub latitude: f64,
    pub longitude: f64,
    pub label: Option<String>,
    pub radius_km: i64,
    pub at: Option<DateTime<Utc>>,
}

struct Lambert {
    n: f64,
    ff: f64,
    rho0: f64,
    e: f64,
}

fn lambert() -> &'static Lambert {
    static GEO: LazyLock<Lambert> = LazyLock::new(|| {
        let e = (FLATTENING * (2.0 - FLATTENING)).sqrt();
        let phi1 = LAT1.to_radians();
        let m1 = phi1.cos() / (1.0 - e * e * phi1.sin().powi(2)).sqrt();
        let n = phi1.sin();
        let t = tfun(phi1, e);
        let ff = m1 / (n * t.powf(n));
        Lambert {
            n,
            ff,
            rho0: EARTH_A * ff * t.powf(n),
            e,
        }
    });
    &GEO
}

fn tfun(phi: f64, e: f64) -> f64 {
    let s = phi.sin();
    (std::f64::consts::FRAC_PI_4 - phi / 2.0).tan()
        / (((1.0 - e * s) / (1.0 + e * s)).powf(e / 2.0))
}

fn px_per_km() -> f64 {
    SCALE * 1000.0
}

/// Continuous pixel coordinates. Pixel `i` covers `[i, i+1)`.
fn lonlat_to_px(lon: f64, lat: f64) -> Option<(f64, f64)> {
    let geo = lambert();
    let rho = EARTH_A * geo.ff * tfun(lat.to_radians(), geo.e).powf(geo.n);
    let th = geo.n * (lon - LON0).to_radians();
    let x = rho * th.sin();
    let y = geo.rho0 - rho * th.cos();
    let px = X0 + SCALE * x;
    let py = Y0 - SCALE * y;
    (px.is_finite() && py.is_finite()).then_some((px, py))
}

fn px_to_lonlat(px: f64, py: f64) -> Option<(f64, f64)> {
    let geo = lambert();
    let x = (px - X0) / SCALE;
    let y = (Y0 - py) / SCALE;
    let rho = x.hypot(geo.rho0 - y).copysign(geo.n);
    let th = x.atan2(geo.rho0 - y);
    let t = (rho / (EARTH_A * geo.ff)).powf(1.0 / geo.n);
    let mut phi = std::f64::consts::FRAC_PI_2 - 2.0 * t.atan();

    for _ in 0..8 {
        let s = phi.sin();
        phi = std::f64::consts::FRAC_PI_2
            - 2.0 * (t * ((1.0 - geo.e * s) / (1.0 + geo.e * s)).powf(geo.e / 2.0)).atan();
    }
    let lon = LON0 + th.to_degrees() / geo.n;
    let lat = phi.to_degrees();
    (lon.is_finite() && lat.is_finite()).then_some((lon, lat))
}

fn in_map(px: f64, py: f64) -> bool {
    (0.0..FRAME_W as f64).contains(&px) && (MAP_TOP as f64..MAP_BOTTOM as f64).contains(&py)
}

fn project(lon: f64, lat: f64) -> Option<(f64, f64)> {
    let (px, py) = lonlat_to_px(lon, lat)?;
    in_map(px, py).then_some((px, py))
}

fn haversine_km(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let p1 = lat1.to_radians();
    let p2 = lat2.to_radians();
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * 6371.0 * a.sqrt().asin()
}

/// Direction of travel from point 1 to point 2, degrees clockwise from north.
fn bearing_deg(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let p1 = lat1.to_radians();
    let p2 = lat2.to_radians();
    let dl = (lon2 - lon1).to_radians();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (y.atan2(x).to_degrees() + 360.0).rem_euclid(360.0)
}

fn compass_index(deg: f64) -> usize {
    let shifted = (deg + 22.5).rem_euclid(360.0);
    ((shifted / 45.0).floor() as usize).min(7)
}

fn classify(dbz: f64) -> (&'static str, &'static str) {
    for (minimum, name, rain) in CLASSES {
        if dbz >= minimum {
            return (name, rain);
        }
    }
    (CLASSES[7].1, CLASSES[7].2)
}

/// Marshall–Palmer rain rate, mm/h. Zero at and below 0 dBZ.
fn mmh(dbz: f64) -> f64 {
    if dbz > 0.0 {
        (10f64.powf(dbz / 10.0) / 200.0).powf(1.0 / 1.6)
    } else {
        0.0
    }
}

fn json_round(value: f64, digits: i32) -> Value {
    let scale = 10f64.powi(digits);
    let rounded = (value * scale).round() / scale;
    serde_json::Number::from_f64(rounded)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn utc_minute(at: DateTime<Utc>) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    )
}

fn format_stamp(at: DateTime<Utc>) -> String {
    format!(
        "{:02}{:02}{:02}_{:02}{:02}",
        at.year().rem_euclid(100),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    )
}

fn parse_stamp(name: &str) -> Option<DateTime<Utc>> {
    if name.len() != 11 || name.as_bytes().get(6) != Some(&b'_') {
        return None;
    }
    let year: i32 = name[0..2].parse().ok()?;
    let month: u32 = name[2..4].parse().ok()?;
    let day: u32 = name[4..6].parse().ok()?;
    let hour: u32 = name[7..9].parse().ok()?;
    let minute: u32 = name[9..11].parse().ok()?;
    Utc.with_ymd_and_hms(2000 + year, month, day, hour, minute, 0)
        .single()
}

fn floor_five_minutes(at: DateTime<Utc>) -> DateTime<Utc> {
    let minute = at.minute() / 5 * 5;
    at.date_naive()
        .and_hms_opt(at.hour(), minute, 0)
        .map_or(at, |naive| DateTime::from_naive_utc_and_offset(naive, Utc))
}

fn page_url() -> String {
    format!("{VEDUR_EN}/weather/observations/radar/")
}

/// The English radar path is absent on the older host; the Icelandic listing uses the same
/// `radarsv` / `photos/radar_sv` markup.
fn fallback_page_url() -> String {
    format!("{VEDUR_ELDRI}/vedur/athuganir/vedurradar/")
}

fn frame_url(at: DateTime<Utc>) -> String {
    format!("{VEDUR_EN}/photos/radar_sv/{}.png", format_stamp(at))
}

fn fallback_frame_url(at: DateTime<Utc>) -> String {
    format!("{VEDUR_ELDRI}/photos/radar_sv/{}.png", format_stamp(at))
}

/// GET `primary`, and only after a connection failure, timeout or 5xx, GET `fallback`.
/// A 4xx answer or a redirect stays on the primary host. Redirects are never followed.
async fn get_with_fallback(
    http: &http::Http,
    primary: &str,
    fallback: &str,
    accept: &str,
) -> Result<(Fetched, String), FetchError> {
    match http.get(primary, accept, MAX_BYTES).await {
        Ok(fetched) => Ok((fetched, primary.to_owned())),
        Err(FetchError::Unavailable) => {
            let fetched = http.get(fallback, accept, MAX_BYTES).await?;
            Ok((fetched, fallback.to_owned()))
        }
        Err(error) => Err(error),
    }
}

/// The South West block of the radar page: `'url' : 'radarsv' … 'mapCtrl'`.
fn radarsv_section(html: &str) -> Option<&str> {
    let mut search = html;

    while let Some(index) = search.find("'url'") {
        let after = search[index + 5..].trim_start();
        if let Some(after) = after.strip_prefix(':') {
            let after = after.trim_start();
            if let Some(after) = after.strip_prefix("'radarsv'") {
                let end = after.find("'mapCtrl'")?;
                return Some(&after[..end]);
            }
        }
        search = &search[index + 5..];
    }
    None
}

fn stamp_prefix(text: &str) -> Option<DateTime<Utc>> {
    let end = text.find(".png")?;
    let name = text.get(..end)?;
    (name.len() == 11).then(|| parse_stamp(name)).flatten()
}

fn list_frames(html: &str) -> Option<Vec<DateTime<Utc>>> {
    let section = radarsv_section(html)?;
    let marker = "/photos/radar_sv/";
    let mut names = BTreeSet::new();
    let mut rest = section;

    while let Some(index) = rest.find(marker) {
        let after = &rest[index + marker.len()..];
        if let Some(stamp) = stamp_prefix(after) {
            names.insert(stamp);
        }
        rest = after;
    }
    (!names.is_empty()).then(|| names.into_iter().collect())
}

struct Image {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Image {
    fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let index = (y * self.width + x) * 3;
        [self.rgb[index], self.rgb[index + 1], self.rgb[index + 2]]
    }
}

fn decode(bytes: &[u8]) -> Result<Image, Fail> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    // A small PNG can claim a huge frame. Stay well above 540×383 RGBA and refuse the rest.
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    let mut reader = decoder.read_info().map_err(|_| NOT_PNG)?;
    let size = reader.output_buffer_size().ok_or(NOT_PNG)?;
    let mut buffer = vec![0; size];
    let info = reader.next_frame(&mut buffer).map_err(|_| NOT_PNG)?;
    let width = info.width as usize;
    let height = info.height as usize;
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        _ => return Err(NOT_PNG),
    };

    if width == 0 || height == 0 || info.line_size < width * channels {
        return Err(NOT_PNG);
    }
    let mut rgb = Vec::with_capacity(width * height * 3);

    for y in 0..height {
        let row = y * info.line_size;
        for x in 0..width {
            let index = row + x * channels;
            let pixel = buffer.get(index..index + channels).ok_or(NOT_PNG)?;
            let (red, green, blue) = match channels {
                1 => (pixel[0], pixel[0], pixel[0]),
                2 => (pixel[0], pixel[0], pixel[0]),
                3 => (pixel[0], pixel[1], pixel[2]),
                _ => (pixel[0], pixel[1], pixel[2]),
            };
            rgb.extend([red, green, blue]);
        }
    }
    Ok(Image { width, height, rgb })
}

/// Size, then legend colours, then the coastline. The first failure is the error.
fn check_format(image: &Image) -> Result<usize, Fail> {
    if image.width != FRAME_W || image.height != FRAME_H {
        return Err(SIZE);
    }

    for (x, red, green, blue, _) in LEGEND {
        let [got_r, got_g, got_b] = image.pixel(x, LEGEND_Y);
        let distance = (i32::from(got_r) - i32::from(red)).abs()
            + (i32::from(got_g) - i32::from(green)).abs()
            + (i32::from(got_b) - i32::from(blue)).abs();

        if distance > LEGEND_TOLERANCE {
            return Err(COLOUR_SCALE);
        }
    }
    let hits = LANDMARKS
        .iter()
        .filter(|&&(x, y)| black_near(image, x, y))
        .count();

    if (hits as f64) < 0.6 * LANDMARKS.len() as f64 {
        return Err(COAST);
    }
    Ok(hits)
}

fn black_near(image: &Image, x: usize, y: usize) -> bool {
    let y0 = y.saturating_sub(1);
    let x0 = x.saturating_sub(1);
    let y1 = (y + 2).min(image.height);
    let x1 = (x + 2).min(image.width);

    for yy in y0..y1 {
        for xx in x0..x1 {
            let [red, green, blue] = image.pixel(xx, yy);

            if u16::from(red) + u16::from(green) + u16::from(blue) <= 30 {
                return true;
            }
        }
    }
    false
}

/// Distance from an RGB colour to the legend ramp, and the dBZ interpolated along it.
fn ramp(red: f64, green: f64, blue: f64) -> (f64, f64) {
    let mut best_distance = 1.0e9;
    let mut best = 0.0;

    for index in 0..LEGEND.len() - 1 {
        let (_, r0, g0, b0, dbz0) = LEGEND[index];
        let (_, r1, g1, b1, dbz1) = LEGEND[index + 1];
        let start = [f64::from(r0), f64::from(g0), f64::from(b0)];
        let end = [f64::from(r1), f64::from(g1), f64::from(b1)];
        let delta = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
        let length = delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2];
        let mut t = ((red - start[0]) * delta[0]
            + (green - start[1]) * delta[1]
            + (blue - start[2]) * delta[2])
            / length;
        t = t.clamp(0.0, 1.0);
        let projected = [
            start[0] + t * delta[0],
            start[1] + t * delta[1],
            start[2] + t * delta[2],
        ];
        let distance = (red - projected[0])
            .hypot(green - projected[1])
            .hypot(blue - projected[2]);

        if distance < best_distance {
            best_distance = distance;
            best = dbz0 + t * (dbz1 - dbz0);
        }
    }
    (best_distance, best)
}

struct Field {
    width: usize,
    height: usize,
    /// NaN is overlay (coast, roads, graticule, labels) or the title and legend strips.
    dbz: Vec<f32>,
}

impl Field {
    fn get(&self, x: i32, y: i32) -> Option<f32> {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return None;
        }
        Some(self.dbz[y as usize * self.width + x as usize])
    }
}

fn to_field(image: &Image) -> Field {
    let mut dbz = vec![f32::NAN; image.width * image.height];

    for y in MAP_TOP..MAP_BOTTOM.min(image.height) {
        for x in 0..image.width {
            let [red_u, green_u, blue_u] = image.pixel(x, y);
            let red = f64::from(red_u);
            let green = f64::from(green_u);
            let blue = f64::from(blue_u);
            let max = red.max(green).max(blue);
            let min = red.min(green).min(blue);
            let (distance, along) = ramp(red, green, blue);
            let value = if distance < 38.0 {
                along as f32
            } else if blue - red > 30.0 && (red - green).abs() < 14.0 && blue > 130.0 {
                1.0
            } else if max - min < 12.0 && max >= 200.0 {
                0.0
            } else {
                f32::NAN
            };
            dbz[y * image.width + x] = value;
        }
    }
    Field {
        width: image.width,
        height: image.height,
        dbz,
    }
}

struct Sample {
    p75: Option<f32>,
    max: Option<f32>,
    valid: usize,
}

/// 75th percentile of the valid pixels in the 7×7 window, and the window maximum.
fn sample(field: &Field, px: f64, py: f64) -> Sample {
    let x = px as i32;
    let y = py as i32;
    let mut values = Vec::with_capacity(49);

    for yy in (y - 3)..=(y + 3) {
        for xx in (x - 3)..=(x + 3) {
            if let Some(value) = field.get(xx, yy)
                && !value.is_nan()
            {
                values.push(value);
            }
        }
    }
    let valid = values.len();

    if valid < 8 {
        return Sample {
            p75: None,
            max: None,
            valid,
        };
    }
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    Sample {
        p75: Some(percentile_75(&mut values)),
        max: Some(max),
        valid,
    }
}

/// NumPy's linear percentile: index `(n - 1) * 0.75` between the sorted samples.
fn percentile_75(values: &mut [f32]) -> f32 {
    values.sort_by(f32::total_cmp);
    let last = values.len() - 1;
    let index = last as f64 * 0.75;
    let low = index.floor() as usize;
    let high = index.ceil() as usize;
    let fraction = index - low as f64;
    (f64::from(values[low]) + (f64::from(values[high]) - f64::from(values[low])) * fraction) as f32
}

struct Prepared {
    w: usize,
    h: usize,
    values: Vec<f32>,
    valid: Vec<bool>,
}

fn motion_roi(px: f64, py: f64) -> (usize, usize, usize, usize) {
    let margin = MOTION_MARGIN_KM * px_per_km();
    let x0 = (px - margin).max(0.0) as usize;
    let y0 = (py - margin).max(MAP_TOP as f64) as usize;
    let x1 = ((px + margin).min(FRAME_W as f64) as usize).max(x0);
    let y1 = ((py + margin).min(MAP_BOTTOM as f64) as usize).max(y0);
    (x0, y0, x1, y1)
}

fn prepare(field: &Field, roi: (usize, usize, usize, usize)) -> Prepared {
    let (x0, y0, x1, y1) = roi;
    let w = x1 - x0;
    let h = y1 - y0;
    let mut values = vec![0.0; w * h];
    let mut valid = vec![false; w * h];

    for row in 0..h {
        for col in 0..w {
            let source = field.dbz[(y0 + row) * field.width + x0 + col];
            if source.is_finite() {
                let index = row * w + col;
                valid[index] = true;
                values[index] = source.clamp(0.0, 40.0);
            }
        }
    }
    Prepared {
        w,
        h,
        values,
        valid,
    }
}

/// Mean absolute dBZ error of the overlap, and how many echo pixels it used.
/// `dx, dy` is the shift such that `new(p)` is compared with `old(p - d)`.
fn shift_cost(new: &Prepared, old: &Prepared, dx: i32, dy: i32) -> Option<(f64, usize)> {
    let w = new.w as i32;
    let h = new.h as i32;
    let ys0 = dy.max(0);
    let ys1 = h + dy.min(0);
    let xs0 = dx.max(0);
    let xs1 = w + dx.min(0);

    if ys1 - ys0 < 40 || xs1 - xs0 < 40 {
        return None;
    }
    let width = new.w;
    let len = (xs1 - xs0) as usize;
    let mut sum = 0.0;
    let mut count = 0usize;

    for y in ys0..ys1 {
        let ny = y as usize * width + xs0 as usize;
        let oy = (y - dy) as usize * width + (xs0 - dx) as usize;
        let left = &new.values[ny..ny + len];
        let right = &old.values[oy..oy + len];
        let left_ok = &new.valid[ny..ny + len];
        let right_ok = &old.valid[oy..oy + len];

        for index in 0..len {
            let a = left[index];
            let b = right[index];

            if left_ok[index] && right_ok[index] && (a > 3.0 || b > 3.0) {
                sum += f64::from((a - b).abs());
                count += 1;
            }
        }
    }
    (count >= 300).then_some((sum / count as f64, count))
}

struct Candidate {
    lag_min: f64,
    dx: i32,
    dy: i32,
    cost: f64,
    cost0: f64,
    n: usize,
}

fn best_shift(new: &Prepared, old: &Prepared, radius: i32) -> Option<(f64, i32, i32)> {
    let mut best_cost = 1.0e9;
    let mut best_dx = 0;
    let mut best_dy = 0;
    let mut dy = -radius;

    while dy <= radius {
        let mut dx = -radius;

        while dx <= radius {
            if let Some((cost, _)) = shift_cost(new, old, dx, dy)
                && cost < best_cost
            {
                best_cost = cost;
                best_dx = dx;
                best_dy = dy;
            }
            dx += 2;
        }
        dy += 2;
    }

    if best_cost > 1.0e8 {
        return None;
    }

    for dy in (best_dy - 2)..=(best_dy + 2) {
        for dx in (best_dx - 2)..=(best_dx + 2) {
            if let Some((cost, _)) = shift_cost(new, old, dx, dy)
                && cost < best_cost
            {
                best_cost = cost;
                best_dx = dx;
                best_dy = dy;
            }
        }
    }
    Some((best_cost, best_dx, best_dy))
}

/// One vector for the area. Frames are old to new. Lags are 15 and 30 minutes when present.
fn estimate_motion(
    frames: &[Frame],
    roi: (usize, usize, usize, usize),
) -> Result<Candidate, &'static str> {
    let Some(newest) = frames.last() else {
        return Err(FEW_FRAMES);
    };
    let new = prepare(&newest.field, roi);
    let mut candidates = Vec::new();

    for minutes in [15_i64, 30] {
        let Some(then) = newest.stamp.checked_sub_signed(Duration::minutes(minutes)) else {
            continue;
        };
        let Some(older) = frames.iter().find(|frame| frame.stamp == then) else {
            continue;
        };
        let lag_min = (newest.stamp - older.stamp).num_seconds() as f64 / 60.0;

        if lag_min < 8.0 {
            continue;
        }
        let old = prepare(&older.field, roi);
        let Some((cost0, n)) = shift_cost(&new, &old, 0, 0) else {
            continue;
        };

        if n < 400 {
            continue;
        }
        let radius = if lag_min <= 20.0 { 40 } else { 60 };
        let Some((cost, dx, dy)) = best_shift(&new, &old, radius) else {
            continue;
        };
        candidates.push(Candidate {
            lag_min,
            dx,
            dy,
            cost,
            cost0,
            n,
        });
    }

    if candidates.is_empty() {
        return Err(FEW_FRAMES);
    }
    let good: Vec<&Candidate> = candidates
        .iter()
        .filter(|candidate| {
            candidate.cost < 0.85 * candidate.cost0
                || (candidate.dx == 0 && candidate.dy == 0 && candidate.cost0 < 3.0)
        })
        .collect();
    // The reference keeps the lag that overlaps the most echo pixels; ties keep the earlier one.
    good.into_iter()
        .max_by_key(|candidate| candidate.n)
        .map(|candidate| Candidate {
            lag_min: candidate.lag_min,
            dx: candidate.dx,
            dy: candidate.dy,
            cost: candidate.cost,
            cost0: candidate.cost0,
            n: candidate.n,
        })
        .ok_or(NO_MOTION)
}

struct Motion {
    speed_kmh: f64,
    toward_deg: f64,
    lag_min: f64,
    vx: f64,
    vy: f64,
}

fn motion_of(frames: &[Frame], px: f64, py: f64) -> Result<Motion, &'static str> {
    let candidate = estimate_motion(frames, motion_roi(px, py))?;
    let (lon0, lat0) = px_to_lonlat(px, py).ok_or(NO_MOTION)?;
    let (lon1, lat1) = px_to_lonlat(px + f64::from(candidate.dx), py + f64::from(candidate.dy))
        .ok_or(NO_MOTION)?;
    let distance = haversine_km(lon0, lat0, lon1, lat1);
    Ok(Motion {
        speed_kmh: distance / candidate.lag_min * 60.0,
        toward_deg: bearing_deg(lon0, lat0, lon1, lat1),
        lag_min: candidate.lag_min,
        vx: f64::from(candidate.dx) / candidate.lag_min,
        vy: f64::from(candidate.dy) / candidate.lag_min,
    })
}

struct Nearest {
    km: f64,
    bearing: f64,
    dbz: f64,
}

fn nearest(
    field: &Field,
    px: f64,
    py: f64,
    lon: f64,
    lat: f64,
    threshold: f32,
    radius_km: f64,
) -> Option<Nearest> {
    let limit = radius_km * px_per_km();
    let mut best: Option<(f64, usize, usize)> = None;

    for y in 0..field.height {
        for x in 0..field.width {
            let value = field.dbz[y * field.width + x];

            // NaN is not an echo. `>=` is false for NaN, and so is `<`.
            if !value.is_finite() || value < threshold {
                continue;
            }
            let distance = (x as f64 + 0.5 - px).hypot(y as f64 + 0.5 - py);

            if distance <= limit
                && best.is_none_or(|(best_distance, _, _)| distance < best_distance)
            {
                best = Some((distance, x, y));
            }
        }
    }
    let (_, x, y) = best?;
    let (lon2, lat2) = px_to_lonlat(x as f64 + 0.5, y as f64 + 0.5)?;
    Some(Nearest {
        km: haversine_km(lon, lat, lon2, lat2),
        bearing: bearing_deg(lon, lat, lon2, lat2),
        dbz: f64::from(field.dbz[y * field.width + x]),
    })
}

/// Minutes after the frame until the upwind ray meets `threshold`, or none within 120 minutes.
fn eta(field: &Field, px: f64, py: f64, vx: f64, vy: f64, threshold: f32) -> Option<i32> {
    for minute in 0..=ETA_MINUTES {
        let qx = px - vx * f64::from(minute);
        let qy = py - vy * f64::from(minute);

        if !(0.0 <= qx && qx < FRAME_W as f64 && MAP_TOP as f64 <= qy && qy < MAP_BOTTOM as f64) {
            return None;
        }
        let ix = qx as i32;
        let iy = qy as i32;
        let mut highest = f32::NEG_INFINITY;
        let mut any = false;

        for y in (iy - 2)..=(iy + 2) {
            for x in (ix - 2)..=(ix + 2) {
                if let Some(value) = field.get(x, y)
                    && !value.is_nan()
                {
                    any = true;
                    highest = highest.max(value);
                }
            }
        }

        if any && highest >= threshold {
            return Some(minute);
        }
    }
    None
}

struct Frame {
    stamp: DateTime<Utc>,
    field: Field,
}

fn attribution(at: DateTime<Utc>) -> String {
    format!(
        "Heimild: Veðurstofa Íslands (vedur.is), sótt {} UTC. Radar is reflectivity (dBZ), not precipitation at the ground, and cannot tell sleet from rain. Terms: https://en.vedur.is/about-imo/the-web/conditions. Selected and formatted by vedur-mcp; IMO is not responsible for this processing.",
        utc_minute(at)
    )
}

fn echo_json(sample: &Sample) -> Value {
    let Some(p75) = sample.p75 else {
        return json!({
            "dbz": null,
            "dbz_max": null,
            "valid_pixels": sample.valid,
            "intensity": "unknown",
            "rain_mm_h": null,
            "rain_mm_h_range": null,
            "unknown": true,
        });
    };
    let (intensity, range) = classify(f64::from(p75));
    json!({
        "dbz": json_round(f64::from(p75), 1),
        "dbz_max": sample.max.map(|value| json_round(f64::from(value), 1)).unwrap_or(Value::Null),
        "valid_pixels": sample.valid,
        "intensity": intensity,
        "rain_mm_h": json_round(mmh(f64::from(p75)), 2),
        "rain_mm_h_range": range,
        "unknown": false,
    })
}

fn nearest_json(nearest: Option<Nearest>, threshold: i64) -> Value {
    let Some(nearest) = nearest else {
        return Value::Null;
    };
    let sector = compass_index(nearest.bearing);
    json!({
        "threshold_dbz": threshold,
        "distance_km": json_round(nearest.km, 1),
        "bearing_deg": nearest.bearing.round() as i64,
        "compass": COMPASS_EN[sector],
        "direction": COMPASS_IS[sector],
        "dbz": json_round(nearest.dbz, 1),
    })
}

fn motion_json(motion: &Result<Motion, &'static str>) -> Value {
    match motion {
        Ok(motion) => {
            let sector = compass_index(motion.toward_deg);
            let from = compass_index((motion.toward_deg + 180.0).rem_euclid(360.0));
            json!({
                "ok": true,
                "speed_kmh": json_round(motion.speed_kmh, 1),
                "toward_deg": motion.toward_deg.round() as i64,
                "toward_compass": COMPASS_EN[sector],
                "toward_direction": COMPASS_IS[sector],
                "from_compass": COMPASS_EN[from],
                "from_direction": COMPASS_IS[from],
                "lag_min": motion.lag_min.round() as i64,
                "reason": null,
            })
        }
        Err(reason) => json!({
            "ok": false,
            "speed_kmh": null,
            "toward_deg": null,
            "toward_compass": null,
            "toward_direction": null,
            "from_compass": null,
            "from_direction": null,
            "lag_min": null,
            "reason": reason,
        }),
    }
}

fn eta_json(minutes: Option<i32>) -> Value {
    minutes.map_or(Value::Null, |minutes| json!(minutes))
}

struct SummaryParts<'a> {
    label: Option<&'a str>,
    frame: DateTime<Utc>,
    age_min: i64,
    echo: &'a Sample,
    nearest: Option<&'a Nearest>,
    radius_km: i64,
    motion: &'a Result<Motion, &'static str>,
    eta_min: Option<i32>,
}

fn summary(parts: SummaryParts<'_>) -> String {
    let SummaryParts {
        label,
        frame,
        age_min,
        echo,
        nearest,
        radius_km,
        motion,
        eta_min,
    } = parts;
    let place = label.unwrap_or("The point");
    let echo_text = match echo.p75 {
        None => "unknown (too few clear pixels)".to_owned(),
        Some(dbz) if f64::from(dbz) < 2.0 => "no echo".to_owned(),
        Some(dbz) => {
            let (intensity, range) = classify(f64::from(dbz));
            format!(
                "{:.0} dBZ ({intensity}, about {range} mm/h if rain)",
                f64::from(dbz)
            )
        }
    };
    let mut text = format!(
        "Keflavík radar (South West), frame {} UTC (Iceland is UTC+0), {age_min} min old. {place}: {echo_text}.",
        utc_minute(frame)
    );
    let overhead = echo.p75.is_some_and(|dbz| dbz >= ECHO_DBZ);

    if overhead {
        text.push_str(" Echo of at least 13 dBZ is over the point.");
    } else if let Some(nearest) = nearest {
        let sector = compass_index(nearest.bearing);
        text.push_str(&format!(
            " Nearest echo of at least 13 dBZ is {:.0} km {} ({}).",
            nearest.km, COMPASS_EN[sector], COMPASS_IS[sector]
        ));
    } else {
        text.push_str(&format!(
            " No echo of at least 13 dBZ within {radius_km} km."
        ));
    }

    match motion {
        Ok(motion) => {
            let sector = compass_index(motion.toward_deg);
            text.push_str(&format!(
                " Echoes are moving toward {} ({:.0}°) at {:.0} km/h.",
                COMPASS_EN[sector], motion.toward_deg, motion.speed_kmh
            ));
        }
        Err(reason) => text.push_str(&format!(" Motion is uncertain ({reason}).")),
    }

    if !overhead {
        match eta_min {
            Some(minutes) if minutes > 2 => {
                text.push_str(&format!(" ETA from the frame time is about {minutes} min."))
            }
            Some(_) => text
                .push_str(" Echo of at least 13 dBZ is next to the point and heading toward it."),
            None => {}
        }
    }
    text
}

fn report(
    query: &Query,
    frames: &[Frame],
    fetched_at: DateTime<Utc>,
    cached: bool,
    urls: &[&str],
) -> Output {
    let (px, py) = project(query.longitude, query.latitude).ok_or(COVERAGE)?;
    let Some(latest) = frames.last() else {
        return Err(NO_FRAME);
    };
    let echo = sample(&latest.field, px, py);
    let radius = query.radius_km as f64;
    let near = nearest(
        &latest.field,
        px,
        py,
        query.longitude,
        query.latitude,
        ECHO_DBZ,
        radius,
    );
    let near_heavy = nearest(
        &latest.field,
        px,
        py,
        query.longitude,
        query.latitude,
        HEAVY_DBZ,
        radius,
    );
    let motion = motion_of(frames, px, py);
    let arrival = motion
        .as_ref()
        .ok()
        .filter(|motion| motion.speed_kmh >= MIN_SPEED_KMH);
    let eta_min =
        arrival.and_then(|motion| eta(&latest.field, px, py, motion.vx, motion.vy, ECHO_DBZ));
    let eta_heavy =
        arrival.and_then(|motion| eta(&latest.field, px, py, motion.vx, motion.vy, HEAVY_DBZ));
    let age_min = ((fetched_at - latest.stamp).num_seconds() as f64 / 60.0).round() as i64;
    let series = frames
        .iter()
        .map(|frame| {
            let reading = sample(&frame.field, px, py);
            json!({
                "time_utc": timestamp(frame.stamp),
                "dbz": reading.p75.map(|value| json_round(f64::from(value), 1)).unwrap_or(Value::Null),
            })
        })
        .collect::<Vec<_>>();
    let mut output = Map::new();
    output.insert(
        "source".into(),
        json!({
            "provider": output::PROVIDER,
            "dataset": "Keflavík (South West) precipitation radar",
            "api": "IMO radar images (unversioned)",
            "urls": urls,
        }),
    );
    output.insert("fetched_at".into(), json!(timestamp(fetched_at)));
    output.insert("cached".into(), json!(cached));
    output.insert("attribution".into(), json!(attribution(fetched_at)));
    output.insert(
        "summary".into(),
        json!(summary(SummaryParts {
            label: query.label.as_deref(),
            frame: latest.stamp,
            age_min,
            echo: &echo,
            nearest: near.as_ref(),
            radius_km: query.radius_km,
            motion: &motion,
            eta_min,
        })),
    );
    output.insert(
        "label".into(),
        query.label.clone().map_or(Value::Null, Value::String),
    );
    output.insert("latitude".into(), json!(query.latitude));
    output.insert("longitude".into(), json!(query.longitude));
    output.insert("radius_km".into(), json!(query.radius_km));
    output.insert("radar".into(), json!(RADAR_NAME));
    output.insert("frame_time_utc".into(), json!(timestamp(latest.stamp)));
    output.insert("frame_age_min".into(), json!(age_min));
    output.insert(
        "frames_used".into(),
        json!(
            frames
                .iter()
                .map(|frame| format_stamp(frame.stamp))
                .collect::<Vec<_>>()
        ),
    );
    output.insert(
        "pixel".into(),
        json!([json_round(px, 1), json_round(py, 1)]),
    );
    output.insert("echo".into(), echo_json(&echo));
    output.insert("nearest_echo".into(), nearest_json(near, 13));
    output.insert("nearest_echo_20dbz".into(), nearest_json(near_heavy, 20));
    output.insert("motion".into(), motion_json(&motion));
    output.insert("eta_min".into(), eta_json(eta_min));
    output.insert("eta_min_20dbz".into(), eta_json(eta_heavy));
    output.insert("series".into(), Value::Array(series));
    output.insert("limitations".into(), json!(LIMITATIONS.to_vec()));
    Ok(Value::Object(output))
}

struct Loaded {
    stamp: DateTime<Utc>,
    fetched: Fetched,
    field: Field,
    url: String,
}

fn frame_failure(error: FetchError) -> Fail {
    match error {
        FetchError::Refused(404) => NO_FRAME,
        other => fetch_failure(other, REFUSED),
    }
}

pub async fn run(http: &http::Http, query: Query) -> Output {
    if project(query.longitude, query.latitude).is_none() {
        return Err(COVERAGE);
    }
    let now = http::now();
    let (page, target, listed) = if let Some(at) = query.at {
        let frame = floor_five_minutes(at);

        if frame > now {
            return Err(FUTURE);
        }
        (None, frame, None)
    } else {
        let (fetched, url) = get_with_fallback(http, &page_url(), &fallback_page_url(), HTML)
            .await
            .map_err(|error| fetch_failure(error, REFUSED))?;
        let html = std::str::from_utf8(&fetched.body).map_err(|_| PAGE)?;
        let names = list_frames(html).ok_or(PAGE)?;
        let newest = *names.last().ok_or(PAGE)?;
        http.keep(&fetched);
        (Some((fetched, url)), newest, Some(names))
    };
    let mut loaded = Vec::new();

    for minutes in [0_i64, 15, 30] {
        let Some(stamp) = target.checked_sub_signed(Duration::minutes(minutes)) else {
            continue;
        };
        let is_target = minutes == 0;

        if let Some(names) = &listed
            && names.binary_search(&stamp).is_err()
        {
            if is_target {
                return Err(PAGE);
            }
            continue;
        }
        let (fetched, url) =
            match get_with_fallback(http, &frame_url(stamp), &fallback_frame_url(stamp), PNG).await
            {
                Ok(pair) => pair,
                Err(error) if is_target => return Err(frame_failure(error)),
                Err(_) => continue,
            };
        let image = decode(&fetched.body)?;
        check_format(&image)?;
        let field = to_field(&image);
        http.keep(&fetched);
        loaded.push(Loaded {
            stamp,
            fetched,
            field,
            url,
        });
    }
    loaded.sort_by_key(|frame| frame.stamp);

    if loaded.last().is_none_or(|frame| frame.stamp != target) {
        return Err(NO_FRAME);
    }
    let mut urls = Vec::new();

    if let Some((_, page_url)) = &page {
        urls.push(page_url.clone());
    }

    for frame in &loaded {
        urls.push(frame.url.clone());
    }
    let url_refs: Vec<&str> = urls.iter().map(String::as_str).collect();
    let mut fetched_at = loaded[0].fetched.fetched_at;
    let mut cached = false;

    if let Some((page, _)) = &page {
        fetched_at = fetched_at.min(page.fetched_at);
        cached |= page.cached;
    }

    for frame in &loaded {
        fetched_at = fetched_at.min(frame.fetched.fetched_at);
        cached |= frame.fetched.cached;
    }
    let frames = loaded
        .iter()
        .map(|frame| Frame {
            stamp: frame.stamp,
            field: Field {
                width: frame.field.width,
                height: frame.field.height,
                dbz: frame.field.dbz.clone(),
            },
        })
        .collect::<Vec<_>>();
    report(&query, &frames, fetched_at, cached, &url_refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    fn image(name: &str) -> Image {
        decode(&fixture(name)).unwrap()
    }

    fn frame(name: &str) -> Frame {
        let stamp = parse_stamp(name.trim_end_matches(".png")).unwrap();
        Frame {
            stamp,
            field: to_field(&image(name)),
        }
    }

    fn metres(lon: f64, lat: f64) -> f64 {
        let (px, py) = lonlat_to_px(lon, lat).unwrap();
        let (lon2, lat2) = px_to_lonlat(px, py).unwrap();
        haversine_km(lon, lat, lon2, lat2) * 1000.0
    }

    #[test]
    fn public_landmarks_round_trip_and_the_radar_site_is_the_reykjanes_tip() {
        let points = [
            ("Hallgrímskirkja", 64.1417, -21.9266, 244.3663, 197.2746),
            ("Keflavík airport", 63.985, -22.605, 181.6497, 227.3027),
            ("Selfoss", 63.933, -21.0, 327.2884, 242.6678),
            ("Hafnarfjörður harbour", 64.068, -21.958, 241.0107, 212.4273),
        ];

        for (name, lat, lon, px, py) in points {
            let (x, y) = project(lon, lat).unwrap_or_else(|| panic!("{name} is outside the map"));
            assert!(
                (x - px).abs() < 0.001 && (y - py).abs() < 0.001,
                "{name} {x} {y}"
            );
            assert!(metres(lon, lat) < 1.0, "{name}");
        }
        let (x, y) = project(-22.605, 63.985).unwrap();
        assert!((x - 182.0).abs() < 1.0 && (y - 227.0).abs() < 1.0);
        assert!(project(-18.090, 65.682).is_none(), "Akureyri is outside");
        assert!(project(-22.0, 66.0).is_none());
    }

    #[test]
    fn legend_colours_fall_on_their_centre_dbz() {
        for (_, red, green, blue, dbz) in LEGEND {
            let (distance, value) = ramp(f64::from(red), f64::from(green), f64::from(blue));
            assert!(distance < 1.0e-6, "{distance}");
            assert!((value - dbz).abs() < 1.0e-9, "{value} {dbz}");
        }
        let (distance, value) = ramp(10.5, 71.5, 187.5);
        assert!(distance < 1.0e-6, "{distance}");
        assert!((value - 7.75).abs() < 1.0e-9, "{value}");
    }

    #[test]
    fn real_frames_match_the_size_legend_and_coastline() {
        for name in [
            "261210_1300.png",
            "261210_1315.png",
            "261210_1330.png",
            "261210_1400.png",
        ] {
            assert_eq!(check_format(&image(name)).unwrap(), 64, "{name}");
        }
    }

    #[test]
    fn a_cropped_frame_is_a_size_error_and_a_shifted_one_misses_the_coast() {
        assert_eq!(check_format(&image("radar-cropped.png")), Err(SIZE));
        assert_eq!(check_format(&image("radar-shifted.png")), Err(COAST));
        assert!(matches!(decode(b"not a png"), Err(NOT_PNG)));
    }

    #[test]
    fn the_1330_frame_has_heavy_echo_over_the_capital_and_moves_east() {
        let harbour = (64.068, -21.958);
        let frames = vec![
            frame("261210_1300.png"),
            frame("261210_1315.png"),
            frame("261210_1330.png"),
        ];
        let at = Utc.with_ymd_and_hms(2026, 12, 10, 13, 42, 0).unwrap();
        let value = report(
            &Query {
                latitude: harbour.0,
                longitude: harbour.1,
                label: Some("Hafnarfjörður harbour".into()),
                radius_km: 30,
                at: Some(frames[2].stamp),
            },
            &frames,
            at,
            false,
            &["https://en.vedur.is/photos/radar_sv/261210_1330.png"],
        )
        .unwrap();
        let dbz = value["echo"]["dbz"].as_f64().unwrap();
        assert!(
            (38.0..=43.0).contains(&dbz),
            "Hafnarfjörður harbour dBZ {dbz}"
        );
        assert_eq!(value["echo"]["unknown"], false);
        assert!(
            value["echo"]["intensity"]
                .as_str()
                .unwrap()
                .contains("heavy")
        );
        assert!(value["echo"]["rain_mm_h"].as_f64().unwrap() > 0.0);
        let nearest_echo = &value["nearest_echo"];
        assert!(nearest_echo["distance_km"].as_f64().unwrap() < 2.0);
        let bearing = nearest_echo["bearing_deg"].as_i64().unwrap();
        assert!((120..=180).contains(&bearing), "{bearing}");
        let toward = value["motion"]["toward_deg"].as_i64().unwrap();
        assert!((45..=100).contains(&toward), "toward {toward}");
        assert!(matches!(
            value["motion"]["toward_compass"].as_str(),
            Some("E" | "NE")
        ));
        let speed = value["motion"]["speed_kmh"].as_f64().unwrap();
        assert!((20.0..=50.0).contains(&speed), "{speed}");
        assert_eq!(value["motion"]["ok"], true);
        assert_eq!(value["eta_min"], 0);
        assert!(
            value["attribution"]
                .as_str()
                .unwrap()
                .starts_with("Heimild: Veðurstofa Íslands (vedur.is), sótt 2026-12-10 13:42 UTC")
        );
        assert!(value["attribution"].as_str().unwrap().contains("sleet"));
        assert!(!value["attribution"].as_str().unwrap().contains("CC BY"));

        let church = sample(
            &frames[2].field,
            lonlat_to_px(-21.9266, 64.1417).unwrap().0,
            lonlat_to_px(-21.9266, 64.1417).unwrap().1,
        );
        assert!(church.p75.unwrap() >= 45.0, "{:?}", church.p75);
        let earlier = sample(
            &frames[0].field,
            lonlat_to_px(-21.9266, 64.1417).unwrap().0,
            lonlat_to_px(-21.9266, 64.1417).unwrap().1,
        );
        assert!(earlier.p75.is_none(), "13:00 at Hallgrímskirkja is overlay");

        let (px, py) = project(-22.605, 63.985).unwrap();
        let kef = nearest(&frames[2].field, px, py, -22.605, 63.985, ECHO_DBZ, 30.0).unwrap();
        assert!((8.0..=12.0).contains(&kef.km), "{}", kef.km);
        assert!((30.0..=60.0).contains(&kef.bearing), "{}", kef.bearing);
        assert_eq!(motion_roi(241.0107, 212.4273), (120, 91, 361, 333));
    }

    #[test]
    fn the_listing_parser_keeps_only_the_south_west_frames() {
        let page = fixture("radar-page.html");
        let html = std::str::from_utf8(&page).unwrap();
        let frames = list_frames(html).unwrap();
        assert_eq!(frames.len(), 4);
        assert_eq!(format_stamp(frames[0]), "261210_1300");
        assert_eq!(format_stamp(*frames.last().unwrap()), "261210_1400");
        assert!(list_frames("<html>'url':'radarisl''mapCtrl'</html>").is_none());
        let spaced = "'url' : 'radarsv' /photos/radar_sv/261210_1400.png 'mapCtrl'";
        assert_eq!(list_frames(spaced).unwrap().len(), 1);
        let icelandic = "VI.imgConf[1] = {'title':'Suðvesturland','url':'radarsv','0' : '/photos/radar_sv/261210_1400.png','mapCtrl':null };";
        assert_eq!(list_frames(icelandic).unwrap().len(), 1);
    }

    #[test]
    fn fallback_urls_use_the_icelandic_listing_and_the_same_south_west_frames() {
        let at = Utc.with_ymd_and_hms(2026, 12, 10, 13, 30, 0).unwrap();
        assert_eq!(
            page_url(),
            "https://en.vedur.is/weather/observations/radar/"
        );
        assert_eq!(
            fallback_page_url(),
            "https://eldri.vedur.is/vedur/athuganir/vedurradar/"
        );
        assert_eq!(
            frame_url(at),
            "https://en.vedur.is/photos/radar_sv/261210_1330.png"
        );
        assert_eq!(
            fallback_frame_url(at),
            "https://eldri.vedur.is/photos/radar_sv/261210_1330.png"
        );
    }

    #[test]
    fn five_minute_floor_and_stamp_round_trip() {
        let at = Utc.with_ymd_and_hms(2026, 12, 10, 13, 32, 0).unwrap();
        assert_eq!(format_stamp(floor_five_minutes(at)), "261210_1330");
        let parsed = parse_stamp("261210_1330").unwrap();
        assert_eq!(
            parsed,
            Utc.with_ymd_and_hms(2026, 12, 10, 13, 30, 0).unwrap()
        );
    }
}

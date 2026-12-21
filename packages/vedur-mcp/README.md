# vedur-mcp

Read-only Icelandic weather MCP for data from Veðurstofa Íslands (the Icelandic
Meteorological Office, IMO): station search, point forecasts, the latest
observations, official weather warnings, the duty forecasters' commentary, and
the Keflavík precipitation radar.
No account, key, or saved session is needed. This is a **preview**
(`vedur-mcp@0.1.1`); it is not affiliated with or endorsed by IMO.

## Install

Install the standalone executable for macOS or Linux, arm64/x64:

```sh
curl -fsSL https://raw.githubusercontent.com/olafurns7/family-mcp/vedur-mcp@0.1.1/packages/vedur-mcp/install.sh | sh
vedur-mcp --version
```

The installer verifies the checksum and places the command in `~/.local/bin`.
Upgrading replaces the command; restart the MCP host, or rerun with `--stop-running`.

Use the absolute path in the MCP host, for example:

```json
{
  "mcpServers": {
    "vedur": {
      "command": "/absolute/path/to/.local/bin/vedur-mcp",
      "args": ["serve"]
    }
  }
}
```

For Claude Code:

```sh
claude mcp add vedur -- /absolute/path/to/.local/bin/vedur-mcp serve
```

For Codex:

```toml
[mcp_servers.vedur]
command = "/absolute/path/to/.local/bin/vedur-mcp"
args = ["serve"]
```

## Tools

Every tool is annotated read-only. Every result carries `source` (provider,
dataset, API kind, and URLs), `fetched_at` (UTC, when the data was read from
IMO), `cached`, and an `attribution` line to quote with the data. Provider
timestamps and units are kept as given.

| Tool                 | Input                                                                           | Returns                                                                                                   |
| -------------------- | ------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `search_stations`    | `query` (1–100 characters), `active`                                            | Up to 50 IMO measuring stations: id, type, coordinates, elevation, owner.                                 |
| `get_forecast`       | `station_id`, `days` (1–10, default all)                                        | Daily summaries and the forecast steps as given (1, 3, or 6 hours apart), with `step_hours` and units.    |
| `get_observations`   | `station_id`                                                                    | The latest automatic-station hour, or the latest manned synop report; `null` values stay `null`.          |
| `get_weather_alerts` | `area_id` (1–99), `language` (`is`, `en`)                                       | Official current and upcoming CAP weather warnings: validity, status, severity, colour, text, area names. |
| `get_weather_watch`  | `limit` (1–20, default 5)                                                       | Newest Veðurvakt posts from the vaktin feed as plain text (at most 2,000 characters each).                |
| `get_radar_nowcast`  | `latitude`, `longitude`, optional `label`, `radius_km` (1–90, default 30), `at` | Keflavík radar: frame time and age, echo at the point, nearest ≥13 dBZ echo, motion, and ETA.             |

Start with `search_stations` (for example `Reykjavík`; station `1` is Reykjavík)
and pass the id to `get_forecast` or `get_observations`. `active: false` lists
only decommissioned stations. Station search covers IMO measuring stations: a
forecast place that is not found there may still exist on vedur.is.

`get_weather_alerts` filters to the IMO warning areas: 1 Höfuðborgarsvæðið,
2 Suðurland, 3 Faxaflói, 4 Breiðafjörður, 5 Vestfirðir, 6 Strandir og
norðurland vestra, 7 Norðurland eystra, 8 Austurland að Glettingi, 9 Austfirðir,
10 Suðausturland, 11 Miðhálendi. The feed also contains other ids, including
21–23 for Geo warnings; unfamiliar ids are accepted. Only category `Met`
(weather) is returned, including items with `Met` alongside another category.
Items with only known non-`Met` CAP 1.2 categories count in
`other_categories_skipped`. Without `Met`, any unfamiliar category makes the
item `unreadable`: a renamed weather category must not produce an all-clear.
These are not gottvedur.is forecast-region ids,
which are a different numbering. Warnings default to IMO's Icelandic text;
`language: "en"` selects the English text.

`get_radar_nowcast` reads the public Keflavík ("South West") radar images on
en.vedur.is, and on eldri.vedur.is when the English host does not answer.
`latitude` and `longitude` are decimal degrees. `radius_km` is how
far to search for the nearest echo of at least 13 dBZ (default 30 km, at most
90). `at` is a past UTC time `YYYY-MM-DDTHH:MM` with no timezone suffix; it is
floored to the previous 5-minute frame. Omit it for the newest frame on the
radar page. Iceland is UTC+0 all year, and the frame timestamps are UTC.

The reading is reflectivity, not an official nowcast. Each result includes the
frame time and its age in minutes, the echo at the point (dBZ, an intensity
category, and a rough mm/h if the echo were rain), or `unknown` when too few
pixels in the 7×7 window are clear of the map overlay. It also includes the
nearest echo of at least 13 dBZ (distance, bearing, compass), one motion vector
for the area (direction the echoes are moving toward, and speed), and an ETA in
minutes counted from the frame time when that motion is heading toward the
point. A point outside the image is an error. If the image size, the legend
colours, or the coastline landmarks no longer match, the tool returns an error
instead of a reading.

Example places inside the image: Hallgrímskirkja in Reykjavík (64.1417,
−21.9266), Keflavík airport (63.985, −22.605), Hafnarfjörður harbour (64.068,
−21.958), and Selfoss (63.933, −21.0). Akureyri is outside this radar.

## Data sources

| Tool                 | Source                                                                                                                                                                                                                                            | Kind                                                          |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------- |
| `search_stations`    | `https://api.vedur.is/weather/stations`                                                                                                                                                                                                           | Documented IMO Weather API (OpenAPI, CC BY 4.0)               |
| `get_forecast`       | `https://www.vedur.is/api/forecasts/station/?stationId=…`                                                                                                                                                                                         | The vedur.is site's internal JSON API (unversioned)           |
| `get_observations`   | `https://api.vedur.is/weather/observations/aws/hour/latest`, then `https://api.vedur.is/weather/observations/synop/latest` when it has no data                                                                                                    | Documented IMO Weather API (OpenAPI, CC BY 4.0)               |
| `get_weather_alerts` | `https://api.vedur.is/cap/capbroker/active/detailed/all`                                                                                                                                                                                          | Documented IMO CAP API (OpenAPI, CC BY 4.0)                   |
| `get_weather_watch`  | `https://www.vedur.is/rss.xml/vaktin/`                                                                                                                                                                                                            | vedur.is RSS feed, editorial                                  |
| `get_radar_nowcast`  | Primary: `https://en.vedur.is/weather/observations/radar/` and `https://en.vedur.is/photos/radar_sv/YYMMDD_HHMM.png`. Fallback: `https://eldri.vedur.is/vedur/athuganir/vedurradar/` and `https://eldri.vedur.is/photos/radar_sv/YYMMDD_HHMM.png` | IMO radar images (unversioned). Website terms, not CC BY 4.0. |

**Internal API caveat.** The forecast comes from the API behind the vedur.is
website, which IMO operates but does not document or version. It may change
without notice. When its shape changes, `get_forecast` returns an error; it never
switches silently to another source. Its times have no UTC offset (Iceland keeps
UTC all year, but the API does not state the zone), and the source does not
document how precipitation is aggregated per step or per day.

Warning `references` is null or bounded plain text: upstream strings are cleaned
and limited to 2,000 characters; an object becomes its identifier (at most 200
characters), followed by its `sent` time in parentheses when present (at most
40 characters). The raw reference object, sender, source and polygon are never returned.

**Warnings and commentary.** Each unreadable warning is skipped and counted in
`unreadable`. Counts (`unreadable`, `expired_skipped`, `other_categories_skipped`)
cover the entire feed, before the area filter. When `unreadable` is greater than
zero, the summary says how many warnings could not be read and points to
<https://gottvedur.is/vidvaranir/>. When readable warnings are listed, the notice
says “more warnings may exist”; otherwise it says “warnings may exist”. An unreadable
item may belong to the requested area: an empty partial result does not mean
that area is clear. Only a complete read (`unreadable: 0`) can say “No active or
upcoming IMO weather warnings”, with the time it was checked. An entirely unreadable
feed, invalid JSON, a non-array response or a failed fetch returns an error that
says warnings may exist. `get_weather_watch` is the duty
forecasters' editorial commentary, not an official warning, and an old post does
not mean a warning is active.

All upstream text (names, warning text, posts) is treated as untrusted data: HTML
is reduced to plain text, Markdown links and images are broken up, links outside
IMO's sites are dropped, brackets and parentheses in IMO links are
percent-encoded, and every string is bounded.

## Requests, caching, and failures

- One HTTP client sends only GET requests, with a 10-second timeout per attempt
  and a `vedur-mcp/<version> (+https://github.com/olafurns7/family-mcp)` User-Agent.
- `get_radar_nowcast` uses that same client. With no `at`, it requests the radar
  page and then the newest frame plus the frames 15 and 30 minutes earlier when
  the page lists them. With `at`, it requests that frame and those two earlier
  frames directly, one request per frame. Redirects are not followed.
- Each radar request goes to en.vedur.is first. After a connection failure,
  timeout, or 5xx (including the usual retries), the same resource is requested
  from eldri.vedur.is: the Icelandic radar listing at
  `/vedur/athuganir/vedurradar/` (the English path is not on that host) and the
  same `/photos/radar_sv/` frames. A 4xx answer or a redirect is not a fallback.
  `source.urls` lists the URLs that were actually read.
- Requests to api.vedur.is pin `x-vi-api-version`: `2026-02-17` for the Weather
  API and `2026-04-14` for the CAP API, the OpenAPI versions the response shapes
  were checked against. www.vedur.is site requests send no version header.
- Server errors (5xx), timeouts, and connection failures are retried twice, after
  0.3 and 0.9 seconds. A 4xx answer, a redirect, or unexpected data is not retried.
- Successful responses are cached in memory for 60 seconds, or for the upstream
  `max-age` when that is longer (at most 10 minutes). `cached: true` and the
  original `fetched_at` show a cached answer. A response is cached only after
  the tool has read it: failures and responses that do not parse are never
  cached.
- Errors are fixed messages; upstream bodies never appear in them.

## Attribution and licence

Data: Veðurstofa Íslands (Icelandic Meteorological Office). The IMO Weather and
CAP APIs declare [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The
Keflavík radar images are not under that licence. IMO's
[website terms](https://en.vedur.is/about-imo/the-web/conditions) allow use of
the images, including commercial use, when the Icelandic Meteorological Office
and the download date are credited. There is no warranty on the data. Each
result's `attribution` names the dataset, URL, and download time. The radar
attribution begins `Heimild: Veðurstofa Íslands (vedur.is), sótt <UTC time>` and
states that radar is reflectivity and cannot tell sleet from rain. vedur-mcp
selected and formatted the data; IMO is not responsible for this processing.
Availability, freshness, and suitability are not guaranteed; for safety decisions
check [gottvedur.is](https://gottvedur.is/) and [vedur.is](https://www.vedur.is/).

The vedur-mcp code is MIT licensed (see `LICENSE`).

### Keflavík radar georeference and limits

The frames have no embedded georeference. Positions use a one-standard-parallel
Lambert conformal conic on WGS84, fitted to the coastline and the graticule on
the image: central meridian about −19.791°, standard parallel about 63.979°,
about 1.857 pixels per kilometre (about 0.54 km per pixel). On that fit the
median coastline error is 0 px and the 90th percentile is about 2.5 px (about
1.3 km). The radar site at Keflavík airport (63.985, −22.605) falls on the
western tip of Reykjanes in the image. Overall accuracy is about 1–2 km.

The colour scale is the legend painted on the frame (about 2 dBZ through above
45 dBZ). Colours are projected onto the ramp between those swatches, so a
reading is only good to a few dBZ. The value at a point is the 75th percentile
of the valid pixels in a 7×7 window (about 3.8 km). Map overlay (coast, roads,
graticule, labels) is ignored. Rain rate uses Marshall–Palmer `Z = 200 R^1.6`
and applies to rain only. Motion compares the newest frame with the frames 15
and 30 minutes earlier over an area about 65 km around the point, and keeps one
shift for that whole area. ETA walks upwind from the point for up to 120
minutes and is counted from the frame time. Frames usually appear 7–10 minutes
after their timestamp.

The beam is high above the ground at long range, and mountain clutter
(Reykjanes, Esja) can look like precipitation. Echoes can form and fade, so the
motion vector is not a published IMO nowcast. Every call checks that the image
is still 540×383, that the legend colours are in place, and that the coastline
landmarks still match. A mismatch is an error.

## Development

Rust uses the compiler pinned in `rust/rust-toolchain.toml`. From `rust/`:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
FAMILY_MCP_BUN="$(command -v bun)" cargo test -p vedur-mcp --all-features --locked
```

The tests serve recorded IMO responses (`rust/vedur-mcp/tests/fixtures`, with
provenance) from a loopback fake through the `test-origin` feature, which release
builds never enable. They never contact a live service. From the repository root:

```sh
bunx turbo run release:check --filter=vedur-mcp
bunx turbo run test:binary test:installer --filter=vedur-mcp
```

The native build is `packages/vedur-mcp/release/native/vedur-mcp`, compiled from
`rust/vedur-mcp` with default features. See [releasing](docs/RELEASING.md).

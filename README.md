# Junos

A local, browser-based client for [KStars/Ekos](https://kstars.kde.org/).

Junos runs **alongside KStars on your own network** and acts as a transparent
relay between KStars and your browser. KStars thinks it is talking to
`ekoslive.com`; in reality the traffic never leaves your LAN. Nothing is sent
to the cloud, and no account is required.

Four crates make it up:

- **`junos-server`** — the relay. KStars connects *into* it; browsers connect
  to it; it also serves the compiled frontend.
- **`junos-web`** — the browser app. A Leptos + WebGPU UI that speaks the
  Ekos Live wire format directly.
- **`junos-guider`** — an optional autoguider, a Rust port of PHD2 that Ekos
  drives like PHD2 and the Guide tab drives directly (see
  [below](#junos-guider-the-built-in-autoguider)).
- **`junos-sched`** — Junos' own scheduler: a pure engine the server runs
  through the night, plus the plan model and astronomy math the browser app
  shares.

## Features

The UI is a 12-tab shell (a wheel on phones, a side strip on desktop), in this
order:

- **Profiles** — create, edit, start and stop Ekos equipment profiles,
  optical trains and scopes. Works before Ekos is online, so this is where a
  session begins.
- **Sky** — a WebGPU planetarium: stars, deep-sky objects, constellations,
  grids, solar-system bodies, and a mount-anchored FOV reticle. Drag to pan,
  scroll or pinch to zoom. Right-click anywhere for **Goto**,
  **Goto & Align**, **Add to Scheduler** or the **Framing Assistant**.
- **Targets** — tonight's best deep-sky objects for an observing window you
  set (dusk to dawn by default): ranked by a tunable **Best** score or by
  altitude, Moon distance, size, time up or magnitude, filtered by category,
  constellation, magnitude and wavelength. Each object shows which bands are
  worth a filter (Hα, OIII, SII or broadband L-RGB), and opens with its
  altitude curve, **Show on Sky**, **Framing**, **Goto** and
  **Add to Scheduler**.
- **Mount** — coordinates in JNow and J2000, goto/sync, park, tracking,
  slew rate, meridian flip, and plate solving.
- **Focus** — autofocus with a live HFR v-curve, manual stepping, and the full
  settings pane.
- **Imaging** — camera and cooling status, all exposure settings, a capture
  **sequence queue**, a live preview with pan and pinch-zoom, and one-tap
  **live stacking**: the stacked image takes the frame's place while KStars'
  Live Stacker runs on the sequence's or the Loop's frames.
- **Files** — browse the captures folder: thumbnails, FITS headers, rename
  and delete, and solve-and-slew-to-this-framing.
- **Polar Align** — the Ekos polar alignment assistant, with azimuth and
  altitude error readout and correction guidance.
- **Guide** — start/stop guiding on any backend (Internal, PHD2, LinGuider),
  with a drift timeline, a target scatter plot, and the full settings pane.
  With **junos-guider** running, the whole guider in the browser: frame,
  star profile, calibration, algorithms, darks, Guiding Assistant, polar
  alignment tools and logs.
- **Scheduler** — the job queue, plus a visual job builder that writes the
  `.esq` sequence file for you. An altitude-tonight chart shows each target's
  height over the night and whether a long session stays above your minimum
  altitude. A **Startup & shutdown** sub-tab designs what runs before and
  after the night (see [below](#startup--shutdown-procedures)).
  The **Junos** mode swaps Ekos' Scheduler for Junos' own, which runs in the
  server with no browser open: each job an ordered list of optional steps
  (Track, Align, Focus, Guide, Capture, park, cap, wait) with its own retry
  and recovery policy, guiding through Ekos or junos-guider directly,
  calibration jobs that need no sky, a calibration library that shoots only
  the darks and bias it lacks (also in idle time), and panel, wall and sky
  flats. It keeps its plan, progress and log in `~/.junos-scheduler/` and
  resumes after a restart within the same night. Only one of the two
  schedulers runs at a time.
- **Mosaic** — plan a mosaic (grid, overlap, position angle) and **Send to
  Scheduler** to import every tile as a job. Its center can be picked on the
  sky map.
- **Devices** — a full **INDI control panel in the browser**: every property
  of every connected device, plus the INDI message log.

The interface is available in **English and French** (toggle in the tab
wheel/strip).

## Install

Junos is Linux-only and builds natively for **x86_64** and **aarch64**
(Raspberry Pi). Prebuilt packages are attached to each
[GitHub Release](https://github.com/alexandre-carmone/Junos/releases).

### Arch Linux (including Arch Linux ARM)

The updater script fetches the right package for your architecture from the
Releases page and installs it — no local build:

```bash
./packaging/arch/update.sh          # install / update
sudo systemctl enable --now junos-web
```

Install it as a system command if you want to re-run it later:

```bash
sudo install -Dm755 packaging/arch/update.sh /usr/local/bin/junos-web-update
```

See [`packaging/arch/README.md`](packaging/arch/README.md) for building the
package locally with `makepkg`, and for a nightly auto-update timer.

### Portable tarball

Download `junos-web-<version>-<arch>-linux.tar.gz` from the Releases page,
unpack it, and run:

```bash
./junos-server --http-addr 0.0.0.0:8090 \
               --https-addr 0.0.0.0:8443 \
               --dist-dir ./dist
```

The tarball also ships a sample systemd unit. See
[`packaging/portable/README.txt`](packaging/portable/README.txt).

### Docker

```bash
docker build -t junos .
docker run -p 8080:8080 -p 8443:8443 junos
```

Note this image is meant for a machine on your own LAN, not for publishing:
it is single-stage (so it carries the whole Rust toolchain) and it bakes a
self-signed certificate in at build time, which means every container built
from it shares the same key.

### NixOS

The flake exposes a module:

```nix
{
  inputs.junos.url = "github:alexandre-carmone/Junos";
  # ...
  imports = [ junos.nixosModules.default ];
  services.junos-web.enable = true;
}
```

The module's `httpAddr` and `httpsAddr` default to **`127.0.0.1`** (unlike the
bare binary, which binds `0.0.0.0`), so for LAN access set both explicitly in
addition to `openFirewall = true`. `nix run github:alexandre-carmone/Junos`
starts the server without installing anything. `hostPower.enable = true` (with
`user` set) lets the Profiles tab's Power off / Reboot buttons act: it adds the
polkit rule logind requires and opens AF_UNIX on the system unit.

### From source

Requires `rustup` and `cargo` on your PATH.

```bash
just install     # adds the wasm32-unknown-unknown target, installs trunk,
                 # and downloads the Tailwind CLI into junos-web/bin/
just             # release build (frontend + server), then run
```

Or with Nix: `nix develop` gives you a shell with the whole toolchain pinned.

Other recipes:

```bash
just build        # release build only, no run
just check        # fast typecheck of the crates
just dev-wasm     # `trunk watch` for the frontend
just dev-server   # `cargo run -p junos-server`
just guider       # build and run junos-guider beside the server (`just guider --sim`: no INDI)
just gen-cert     # regenerate the self-signed TLS cert in .certs/
just arch-pkg     # build the Arch package locally (amd64 | arm64)
just clean        # cargo clean + rm junos-web/dist
```

## Using it with KStars

1. Start KStars and open **Ekos**.
2. In the Ekos Live settings, point the **offline server** at your Junos host:
   - built from source (or `nix run`): `http://<host>:8080`
   - installed from the Arch package or run with the tarball command above:
     **`http://<host>:8090`**

   The packaged service uses 8090 because port 8080 is commonly already taken.
   If the browser UI loads but never reports `Ekos online`, this is almost
   always the wrong port.
3. Start your equipment profile — the built-in simulators are fine for
   testing.
4. Open `https://<host>:8443` in a browser and accept the self-signed
   certificate.
5. Click **Start** in Ekos. The top status strip should flip to
   **Ekos online**, and the mount-anchored FOV reticle should appear on the
   sky view.

## junos-guider: the built-in autoguider

`junos-guider` is a Rust port of [PHD2](https://openphdguiding.org) 2.6.14:
the same guide algorithms (Hysteresis, Lowpass, Lowpass2, Resist Switch,
ZFilter, Predictive PEC), calibration, dithering and settling, multi-star
guiding, dark library and bad-pixel map, Guiding Assistant, polar alignment
tools and PHD2-format logs. It runs as a daemon on the observatory computer,
drives the guide camera, mount and AO through your INDI server, and answers
PHD2's own protocol on port 4400, so Ekos uses it exactly as it uses PHD2.
Its interface is the browser's **Guide** tab.

It takes PHD2's place: don't run both, they share port 4400 (the Profiles
tab refuses to launch one while the other runs).

### Run it

```bash
cargo build --release -p junos-guider           # `just build` builds it too
./target/release/junos-guider                    # INDI server at localhost:7624
./target/release/junos-guider --indi-host <host> --indi-port 7624
```

Or put `junos-guider` on the `PATH` of the Junos host and start it from
**Profiles › Applications**. It keeps its profiles in
`~/.config/junos-guider/`, its dark libraries in
`~/.local/share/junos-guider/darks/`, and its guide and debug logs in
`~/Documents/PHD2/` under PHD2's names (`PHD2_GuideLog_*.txt` opens in PHD2
Log Viewer); `--data-dir` and `--log-dir` move them. `--sim` runs it on a
built-in camera and mount simulator, with no INDI server (build it with
`cargo build --release -p junos-guider --features sim`). `--help` lists
every flag and its environment variable.

### From the browser

Once junos-guider runs on the Junos host, the **Guide** tab switches to it
by itself:

1. **Equipment** — pick the INDI server, the camera, the mount (or
   *On-camera* for an ST-4 cable), and an AO or rotator if you have one;
   enter the focal length and pixel size; **Connect all**.
2. **Loop**, then **Auto-select** a star, or tap one on the frame.
3. **▶ Guide** — calibrates first when needed, then guides. Dither, Pause
   and Stop take its place in the footer; the drift graph, RMS, star profile
   and target plot follow live.

The algorithms, the calibration review, the guider settings, darks and
bad-pixel map, the Guiding Assistant, polar alignment (drift, static, drift
align) and PHD2's other tools open from the tab's cards; the Logs sheet
lists and downloads the guide and debug logs.

### With Ekos

Ekos drives junos-guider the way it drives PHD2:

1. In the Ekos equipment profile, set the guider to **PHD2**, host
   `localhost` (or the guider's host) and port `4400`. From the browser:
   Guide tab › Ekos settings (gear) › **Use junos guider** edits the selected
   profile for you.
2. Restart the Ekos profile: Ekos reads its guider from the profile only
   when the profile starts.
3. Connect the guider in Ekos' Guide module, or with **Connect Ekos** in the
   Guide tab's footer.

Ekos then calibrates, guides, dithers between frames, pauses around
autofocus and runs the Scheduler through junos-guider. While Ekos is
connected, the Guide tab's Guide and Stop go through Ekos, so its sequence
logic stays in charge; everything else stays in the browser. Only PHD2's
JSON-RPC server is implemented, not its older binary protocol on port 4300.

## Startup & shutdown procedures

**Scheduler › Startup & shutdown** shows the night as a timeline of KStars'
four procedure slots. Tap one to design its queue, then **Save & assign**:

| Slot | Runs | Can use |
|---|---|---|
| Before Ekos starts | before INDI is up | waits, scripts |
| Once devices are connected | after Ekos starts | everything |
| Before Ekos stops | at the end of the night | everything |
| After Ekos stops | after INDI is down | waits, scripts |

Steps are KStars' built-in ones (park / unpark mount, dome and dust cap,
cool / warm the camera, wait), **custom INDI steps** — set any property of any
device, or wait until one reaches a value, picked from the device's own
property list with a form that fits it (a number with its range, a text, a
list of options, a button, On / Off) — and **shell scripts**, edited in
place with ready-made snippets (web hook, phone notification, wait for a
file…). Scripts run on the KStars host as the KStars user, and must exit 0.

Queues are saved under KStars' task-queue folder (`--taskqueue-dir`). A queue
of built-in steps and scripts is a plain KStars collection. One with a custom
INDI step uses KStars' own queue format instead. In that format, a built-in
step whose device isn't connected stops the queue rather than being skipped.

## Browser access & TLS

The server listens on two ports: plain HTTP for KStars, and HTTPS for
browsers. The browser side needs TLS because **WebGPU is only exposed in
secure contexts** — over plain HTTP the UI loads but the sky view stays
blank.

A self-signed certificate is generated into `.certs/cert.pem` and
`.certs/key.pem` (relative to the working directory) on first run, covering
`localhost`, `127.0.0.1`, and every non-loopback IPv4 address of the host.
Later runs reuse it, so trust established on a phone survives restarts.
Supply your own with `--tls-cert` and `--tls-key` (both together), or disable
TLS entirely with `--no-https` for a headless run.

> ### iPhone / iPad — read this first
>
> WebGPU on iOS Safari is gated behind three things, and skipping any of them
> silently breaks the planetarium:
>
> 1. **Connect over HTTPS** — `https://<lan-ip>:8443`. Safari exposes
>    `navigator.gpu` only in secure contexts.
> 2. **Enable the WebGPU feature flag** (iOS 18+): Settings → Apps → Safari
>    → Advanced → **Feature Flags → WebGPU**.
> 3. **Trust the certificate** — without trust, Safari refuses the WebSocket
>    upgrade and the UI never connects to the relay.
>
> To trust it:
>
> 1. Visit `https://<lan-ip>:8443` in Safari and accept the warning.
> 2. Get `.certs/cert.pem` onto the device (AirDrop is easiest) and let iOS
>    prompt you — Settings → **Profile Downloaded → Install**.
> 3. Settings → General → About → **Certificate Trust Settings** → enable the
>    Junos certificate. It appears as `junos-dev` when the server generated
>    it, or `junos-web` if it came from `just gen-cert`, Docker, or the NixOS
>    module.
>
> Desktop Chrome, Firefox and Safari on the LAN can use either port; only iOS
> strictly requires the HTTPS one.

## Configuration

Every option is a long flag with a matching environment variable.

| Flag | Env | Default | Purpose |
| --- | --- | --- | --- |
| `--http-addr` | `HTTP_ADDR` | `0.0.0.0:8080` | KStars-facing listener |
| `--https-addr` | `HTTPS_ADDR` | `0.0.0.0:8443` | Browser-facing TLS listener |
| `--no-https` | `NO_HTTPS` | off | Disable TLS entirely |
| `--tls-cert` | `TLS_CERT` | auto-generated | Your own certificate |
| `--tls-key` | `TLS_KEY` | auto-generated | Your own private key |
| `--dist-dir` | `DIST_DIR` | `junos-web/dist` | Where the compiled frontend lives |
| `--captures-dir` | `CAPTURES_DIR` | see below | Root of the Files tab |
| `--skymap-dir` | `SKYMAP_DIR` | `.cache/skymap` | Offline sky map (DSS2 HiPS mirror) |
| `--skymap-online` | `SKYMAP_ONLINE` | off | Fetch missing sky-map tiles from CDS on demand |
| `--taskqueue-dir` | `TASKQUEUE_DIR` | `~/.local/share/kstars/taskqueue` | Scheduler startup/shutdown queues and scripts |
| `--guider-ws` | `GUIDER_WS` | `ws://127.0.0.1:4410` | Where junos-guider's relay socket is |

Notes:

- `--tls-cert` and `--tls-key` must be given **together**; supplying only one
  is a fatal error.
- `--captures-dir` sandboxes the `/api/files/*` browser. If unset, Junos uses
  `$HOME/Pictures` when that directory already exists, and otherwise the
  current working directory. The resolved directory is created on startup if
  it is missing.
- `--taskqueue-dir` is where the Scheduler's queue editor writes KStars task
  queues (`collections/<name>.json`) and their shell scripts
  (`scripts/<name>.sh`, mode 0755). It defaults to KStars' own
  `$XDG_DATA_HOME/kstars/taskqueue`, so KStars' Collections dialog lists the
  same files. Point it at `~/.var/app/org.kde.kstars/data/kstars/taskqueue`
  for Flatpak KStars. **Any browser that can reach Junos can write scripts
  there that KStars will run** at the next scheduler startup or shutdown —
  the same trust level as the rest of this unauthenticated LAN relay (Ekos
  Live's `scheduler_save_sequence_file` already writes into `$HOME`), but keep
  the ports off untrusted networks.
- Both listeners serve the same routes. The HTTP/HTTPS split is a convention
  for who connects where, not a restriction.

## Sky map (offline DSS2 survey) & Framing Assistant

The planetarium draws the sky over a real image of it: a local mirror of the
**DSS2 colour** survey as published by CDS in HiPS form — the whole sky cut
into HEALPix cells, one 512 px JPEG per cell, at every zoom level ("order").
The browser only ever streams the tiles under its current view at the order
matching its zoom (a dozen or two per view, cached by the browser for good),
so the mirror can be large on the server without ever being sent whole to a
phone. The same map feeds the **Framing Assistant** (open it from the Sky
tab by right-clicking or long-pressing a point: your camera's tile grid over
the survey, adjustable centre, grid, overlap and position angle, then **Send
to Mosaic planner**) and the Targets thumbnails. Wide fields keep the
Mellinger Milky Way panorama as a backdrop; the DSS2 map fades in as you zoom.

The mirror is **optional**: without it the sky shows symbols over the
panorama and the Framing Assistant previews the grid over black. To build it:

```bash
uv run scripts/fetch_skymap.py --max-order 3      # smoke test: 1,020 tiles, ~25 MB
uv run scripts/fetch_skymap.py                    # orders 0–7 (~3″/px): ~262k tiles, 13–20 GB
uv run scripts/fetch_skymap.py --status           # per-order coverage, no downloads
uv run scripts/fetch_skymap.py --allsky           # the Milky Way panorama
uv run scripts/fetch_skymap.py --min-order 8 --max-order 9 --cone 83.82 -5.39 3   # full resolution around Orion
```

Tiles go to `.cache/skymap/` (gitignored — **not** checked in, unlike the
star and DSO catalogs) in CDS's exact layout, so `rsync`ing a mirror from
another machine works too. The download is resumable; `--out` (or the
`SKYMAP_DIR` environment variable) puts it elsewhere, `--prune-above N` drops
the finest orders to recover space. A full-sky order 8 (~53 GB) or 9
(~210 GB) is not worth it — use `--cone` for the targets you image. Point the
server at the mirror with `--skymap-dir` if you moved it, and add
`--skymap-online` to let it fetch missing tiles from CDS on demand while the
download is still running.

**Copying the mirror to another install** doesn't need a second crawl of
CDS. Pack it once on the machine that has it, then pull it from there:

```bash
python3 scripts/pack_skymap.py pack             # → .cache/skymap/archive/ (one .tar per HiPS Dir + manifest.json)
python3 scripts/pack_skymap.py status           # what a new pack would rewrite
# on the other machine — the running server serves the archives at /api/skymap/archive/
python3 scripts/pack_skymap.py pull http://observatory:8080/api/skymap/archive
python3 scripts/pack_skymap.py pull http://observatory:8080/api/skymap/archive --max-order 6
python3 scripts/pack_skymap.py pull /media/usb/skymap-archive            # or from a copied folder
```

`pack` is incremental: it fingerprints each `Norder{k}/Dir{d}` (tile
count, bytes, newest mtime) and rewrites only the archives whose tiles
changed since the manifest was written — re-run it after any
`fetch_skymap.py` run and only the new Dirs are packed. `pull` resumes an
interrupted download, verifies every sha256, writes the tiles into the
HiPS tree and rebuilds `info.json` from what landed. The archives are plain
uncompressed tars (JPEGs don't compress), so `tar -xf Norder7_Dir0.tar -C
.cache/skymap` works by hand too. Use the HTTP port (8080) rather than the
self-signed HTTPS one, or pass `--insecure`.

## How it works

```
   KStars (Ekos Live "offline server")
         │  ws://<host>:8080/message/ekos
         │  ws://<host>:8080/media/ekos
         ▼
   ┌─────────────────────┐
   │     junos-server    │   Axum + Tokio relay
   │  (Rust, native)     │   also serves the frontend at /
   └─────────────────────┘
         ▲          │  ws://127.0.0.1:4410
         │          ▼
         │    junos-guider (optional) ◀── indiserver (INDI)
         │                            ◀── Ekos' PHD2 client (:4400)
         │  wss://<host>:8443/ws
         │
   Browser ── junos-web (Leptos + WebGPU)
```

KStars connects *inbound* to the relay as if it were `ekoslive.com`. A
broadcast channel fans every KStars event out to all connected browsers, and
browser commands are forwarded back to the attached KStars session. When
junos-guider runs, the relay also dials its local socket and carries the
guider's state, frames and commands to and from the Guide tab the same way.

The server does **no protocol translation** — messages flow through opaque.
All Ekos Live semantics live in the WASM client. Beyond the relay, the server
adds a handful of local HTTP APIs the browser cannot do on its own: the
captures-folder browser (`/api/files/*`), FITS thumbnailing, star detection
on focus frames, the offline sky map (`/api/skymap/*`), and
launching KStars, PHD2 or junos-guider on the host, or powering it off
(`/api/apps/*`). The one part that speaks Ekos Live itself is the internal
scheduler: it reads KStars' messages as they pass and sends KStars its own
commands, as a browser would.

## Repository layout

- **`junos-server/`** — the Axum/Tokio relay and local HTTP APIs.
- **`junos-web/`** — the Leptos + WebGPU browser app. Binary star and
  deep-sky catalogs live in `junos-web/public/`.
- **`junos-guider/`** — the PHD2-compatible autoguider daemon.
- **`junos-sched/`** — the internal scheduler's engine, plan model, `.esq`
  writer and astronomy math (a library, no I/O).
- **`scripts/`** — `gen_dso_catalog.py` builds the deep-sky catalog;
  `fetch_skymap.py` mirrors the DSS2 sky map and the Milky Way panorama.
- **`packaging/`** — Arch Linux package, portable tarball, and CI notes.
- **`nix/`**, **`flake.nix`** — dev shell, packages, and the NixOS module.
- **`justfile`**, **`Dockerfile`** — build entry points.
- **`kstars/`** — a read-only checkout of the upstream KStars C++ source,
  kept as the authoritative reference for the Ekos Live wire format. Not
  part of the build.
- **`phd2/`** — a read-only checkout of PHD2 2.6.14, the source
  `junos-guider` is ported from. Not part of the build; clone it with
  `git clone --depth 1 --branch v2.6.14 https://github.com/OpenPHDGuiding/phd2 phd2`.

## Packaging & CI

- [`.github/workflows/ci.yml`](.github/workflows/ci.yml) typechecks the four
  crates, checks the translations and runs the server, guider and scheduler
  tests on every push and pull request (`just check` plus `just test`).
- [`.github/workflows/release.yml`](.github/workflows/release.yml) builds the
  portable tarball and the Arch package for x86_64 and aarch64 — natively on
  both, no emulation — and attaches them to a GitHub Release. Trigger it by
  pushing a version tag:

  ```bash
  git tag 0.1.2 && git push origin 0.1.2
  ```

See [`packaging/README.cicd.md`](packaging/README.cicd.md) for details.

## License

Junos is licensed under the **GNU General Public License v3.0 or later**. See
[`LICENSE`](LICENSE).

The project also redistributes third-party data under **GPL-2.0-or-later**:
the Stellarium-derived nebula textures and constellation figures described in
Credits below. Upstream KStars/Ekos, whose protocol Junos speaks, is likewise
GPL-2.0-or-later.

`junos-guider` is a port of PHD2, distributed under the **BSD-3-Clause**
license: its notices are kept in
[`junos-guider/THIRD_PARTY.md`](junos-guider/THIRD_PARTY.md) and at the top
of every ported file.

## Credits

This project would not exist without the work of several upstream
projects. In particular:

- **[KStars / Ekos](https://kstars.kde.org/)** (KDE, GPL-2.0-or-later) —
  Junos speaks the Ekos Live wire format directly. The `kstars/`
  directory in this repo is a read-only checkout of the upstream KStars
  source kept as the authoritative protocol reference. All Ekos session
  logic, INDI device management, and plate-solving is performed by
  KStars itself; Junos is only a relay and a UI.

- **[PHD2 Guiding](https://openphdguiding.org)** (Open PHD Guiding
  development team, Craig Stark, Bret McKee, the Max Planck Society for the
  Gaussian-process guider, Ken Self for ZFilter and the polar tools;
  BSD-3-Clause) — `junos-guider` is a Rust port of PHD2 2.6.14: its
  algorithms, calibration, tools, logs and event-server protocol.

- **[Stellarium](https://stellarium.org/)** (Stellarium team,
  GPL-2.0-or-later) — the **constellation stick figures** baked into
  `junos-web/public/junos.bin` are built from Stellarium's
  `skycultures/modern_st` sky culture.

  Stellarium is licensed under the GNU General Public License v2 or
  later. The redistributed assets remain under that license; see
  <https://github.com/Stellarium/stellarium> for the upstream source
  and full license text.

- **Hipparcos / Tycho / AT-HYG** star catalogs and the **OpenNGC** deep-sky
  catalog feed the binary catalogs in `junos-web/public/`. Sky imagery is
  the **Digitized Sky Survey** (STScI/NASA), coloured and HEALPixed by
  **CDS** (`P/DSS2/color`), mirrored locally; the Milky Way panorama is
  Axel Mellinger's, via the CDS hips2fits service.

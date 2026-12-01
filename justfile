set shell := ["bash", "-cu"]

default: run

# Install all toolchain bits needed to build and run junos.
# Assumes `rustup` and `cargo` are already on PATH.
install: setup-tailwind
    rustup target add wasm32-unknown-unknown
    cargo install --locked trunk

# Rebuild WASM frontend (release) and server, then run the server.
run: build
    ./target/release/junos-server

# The server dials junos-guider on its own. Extra args go to the guider,
# e.g. `just guider --indi-host 10.0.0.7`; `just guider --sim` runs the gear
# simulator (built with the `sim` feature) instead of INDI.
# Build (release) and run junos-guider, beside a running `just run`.
guider *args:
    if [[ " {{args}} " == *" --sim "* ]]; then \
        cargo run --release -p junos-guider --features sim -- {{args}}; \
    else \
        cargo build --release -p junos-guider && ./target/release/junos-guider {{args}}; \
    fi

# Full release build: trunk (wasm) + cargo (server).
build: build-wasm build-server

build-wasm: ensure-trunk
    cd junos-web && trunk build --release
    ./scripts/precompress_dist.sh junos-web/dist

build-server:
    cargo build --release -p junos-server -p junos-guider

# Fast typecheck (no codegen) for the crates, and the i18n keys of both
# languages (a key missing from en.json or fr.json panics the app).
check:
    cargo check -p junos-web --target wasm32-unknown-unknown
    cargo check -p junos-server
    cargo check -p junos-guider --features sim
    cargo check -p junos-sched --tests
    python3 scripts/check_i18n.py

# Run the unit tests. Server-side only: junos-web is wasm-only (wgpu's
# webgpu backend does not build for the host), so its tests need a wasm
# runner and are not part of this recipe.
test:
    cargo test -p junos-server
    cargo test -p junos-guider
    cargo test -p junos-sched

# Dev loop: trunk watch in one terminal, `just dev-server` in another.
dev-wasm: ensure-trunk
    cd junos-web && trunk watch

# Make sure `trunk` is on PATH; if missing, add ~/.cargo/bin or install it.
ensure-trunk:
    if ! command -v trunk >/dev/null 2>&1; then \
        if [ -x "$HOME/.cargo/bin/trunk" ]; then \
            echo "trunk found in ~/.cargo/bin but not on PATH; add it to your shell rc:"; \
            echo '  export PATH="$HOME/.cargo/bin:$PATH"'; \
            exit 1; \
        else \
            echo "trunk not found; installing via cargo..."; \
            cargo install --locked trunk; \
        fi; \
    fi

# The server binds two ports by default: HTTP on 8080 (KStars-facing) and
# HTTPS on 8443 (browser-facing — required by iOS Safari for WebGPU). A
# self-signed cert is auto-generated into .certs/ on first run. Pass
# --no-https to skip TLS for headless/CI runs.
dev-server:
    cargo run -p junos-server

clean:
    cargo clean
    rm -rf junos-web/dist

# Generate a self-signed TLS cert into .certs/ covering localhost + the
# host's first non-loopback IPv4. Same shape the server would auto-create
# on first run; useful for pre-seeding (e.g. inside a Docker image).
gen-cert:
    mkdir -p .certs
    HOST_IP=$(hostname -I 2>/dev/null | awk '{print $1}'); \
    SAN="DNS:localhost,IP:127.0.0.1$([ -n "$HOST_IP" ] && echo ,IP:$HOST_IP)"; \
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
        -subj "/CN=junos-web" \
        -addext "subjectAltName=$SAN" \
        -keyout .certs/key.pem -out .certs/cert.pem
    @echo "Wrote .certs/cert.pem and .certs/key.pem"

# Build the Arch Linux package (x86_64 or aarch64) from the local git tree in an
# Arch container. Needs Docker with network access to Arch mirrors. Output lands
# in packaging/arch/*.pkg.tar.zst. Pass `arm64` to cross-build for Raspberry Pi
# (via qemu; slow — prefer `makepkg -si` natively on the Pi). Default: amd64.
arch-pkg arch="amd64":
    ./packaging/arch/build-local.sh {{arch}}

# Pack the offline sky map (.cache/skymap or $SKYMAP_DIR) into
# <skymap>/archive/ — one tar per HiPS Dir + manifest.json — which the
# running server serves at /api/skymap/archive/ for
# `python3 scripts/pack_skymap.py pull <url>` on another machine.
# Incremental: re-run after a fetch_skymap.py run to pack only the new Dirs.
skymap-pack *args:
    python3 scripts/pack_skymap.py pack {{args}}

# Download the Tailwind v3 standalone binary for the host arch (re-run to upgrade).
setup-tailwind:
    mkdir -p junos-web/bin
    case "$(uname -m)" in \
      x86_64)        tw=tailwindcss-linux-x64 ;; \
      aarch64|arm64) tw=tailwindcss-linux-arm64 ;; \
      *) echo "unsupported arch: $(uname -m)"; exit 1 ;; \
    esac; \
    curl -sLo junos-web/bin/tailwindcss \
      "https://github.com/tailwindlabs/tailwindcss/releases/download/v3.4.17/$tw"
    chmod +x junos-web/bin/tailwindcss

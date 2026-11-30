# sail-track

Firmware for an ESP32-WROOM-32 that reads NMEA GPS sentences and serves a live Leaflet map to a phone on the same hotspot. The binary crate is `sail-track`. It is `no_std` / `no_main` and runs on Embassy.

## Project overview

On boot the firmware starts the HAL, a small heap, and these Embassy tasks:

1. A GPS task reads UART2. GGA updates satellite count and HDOP. An RMC sentence with latitude and longitude pushes a fix onto a channel.
2. A Wi-Fi task joins a WPA2-Personal network (the phone hotspot) and reconnects after a drop. Wi-Fi power save stays off so multicast reaches the module.
3. A network task runs the Embassy TCP/IP stack (DHCP, DNS). The DHCP hostname is `sail-track`.
4. A track task is the only consumer of GPS fixes. It keeps a RAM ring of the current power cycle.
5. Three HTTP tasks serve the page on port 80.
6. An mDNS task answers `sail-track.local` and logs the DHCP address.

`main` then sleeps. Work happens in the tasks. Logging uses `log` and `esp-println`. The default level is `info` (`ESP_LOG` in `.cargo/esp-config.toml`, which `.cargo/config.toml` includes).

The phone opens `http://sail-track.local/` (or `http://<dhcp-address>/` from the serial log). It loads Leaflet and the OpenStreetMap tiles itself. The module sends the track and the live fix. Speeds below 1.35 knots are reported as 0 so a stationary receiver does not look like it is drifting.

MQTT publishing stays in the tree behind the `mqtt` feature and is not started. Enabling it does not yet publish and draw the same fix; that needs a second consumer of the GPS channel.

## Repository layout

```
.
├── .cargo/config.toml       # Xtensa target, rustflags, espflash runner; includes esp-config.toml
├── .cargo/esp-config.toml   # Runtime defaults (ESP_LOG)
├── .clippy.toml
├── .github/workflows/       # fmt, Clippy, and release build on the ESP32 target
├── .gitignore
├── AGENTS.md                # Notes for agents working in this repo
├── Cargo.toml               # Package sail-track and dependencies
├── Cargo.lock
├── build.rs                 # Linker script and Xtensa linker check
├── rust-toolchain.toml      # Rust channel `esp`
└── src/
    ├── main.rs              # Boot, pins, heap, task spawn
    ├── gps.rs               # NMEA parse and fix channel
    ├── ring.rs              # 2048-point track, 25 m spacing
    ├── track.rs             # GPS consumer, ring, and live events
    ├── web.rs               # HTTP page, SSE, and clear
    ├── index.html           # Leaflet page served at /
    ├── mdns.rs              # sail-track.local responder
    ├── mdns_packet.rs       # DNS query and answer bytes
    ├── mqtt.rs              # Broker publish, compiled with `--features mqtt`
    └── network.rs           # Wi-Fi station and Embassy net runner
```

## Features

- Wi-Fi station with WPA2-Personal and DHCP. Hostname `sail-track`.
- Page at `http://sail-track.local/` with Leaflet and OpenStreetMap loaded by the phone.
- Live marker for every accepted fix, and a blue track vertex about every 25 m.
- The track survives a page reload. It holds at most 2048 points, drops the oldest, and clears on reboot or on Limpar.
- NMEA 0183 GGA (satellite count and HDOP) and RMC (latitude, longitude, speed, course).
- Stationary filter: speed under 1.35 knots is sent as 0.
- Optional MQTT v5 publish (`--features mqtt`) of a packed fix, retained, 60-second keep-alive, clean start. Not started in the default firmware.
- Broker address from `HOST_IP` (IPv4 literal or hostname) when the `mqtt` feature is on. Port from `BROKER_PORT`, default `1884`.
- Wi-Fi reconnects after a drop. DHCP is waited on until a lease arrives.

## Hardware requirements

- ESP32-WROOM-32 (target `xtensa-esp32-none-elf`).
- USB connection to the ROM bootloader for `espflash`.
- Phone hotspot on 2.4 GHz using WPA2-Personal. The phone also loads the map tiles.
- GPS receiver that emits NMEA GGA and RMC at 9600 baud, 8N1, 3.3 V logic.

## Pin mapping

UART2 is the GPS port, 9600 baud.

| Signal | ESP32 pin | Connect to |
| --- | --- | --- |
| UART2 RX | GPIO16 | GPS TX |
| UART2 TX | GPIO17 | GPS RX |

GPIO6, GPIO7, GPIO8, GPIO9, GPIO10, GPIO11, and GPIO20 are used by the module and are not available. GPIO0, GPIO2, GPIO5, GPIO12, and GPIO15 strap the chip at reset. They can be used later, but check the module datasheet before assigning them.

## System architecture

```mermaid
flowchart LR
  gpsMod[GPS receiver] -->|NMEA 9600| uart[UART2 GPIO16 / GPIO17]
  uart --> gpsTask[gps_producer_task]
  gpsTask -->|GpsData channel, depth 4| trackTask[track_task]
  wifiTask[connection] --> radio[Wi-Fi station]
  radio --> netTask[net_task]
  netTask --> webTask[HTTP :80]
  netTask --> mdnsTask[mDNS]
  trackTask --> webTask
  webTask -->|SSE /events| phone[Phone browser]
```

`gps_producer_task` accumulates UART bytes into a line. A GGA sentence updates satellite count and HDOP. An RMC sentence with both latitude and longitude builds a `GpsData` and `try_send`s it. If the channel is full, that sample is dropped.

`track_task` stores the first fix and then a point only after the boat moves at least 25 m. The ring keeps 2048 points. `GET /events` sends `history` (`[[lat, lon], ...]`), then `fix` (`lat`, `lon`, `speed_knots`, `true_course` or `null`, `satellites`) and `vertex` (`[lat, lon]`). `POST /clear` empties the ring. A newer event stream sends `replaced` to the previous one.

The `mqtt` feature still publishes `GpsData` as raw big-endian bytes on the retained topic `location`. That task is not spawned.

`SSID` and `PASSWORD` are read at compile time. Changing them requires a rebuild. `HOST_IP` and `BROKER_PORT` are read only when building with `--features mqtt`.

## Build

Install the Espressif Rust toolchain and flash tool, then export the Xtensa environment. On Unix the build fails fast if `xtensa-esp32-elf-gcc` is not on `PATH`.

```sh
espup install
source "$HOME/export-esp.sh"
cargo install espflash
```

`SSID` and `PASSWORD` are required. `HOST_IP` is required only for a broker connection, and only the `--features mqtt` build includes that code. `BROKER_PORT` is optional there. The default firmware serves the map and does not open a broker socket.

```sh
source "$HOME/export-esp.sh"
SSID='your-hotspot' \
PASSWORD='your-password' \
cargo build --release
```

Build the dormant MQTT publisher with `--features mqtt`. `HOST_IP` is required for that connection. Omit `BROKER_PORT` to use `1884`. Override the log filter with `ESP_LOG` (`error`, `warn`, `info`, `debug`, `trace`).

## Upload

`.cargo/config.toml` sets the runner to `espflash flash --monitor --chip esp32`. `cargo run` builds, flashes through the USB bootloader, and opens the serial monitor.

```sh
source "$HOME/export-esp.sh"
SSID='your-hotspot' \
PASSWORD='your-password' \
cargo run --release
```

Pass extra arguments after `--` to select a port when more than one board is attached:

```sh
cargo run --release -- --port /dev/ttyUSB0
```

If flashing fails, put the board in bootloader mode, check serial-port permissions, and confirm the chip flag is `esp32`.

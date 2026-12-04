# Vela Tracker

Firmware for an ESP32-WROOM-32 that reads NMEA GPS sentences and publishes each fix to an MQTT v5 broker over Wi-Fi. The binary crate is `vela-tracker`. It is `no_std` / `no_main` and runs on Embassy.

## Project overview

![ESP32 and u-blox 8M GPS module wiring diagram](img/esp32-gps-wiring.png)


On boot the firmware starts the HAL, a small heap, and four Embassy tasks:

1. A GPS task reads UART2. GGA updates satellite count and HDOP. An RMC sentence with latitude and longitude pushes a fix onto a channel.
2. A Wi-Fi task joins a WPA2-Personal network and reconnects after a drop.
3. A network task runs the Embassy TCP/IP stack (DHCP, DNS).
4. An MQTT task waits for an address, connects to the broker, and publishes each fix.

`main` then sleeps. Work happens in the tasks. Logging uses `log` and `esp-println`. The default level is `info` (`ESP_LOG` in `.cargo/esp-config.toml`, which `.cargo/config.toml` includes).

Fixes are published as a 25-byte big-endian blob on the retained topic `location`, with MQTT client id `vela-tracker`. Speeds below 1.35 knots are reported as 0 so a stationary receiver does not look like it is drifting.

## Repository layout

```
.
├── .cargo/config.toml       # Xtensa target, rustflags, espflash runner; includes esp-config.toml
├── .cargo/esp-config.toml   # Runtime defaults (ESP_LOG)
├── .clippy.toml
├── .github/workflows/       # fmt, Clippy, and release build on the ESP32 target
├── .gitignore
├── AGENTS.md                # Notes for agents working in this repo
├── Cargo.toml               # Package vela-tracker and dependencies
├── Cargo.lock
├── build.rs                 # Linker script and Xtensa linker check
├── rust-toolchain.toml      # Rust channel `esp`
└── src/
    ├── main.rs              # Boot, pins, heap, task spawn
    ├── gps.rs               # NMEA parse and fix channel
    ├── mqtt.rs              # Broker connect and publish
    └── network.rs           # Wi-Fi station and Embassy net runner
```

## Features

- Wi-Fi station with WPA2-Personal and DHCP.
- NMEA 0183 GGA (satellite count and HDOP) and RMC (latitude, longitude, speed).
- Stationary filter: speed under 1.35 knots is sent as 0.
- MQTT v5 publish of a packed fix, retained, 60-second keep-alive, clean start.
- Broker address from `HOST_IP` (IPv4 literal or hostname). Port from `BROKER_PORT`, default `1884`.
- Wi-Fi reconnects after a drop. TCP and MQTT failures retry. DHCP is waited on until a lease arrives.

## Hardware requirements

- ESP32-WROOM-32 (target `xtensa-esp32-none-elf`).
- USB connection to the ROM bootloader for `espflash`.
- 2.4 GHz access point using WPA2-Personal.
- GPS receiver that emits NMEA GGA and RMC at 9600 baud, 8N1, 3.3 V logic.
- MQTT v5 broker reachable from that network. The default port matches rumqttd's v5 listener (`1884`).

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
  gpsTask -->|GpsData channel, depth 4| mqttTask[mqtt_task]
  wifiTask[connection] --> radio[Wi-Fi station]
  radio --> netTask[net_task]
  netTask --> mqttTask
  mqttTask -->|TCP MQTT v5 topic location| broker[MQTT broker]
```

`gps_producer_task` accumulates UART bytes into a line. A GGA sentence updates satellite count and HDOP. An RMC sentence with both latitude and longitude builds a `GpsData` and `try_send`s it. If the channel is full, that sample is dropped.

`mqtt_task` waits until the link is up and DHCP has an address, opens a TCP socket, and connects. It then blocks on the channel and publishes `GpsData` as raw bytes. A link, config, or publish failure ends the inner loop and the task connects again.

Wire format, big-endian, no padding (25 bytes):

| Offset | Size | Field | Type |
| --- | --- | --- | --- |
| 0 | 8 | latitude | f64, decimal degrees |
| 8 | 8 | longitude | f64, decimal degrees |
| 16 | 4 | speed | f32, knots |
| 20 | 4 | HDOP | f32 |
| 24 | 1 | satellites | u8 |

`HOST_IP`, `BROKER_PORT`, `SSID`, and `PASSWORD` are read at compile time. Changing them requires a rebuild.

## Build

Install the Espressif Rust toolchain and flash tool, then export the Xtensa environment. On Unix the build fails fast if `xtensa-esp32-elf-gcc` is not on `PATH`.

```sh
espup install
source "$HOME/export-esp.sh"
cargo install espflash
```

`SSID` and `PASSWORD` are required. `HOST_IP` is required for a successful broker connection. `BROKER_PORT` is optional.

```sh
source "$HOME/export-esp.sh"
SSID='your-ssid' \
PASSWORD='your-password' \
HOST_IP='10.0.0.10' \
BROKER_PORT='1884' \
cargo build --release
```

Omit `BROKER_PORT` to use `1884`. Override the log filter with `ESP_LOG` (`error`, `warn`, `info`, `debug`, `trace`).

## Upload

`.cargo/config.toml` sets the runner to `espflash flash --monitor --chip esp32`. `cargo run` builds, flashes through the USB bootloader, and opens the serial monitor.

```sh
source "$HOME/export-esp.sh"
SSID='your-ssid' \
PASSWORD='your-password' \
HOST_IP='10.0.0.10' \
cargo run --release
```

Pass extra arguments after `--` to select a port when more than one board is attached:

```sh
cargo run --release -- --port /dev/ttyUSB0
```

If flashing fails, put the board in bootloader mode, check serial-port permissions, and confirm the chip flag is `esp32`.

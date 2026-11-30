#![no_std]
#![no_main]
#![recursion_limit = "512"]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::{clock::CpuClock, rng::Rng, timer::timg::TimerGroup};
use log::info;

use sail_track as lib;

// use lib::mdns::mdns_task;
// use lib::track::track_task;

extern crate alloc;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    // generator version: 2.0.0
    // generator parameters: -o esp32 -o esp32-wroom-32 -o unstable-hal -o alloc -o embassy -o wifi -o log -o esp-backtrace -o ci -o agents -o neovim-rustaceanvim -o esp

    esp_println::logger::init_logger_from_env();

    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    // The following pins are used to bootstrap the chip. They are available
    // for use, but check the datasheet of the module for more information on them.
    // - GPIO0
    // - GPIO2
    // - GPIO5
    // - GPIO12
    // - GPIO15
    // These GPIO pins are in use by some feature of the module and should not be used.
    let _gpio6 = peripherals.GPIO6;
    let _gpio7 = peripherals.GPIO7;
    let _gpio8 = peripherals.GPIO8;
    let _gpio9 = peripherals.GPIO9;
    let _gpio10 = peripherals.GPIO10;
    let _gpio11 = peripherals.GPIO11;
    let _gpio20 = peripherals.GPIO20;

    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 98768);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    info!("embassy initialized!");

    let rng = Rng::new();
    let stack = lib::network::start_wifi(peripherals.WIFI, rng, &spawner).await;

    // Configure UART2 on GPIO16 (RX) and GPIO17 (TX) 9600 bps
    lib::gps::start_gps(
        peripherals.UART2,
        peripherals.GPIO16,
        peripherals.GPIO17,
        9600,
        &spawner,
    )
    .await;

    // spawner.spawn(track_task().expect("failed to spawn track task"));
    // spawner.spawn(mdns_task(stack).expect("failed to spawn mDNS task"));

    lib::web::spawn(stack, spawner);

    #[cfg(feature = "mqtt")]
    lib::mqtt::keep_compiled();

    loop {
        embassy_time::Timer::after(embassy_time::Duration::from_secs(60)).await;
    }
}

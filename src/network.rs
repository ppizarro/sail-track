use core::str::FromStr;
use embassy_executor::Spawner;
use embassy_net::{Runner, Stack, StackResources};
use embassy_time::{Duration, Timer};
use esp_hal::rng::Rng;
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config as WifiConfig, Interface, PowerSaveMode, WifiController,
    sta::StationConfig,
};
use log::{debug, error, info};

use crate::mk_static;

const SSID: &str = env!("SSID");
const PASSWORD: &str = env!("PASSWORD");
// IP Address/Subnet mask eg: STATIC_IP=192.168.0.50/24
const STATIC_IP: &str = env!("STATIC_IP");

pub async fn start_wifi(
    wifi: esp_hal::peripherals::WIFI<'static>,
    rng: Rng,
    spawner: &Spawner,
) -> Stack<'static> {
    let wifi_controller = esp_radio::wifi::WifiController::new(wifi, Default::default())
        .expect("failed to initialize Wi-Fi controller");
    let wifi_interface = esp_radio::wifi::Interface::station();

    let seed = (rng.random() as u64) << 32 | rng.random() as u64;

    let Ok(ip_addr) = embassy_net::Ipv4Cidr::from_str(STATIC_IP) else {
        error!("Invalid STATIC_IP");
        loop {}
    };

    let net_config = embassy_net::Config::ipv4_static(embassy_net::StaticConfigV4 {
        address: ip_addr,
        gateway: Default::default(),
        dns_servers: Default::default(),
    });

    let (stack, runner) = embassy_net::new(
        wifi_interface,
        net_config,
        mk_static!(StackResources<3>, StackResources::<3>::new()),
        seed,
    );

    spawner.spawn(connection(wifi_controller).expect("failed to spawn connection task"));
    spawner.spawn(net_task(runner).expect("failed to spawn network task"));

    stack
}

#[embassy_executor::task]
pub async fn connection(mut controller: WifiController<'static>) {
    debug!("start connection task");
    loop {
        if controller.is_connected() {
            let _ = controller.wait_for_disconnect_async().await;
            Timer::after(Duration::from_millis(5000)).await;
            continue;
        }

        let station_config = WifiConfig::Station(
            StationConfig::default()
                .with_ssid(SSID.try_into().expect("ssid is valid"))
                .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
                    PASSWORD.try_into().expect("password length is valid"),
                )),
        );
        controller
            .set_config(&station_config)
            .expect("failed to set WiFi configuration");
        // Modem sleep drops multicast, so the phone cannot resolve sail-track.local.
        if let Err(error) = controller.set_power_saving(PowerSaveMode::None) {
            error!("failed to disable wifi power save: {error:?}");
        }

        debug!("about to connect...");
        match controller.connect_async().await {
            Ok(_) => info!("wifi connected!"),
            Err(e) => {
                error!("failed to connect to wifi: {e:?}");
                Timer::after(Duration::from_millis(5000)).await
            }
        }
    }
}

#[embassy_executor::task]
pub async fn net_task(mut runner: Runner<'static, Interface>) {
    runner.run().await
}

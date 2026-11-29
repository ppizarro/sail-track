use embassy_net::Runner;
use embassy_time::{Duration, Timer};
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config as WifiConfig, Interface, WifiController, sta::StationConfig,
};
use log::{debug, error, info};

const SSID: &str = env!("SSID");
const PASSWORD: &str = env!("PASSWORD");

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

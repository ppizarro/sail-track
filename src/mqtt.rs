use core::num::NonZero;
use embassy_net::{IpAddress, Ipv4Address, Stack, dns::DnsQueryType, tcp::TcpSocket};
use embassy_time::{Duration, Timer};
use log::{debug, error, info};
use rust_mqtt::{
    Bytes,
    buffer::BumpBuffer,
    client::{
        Client,
        options::{ConnectOptions, PublicationOptions, TopicReference},
    },
    config::KeepAlive,
    types::{MqttString, TopicName},
};
use zerocopy::IntoBytes;

use crate::gps::GPS_CHANNEL;

const HOST_IP: Option<&'static str> = option_env!("HOST_IP");
const BROKER_PORT: Option<&'static str> = option_env!("BROKER_PORT");

#[embassy_executor::task]
pub async fn mqtt_task(stack: Stack<'static>) {
    let receiver = GPS_CHANNEL.receiver();
    let mut rx_buffer = [0; 4096];
    let mut tx_buffer = [0; 4096];

    loop {
        // Wait for network to be ready before attempting connection
        debug!("waiting for WiFi link to come up...");
        stack.wait_link_up().await;
        debug!("wiFi link up, waiting for network configuration...");

        // Wait for DHCP to assign an IP address
        stack.wait_config_up().await;

        debug!("waiting to get IP address...");
        loop {
            if let Some(config) = stack.config_v4() {
                debug!("got IP: {}", config.address);
                break;
            }
            Timer::after(Duration::from_millis(500)).await;
        }

        // Check if we still have a valid network config before proceeding
        if !stack.is_config_up() {
            debug!("network config lost, retrying...");
            continue;
        }

        Timer::after(Duration::from_millis(1_000)).await;

        let host = match HOST_IP {
            Some(h) => h,
            None => {
                error!(
                    "no HOST_IP set. Provide e.g. HOST_IP=10.0.0.10 (or hostname) and optional BROKER_PORT."
                );
                Timer::after(Duration::from_secs(5)).await;
                continue;
            }
        };

        // Default to rumqttd's v5 listener port (1884) unless overridden
        let port: u16 = BROKER_PORT
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(1884);

        // If host is an IPv4 literal, bypass DNS
        let address = match host.parse::<Ipv4Address>() {
            Ok(ipv4) => IpAddress::Ipv4(ipv4),
            Err(_) => match stack.dns_query(host, DnsQueryType::A).await {
                Ok(addresses) if !addresses.is_empty() => addresses[0],
                Ok(_) => {
                    error!("DNS query returned no addresses for {}", host);
                    Timer::after(Duration::from_secs(5)).await;
                    continue;
                }
                Err(e) => {
                    error!("DNS lookup error: {e:?}");
                    Timer::after(Duration::from_secs(5)).await;
                    continue;
                }
            },
        };

        let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
        socket.set_timeout(Some(embassy_time::Duration::from_secs(10)));

        let remote_endpoint = (address, port);
        debug!("connecting to MQTT broker at {}:{}...", host, port);
        let connection = socket.connect(remote_endpoint).await;
        if let Err(e) = connection {
            error!("connect error: {:?}", e);
            Timer::after(Duration::from_secs(5)).await;
            continue;
        }
        debug!("TCP connection stabelished!");

        let mut mqtt_buffer_storage = [0; 1024];
        let mut mqtt_buffer = BumpBuffer::new(&mut mqtt_buffer_storage);
        let mut client = Client::<_, _, 1, 1, 1, 1, 1, 1, 1>::new(&mut mqtt_buffer);
        // rumqttd rejects the default keep alive of 0, which disables keep alive
        let connect_options = ConnectOptions::new()
            .clean_start()
            .keep_alive(KeepAlive::Seconds(
                NonZero::new(60).expect("non-zero keep alive"),
            ));
        let client_id = MqttString::from_str("sail-track").expect("valid MQTT client id");

        if let Err(e) = client
            .connect(socket, &connect_options, Some(client_id))
            .await
        {
            error!("MQTT connect error: {:?}", e);
            continue;
        }
        info!("MQTT broker connected!");

        let topic =
            TopicName::new(MqttString::from_str("location").expect("valid MQTT topic string"))
                .expect("valid MQTT topic name");
        let publish_options = PublicationOptions::new(TopicReference::Name(topic)).retain();

        // Main sensor reading and publishing loop
        loop {
            // Check network state before attempting operations
            if !stack.is_link_up() || !stack.is_config_up() {
                debug!("network connection lost, reconnecting...");
                break;
            }

            let payload = receiver.receive().await;
            info!(
                "location: {:.6},{:.6} | velocity: {:.1} kn | course: {:.0}/{:.0} | satellites: {} HDOP: {:.1}",
                payload.lat,
                payload.lon,
                payload.speed_knots,
                payload.true_course,
                payload.magnetic_course,
                payload.satellites,
                payload.hdop,
            );
            if let Err(e) = client
                .publish(&publish_options, Bytes::from(payload.as_bytes()))
                .await
            {
                error!("MQTT publish error: {:?}", e);
                break;
            }
        }
    }
}

/// Keeps this module in a `mqtt` feature build without starting the broker task.
/// Publishing beside the page needs a second consumer of the GPS channel.
pub fn keep_compiled() {
    let _task = mqtt_task;
}

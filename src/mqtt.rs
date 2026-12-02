use core::num::NonZero;
use embassy_net::{IpAddress, Ipv4Address, Stack, dns::DnsQueryType, tcp::TcpSocket};
use embassy_time::{Duration, Timer};
use embedded_tls::{Aes128GcmSha256, TlsConfig, TlsConnection, TlsContext, UnsecureProvider};
use esp_hal::rng::Rng;
use log::{debug, error, info, warn};
use rust_mqtt::{
    Bytes,
    buffer::BumpBuffer,
    client::{
        Client,
        options::{ConnectOptions, PublicationOptions, TopicReference},
    },
    config::KeepAlive,
    types::{MqttBinary, MqttString, TopicName},
};
use zerocopy::IntoBytes;

use crate::gps::GPS_CHANNEL;

const MQTT_CLIENT_ID: &str = env!("MQTT_CLIENT_ID");
const MQTT_HOST: &str = env!("MQTT_HOST");
const MQTT_PORT: Option<&'static str> = option_env!("MQTT_PORT");
const MQTT_USER: &str = env!("MQTT_USER");
const MQTT_PASS: &str = env!("MQTT_PASS");
const MQTT_TOPIC: &str = concat!("frota/", env!("BOAT_ID"), "/gps");

// Gerador aleatório compatível com rand_core para o embedded-tls
struct EspRngWrapper(Rng);

impl rand_core::RngCore for EspRngWrapper {
    fn next_u32(&mut self) -> u32 {
        self.0.random()
    }
    fn next_u64(&mut self) -> u64 {
        ((self.0.random() as u64) << 32) | (self.0.random() as u64)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        self.0.read(dest);
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl rand_core::CryptoRng for EspRngWrapper {}

#[embassy_executor::task]
pub async fn mqtt_task(stack: Stack<'static>, rng: Rng) {
    let receiver = GPS_CHANNEL.receiver();
    let mut rx_buffer = [0; 4096];
    let mut tx_buffer = [0; 4096];

    // Buffers necessários para os records TLS (16 KB é o tamanho máximo de um record TLS)
    let mut tls_read_buf = [0; 16384];
    let mut tls_write_buf = [0; 16384];

    loop {
        debug!("waiting for WiFi link to come up...");
        stack.wait_link_up().await;
        debug!("wiFi link up, waiting for network configuration...");

        stack.wait_config_up().await;

        debug!("waiting to get IP address...");
        loop {
            if let Some(config) = stack.config_v4() {
                debug!("got IP: {}", config.address);
                break;
            }
            Timer::after(Duration::from_millis(500)).await;
        }

        if !stack.is_config_up() {
            warn!("network config lost, retrying...");
            continue;
        }

        Timer::after(Duration::from_millis(1_000)).await;

        // Porta padrão MQTT sobre TLS (MQTTS) no EMQX é 8883
        let port: u16 = MQTT_PORT
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(8883);

        let address = match MQTT_HOST.parse::<Ipv4Address>() {
            Ok(ipv4) => IpAddress::Ipv4(ipv4),
            Err(_) => match stack.dns_query(MQTT_HOST, DnsQueryType::A).await {
                Ok(addresses) if !addresses.is_empty() => addresses[0],
                Ok(_) => {
                    error!("DNS query returned no addresses for {}", MQTT_HOST);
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
        debug!("connecting TCP to {}:{}...", MQTT_HOST, port);
        if let Err(e) = socket.connect(remote_endpoint).await {
            error!("TCP connect error: {:?}", e);
            Timer::after(Duration::from_secs(5)).await;
            continue;
        }
        debug!("TCP connection established! Starting TLS handshake...");

        // Configuração TLS (SNI é obrigatório para EMQX Cloud / Serverless)
        let tls_config = TlsConfig::new()
            .with_server_name(MQTT_HOST)
            .enable_rsa_signatures();

        let mut tls_conn = TlsConnection::new(socket, &mut tls_read_buf, &mut tls_write_buf);

        let tls_rng = EspRngWrapper(rng);

        // Nota: `UnsecureProvider` criptografa o tráfego (TLS 1.3), mas não valida o certificado CA do servidor.
        // Para validar a CA em no_std, substitua `UnsecureProvider` por um verificador com o certificado raiz do EMQX.
        if let Err(e) = tls_conn
            .open(TlsContext::new(
                &tls_config,
                UnsecureProvider::new::<Aes128GcmSha256>(tls_rng),
            ))
            .await
        {
            error!("TLS handshake error: {:?}", e);
            Timer::after(Duration::from_secs(5)).await;
            continue;
        }
        info!("TLS handshake completed!");

        let mut mqtt_buffer_storage = [0; 1024];
        let mut mqtt_buffer = BumpBuffer::new(&mut mqtt_buffer_storage);
        let mut client = Client::<_, _, 1, 1, 1, 1, 1, 1, 1>::new(&mut mqtt_buffer);

        let connect_options = ConnectOptions::new()
            .clean_start()
            .keep_alive(KeepAlive::Seconds(
                NonZero::new(60).expect("non-zero keep alive"),
            ))
            .user_name(MqttString::from_str(MQTT_USER).expect("valid MQTT username"))
            .password(MqttBinary::from_slice(MQTT_PASS.as_bytes()).expect("valid MQTT password"));

        let client_id = MqttString::from_str(MQTT_CLIENT_ID).expect("valid MQTT client id");

        // Passa `tls_conn` (que implementa embedded_io_async::Read/Write) no lugar de `socket`
        if let Err(e) = client
            .connect(tls_conn, &connect_options, Some(client_id))
            .await
        {
            error!("MQTT connect error: {:?}", e);
            Timer::after(Duration::from_secs(5)).await;
            continue;
        }
        info!("EMQX broker connected via TLS!");

        let topic =
            TopicName::new(MqttString::from_str(MQTT_TOPIC).expect("valid MQTT topic string"))
                .expect("valid MQTT topic name");
        let publish_options = PublicationOptions::new(TopicReference::Name(topic)).retain();

        // Loop principal de leitura e publicação
        loop {
            if !stack.is_link_up() || !stack.is_config_up() {
                warn!("network connection lost, reconnecting...");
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

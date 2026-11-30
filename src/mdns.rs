use embassy_net::{
    IpAddress, IpEndpoint, Ipv4Address, Stack,
    udp::{PacketMetadata, UdpSocket},
};
use embassy_time::{Duration, Timer};
use log::{error, info};

use crate::mdns_packet;

const PORT: u16 = 5353;
const GROUP: Ipv4Address = Ipv4Address::new(224, 0, 0, 251);

struct Storage {
    rx_meta: [PacketMetadata; 4],
    tx_meta: [PacketMetadata; 4],
    rx: [u8; 512],
    tx: [u8; 512],
    packet: [u8; 512],
}

impl Storage {
    const fn new() -> Self {
        Self {
            rx_meta: [PacketMetadata::EMPTY; 4],
            tx_meta: [PacketMetadata::EMPTY; 4],
            rx: [0; 512],
            tx: [0; 512],
            packet: [0; 512],
        }
    }
}

static mut STORAGE: Storage = Storage::new();

#[embassy_executor::task]
pub async fn mdns_task(stack: Stack<'static>) -> ! {
    // SAFETY: this task is spawned once and is the only user of STORAGE.
    let storage = unsafe { &mut *core::ptr::addr_of_mut!(STORAGE) };
    stack.wait_config_up().await;
    if let Err(error) = stack.join_multicast_group(IpAddress::Ipv4(GROUP)) {
        error!("mDNS multicast join failed: {error:?}");
    }

    let mut socket = UdpSocket::new(
        stack,
        &mut storage.rx_meta,
        &mut storage.rx,
        &mut storage.tx_meta,
        &mut storage.tx,
    );
    if let Err(error) = socket.bind(PORT) {
        error!("mDNS bind failed: {error:?}");
        core::future::pending::<()>().await;
    }

    let mut announced: Option<Ipv4Address> = None;
    loop {
        let Some(ip) = ipv4(stack) else {
            announced = None;
            Timer::after(Duration::from_secs(1)).await;
            continue;
        };
        if announced != Some(ip) {
            info!("dhcp {ip}; page http://{ip}/ or http://sail-track.local/");
            if let Some(len) = mdns_packet::announce(ip.octets(), &mut storage.packet) {
                let group = IpEndpoint::new(IpAddress::Ipv4(GROUP), PORT);
                if let Err(error) = socket.send_to(&storage.packet[..len], group).await {
                    error!("mDNS announce failed: {error:?}");
                }
            }
            announced = Some(ip);
        }

        match embassy_time::with_timeout(
            Duration::from_secs(60),
            socket.recv_from(&mut storage.packet),
        )
        .await
        {
            Ok(Ok((len, from))) => {
                if mdns_packet::is_query_for_us(&storage.packet[..len]) {
                    let mut reply = [0u8; 512];
                    if let Some(n) =
                        mdns_packet::answer(&storage.packet[..len], ip.octets(), &mut reply)
                    {
                        if let Err(error) = socket.send_to(&reply[..n], from).await {
                            error!("mDNS reply failed: {error:?}");
                        }
                    }
                }
            }
            Ok(Err(error)) => {
                error!("mDNS recv failed: {error:?}");
                Timer::after(Duration::from_secs(1)).await;
            }
            Err(_) => {}
        }
    }
}

fn ipv4(stack: Stack<'_>) -> Option<Ipv4Address> {
    stack.config_v4().map(|config| config.address.address())
}

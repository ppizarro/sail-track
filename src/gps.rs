use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex,
    channel::{Channel, Sender},
};
use esp_hal::{Async, uart::Uart};
use heapless::string::String;
use log::{debug, error};
use nmea::{ParseResult, parse_str};
use zerocopy::{
    Immutable, IntoBytes,
    byteorder::big_endian::{F32, F64},
};

// GPS accuracy thresholds
const MIN_SPEED_THRESHOLD_KNOTS: f32 = 1.35;

#[repr(C)]
#[derive(Debug, Clone, Copy, IntoBytes, Immutable)]
pub struct GpsData {
    pub lat: F64,
    pub lon: F64,
    pub speed_knots: F32,
    pub hdop: F32,
    pub satellites: u8,
}

pub static GPS_CHANNEL: Channel<CriticalSectionRawMutex, GpsData, 4> = Channel::new();

pub struct GPSReader {
    nmea_line: String<128>,
    satellites: u32,
    hdop: f32,
}

impl GPSReader {
    pub fn new() -> Self {
        Self {
            nmea_line: String::new(),
            satellites: 0,
            hdop: 99.0,
        }
    }

    pub async fn read_and_produce<const N: usize>(
        &mut self,
        uart_gps: &mut Uart<'_, Async>,
        sender: Sender<'_, CriticalSectionRawMutex, GpsData, N>,
    ) {
        let mut rx_buf = [0u8; 64];

        match uart_gps.read_async(&mut rx_buf).await {
            Ok(bytes_read) => {
                for &byte in &rx_buf[..bytes_read] {
                    let c = byte as char;
                    if c == '\n' {
                        match parse_str(self.nmea_line.trim()) {
                            Ok(ParseResult::GGA(gga)) => {
                                self.satellites = gga.fix_satellites.unwrap_or(0);
                                self.hdop = gga.hdop.unwrap_or(99.0);
                            }
                            Ok(ParseResult::RMC(rmc)) => {
                                if let (Some(lat), Some(lon)) = (rmc.lat, rmc.lon) {
                                    let raw_speed_knots = rmc.speed_over_ground.unwrap_or(0.0);
                                    // Filter out static GPS drift when stationary
                                    let speed_knots = if raw_speed_knots < MIN_SPEED_THRESHOLD_KNOTS
                                    {
                                        0.0
                                    } else {
                                        raw_speed_knots
                                    };
                                    let payload = GpsData {
                                        lat: lat.into(),
                                        lon: lon.into(),
                                        speed_knots: speed_knots.into(),
                                        satellites: (self.satellites as u8).into(),
                                        hdop: self.hdop.into(),
                                    };
                                    // sender.send(payload).await;
                                    let _ = sender.try_send(payload);
                                }
                            }
                            _ => {}
                        }
                        self.nmea_line.clear();
                    } else if c != '\r' {
                        let _ = self.nmea_line.push(c);
                    }
                }
            }
            Err(e) => {
                error!("UART read error: {:?}", e);
            }
        }
    }
}

#[embassy_executor::task]
pub async fn gps_producer_task(mut uart_gps: Uart<'static, Async>) {
    let mut reader = GPSReader::new();
    let sender = GPS_CHANNEL.sender();

    debug!("waiting for GPS signal from satellites...");
    loop {
        reader.read_and_produce(&mut uart_gps, sender).await;
    }
}

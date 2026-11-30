#![no_std]

pub mod gps;
// pub mod mdns;
// pub mod mdns_packet;
#[cfg(feature = "mqtt")]
pub mod mqtt;
pub mod network;
pub mod ring;
// pub mod track;
pub mod web;

#[macro_export]
macro_rules! mk_static {
    ($t:ty,$val:expr) => {{
        static STATIC_CELL: static_cell::StaticCell<$t> = static_cell::StaticCell::new();
        #[deny(unused_attributes)]
        let x = STATIC_CELL.uninit().write($val);
        x
    }};
}

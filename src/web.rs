use alloc::boxed::Box;
use core::pin::Pin;
use embassy_net::{Stack, tcp::TcpSocket};
use embassy_time::{Duration, Timer};
use log::{debug, warn};
use picoserve::response::sse::{EventSource, EventWriter};

extern crate alloc;

use crate::{
    gps::{GPS_CHANNEL, GpsData},
    ring::{MIN_SPACING_M, Point, distance_m},
};
// use crate::track::{self, FixView, HistoryHold, Step};

const WEB_TASKS: u8 = 3;
const INDEX: &str = include_str!("index.html");

struct WebSlot {
    rx: [u8; 1024],
    tx: [u8; 2048],
    http: [u8; 1024],
}

impl WebSlot {
    const fn zero() -> Self {
        Self {
            rx: [0; 1024],
            tx: [0; 2048],
            http: [0; 1024],
        }
    }
}

static mut SLOT0: WebSlot = WebSlot::zero();
static mut SLOT1: WebSlot = WebSlot::zero();
static mut SLOT2: WebSlot = WebSlot::zero();

pub fn spawn(stack: Stack<'static>, spawner: embassy_executor::Spawner) {
    let config = config();
    for id in 0..WEB_TASKS {
        spawner.spawn(web_task(id, stack, config).expect("failed to spawn web task"));
    }
}

#[embassy_executor::task(pool_size = 3)]
async fn web_task(id: u8, stack: Stack<'static>, config: &'static picoserve::Config) -> ! {
    // SAFETY: each id is spawned once. The task keeps the slot for its lifetime.
    let slot = unsafe { slot(id) };
    loop {
        let mut socket = TcpSocket::new(stack, &mut slot.rx, &mut slot.tx);
        if let Err(error) = socket.accept(80).await {
            warn!("http accept {id} failed: {error:?}");
            Timer::after(Duration::from_secs(1)).await;
            continue;
        }
        serve_boxed(serve(config, socket, &mut slot.http)).await;
    }
}

/// Erases the picoserve future so the embassy task does not contain its layout.
fn serve_boxed<'a>(fut: impl Future<Output = ()> + 'a) -> Pin<Box<dyn Future<Output = ()> + 'a>> {
    Box::pin(fut)
}

async fn serve(
    config: &'static picoserve::Config,
    mut socket: TcpSocket<'_>,
    http_buffer: &mut [u8],
) {
    socket.set_timeout(Some(Duration::from_secs(120)));
    socket.set_keep_alive(Some(Duration::from_secs(30)));
    let app = app();
    if let Err(error) = picoserve::Server::new(&app, config, http_buffer)
        .serve(socket)
        .await
    {
        debug!("http closed: {error:?}");
    }
}

fn app() -> picoserve::Router<impl picoserve::routing::PathRouter> {
    picoserve::Router::new()
        .route(
            "/",
            picoserve::routing::get_service(picoserve::response::File::html(INDEX)),
        )
        .route("/events", picoserve::routing::get(events))
        .route("/clear", picoserve::routing::post(clear_track))
}

fn config() -> &'static picoserve::Config {
    let config = picoserve::Config::new(picoserve::Timeouts {
        start_read_request: Duration::from_secs(5),
        persistent_start_read_request: Duration::from_secs(5), // 1
        read_request: Duration::from_secs(5),                  // 1
        write: Duration::from_secs(60),                        // 1
    })
    .keep_connection_alive();

    picoserve::make_static!(picoserve::Config, config)
}

async fn events() -> picoserve::response::EventStream<LiveEvents> {
    picoserve::response::EventStream(LiveEvents)
}

async fn clear_track() -> picoserve::response::StatusCode {
    // track::clear();
    picoserve::response::StatusCode::NO_CONTENT
}

struct LiveEvents;

impl EventSource for LiveEvents {
    async fn write_events<W: picoserve::io::Write>(
        self,
        mut writer: EventWriter<'_, W>,
    ) -> Result<(), W::Error> {
        let receiver = GPS_CHANNEL.receiver();
        let mut last = None;
        // let session = track::claim_session();
        // let mut cursor = 0;
        // let mut send_history = true;
        // let mut wake = track::subscribe();
        loop {
            let fix = receiver.receive().await;
            if !fix.lat.get().is_finite() || !fix.lon.get().is_finite() {
                continue;
            }

            let mut buf = [0u8; 128];
            let len = format_fix(&mut buf, &fix);
            let text = core::str::from_utf8(&buf[..len]).unwrap_or("{}");
            writer.write_event("fix", text).await?;
            writer.flush().await?;

            let point = Point {
                lat: fix.lat.get() as f32,
                lon: fix.lon.get() as f32,
            };
            if let Some(l) = last {
                if distance_m(l, point) < MIN_SPACING_M {
                    continue;
                }
                let mut buf = [0u8; 48];
                let len = format_pair(&mut buf, point.lat, point.lon);
                let text = core::str::from_utf8(&buf[..len]).unwrap_or("[]");
                writer.write_event("vertex", text).await?;
                writer.flush().await?;
            }
            last = Some(point);
            // if !track::is_current(session) {
            //     return say_replaced(&mut writer).await;
            // }
            // if send_history {
            //     let Some(hold) = HistoryHold::try_begin(session) else {
            //         pause(&mut wake, false).await;
            //         continue;
            //     };
            //     cursor = hold.seq();
            //     writer.write_event("history", History(hold.len())).await?;
            //     writer.flush().await?;
            //     drop(hold);
            //     send_history = false;
            //     continue;
            // }
            // match track::poll(session, cursor) {
            //     Step::Idle => {
            //         let keepalive = pause(&mut wake, true).await;
            //         if keepalive {
            //             writer.write_keepalive().await?;
            //             writer.flush().await?;
            //         }
            //     }
            //     Step::Displaced => return say_replaced(&mut writer).await,
            //     Step::Fix { seq, fix } => {
            //         let mut buf = [0u8; 128];
            //         let len = format_fix(&mut buf, &fix);
            //         let text = core::str::from_utf8(&buf[..len]).unwrap_or("{}");
            //         writer.write_event("fix", text).await?;
            //         writer.flush().await?;
            //         cursor = seq;
            //     }
            //     Step::Vertex { seq, point } => {
            //         let mut buf = [0u8; 48];
            //         let len = track::format_pair(&mut buf, point.lat, point.lon);
            //         let text = core::str::from_utf8(&buf[..len]).unwrap_or("[]");
            //         writer.write_event("vertex", text).await?;
            //         writer.flush().await?;
            //         cursor = seq;
            //     }
            //     Step::Reload => send_history = true,
            // }
        }
    }
}

/*
struct History(usize);

impl EventData for History {
    async fn write_to<W: picoserve::io::Write>(
        self,
        writer: &mut EventDataWriter<W>,
    ) -> Result<(), W::Error> {
        writer.write("[").await?;
        let mut buf = [0u8; 48];
        for index in 0..self.0 {
            if index > 0 {
                writer.write(",").await?;
            }
            let len = track::point_text(index, &mut buf);
            let text = core::str::from_utf8(&buf[..len]).unwrap_or("null");
            writer.write(text).await?;
        }
        writer.write("]").await
    }
}

async fn say_replaced<W: picoserve::io::Write>(
    writer: &mut EventWriter<'_, W>,
) -> Result<(), W::Error> {
    writer.write_event("replaced", "").await?;
    writer.flush().await
}

/// Waits for the next track update, or up to 15 s when `keepalive` is set.
/// Returns whether the caller should write an SSE comment.
async fn pause(wake: &mut Option<track::WakeSub>, keepalive: bool) -> bool {
    let Some(wake) = wake else {
        Timer::after(Duration::from_millis(200)).await;
        return false;
    };
    if !keepalive {
        wake.wait().await;
        return false;
    }
    embassy_time::with_timeout(Duration::from_secs(15), wake.wait())
        .await
        .is_err()
}
*/

/// # Safety
///
/// `id` is 0, 1, or 2, and only the web task with that id calls this.
unsafe fn slot(id: u8) -> &'static mut WebSlot {
    let cell = match id {
        0 => core::ptr::addr_of_mut!(SLOT0),
        1 => core::ptr::addr_of_mut!(SLOT1),
        _ => core::ptr::addr_of_mut!(SLOT2),
    };
    unsafe { &mut *cell }
}

fn format_fix(buf: &mut [u8], fix: &GpsData) -> usize {
    use core::fmt::Write;
    struct Sink<'a> {
        buf: &'a mut [u8],
        len: usize,
    }
    impl Write for Sink<'_> {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let bytes = text.as_bytes();
            let end = self.len + bytes.len();
            if end > self.buf.len() {
                return Err(core::fmt::Error);
            }
            self.buf[self.len..end].copy_from_slice(bytes);
            self.len = end;
            Ok(())
        }
    }
    let mut sink = Sink { buf, len: 0 };
    write!(
        sink,
        "{{\"lat\":{:.6},\"lon\":{:.6},\"speed_knots\":{:.1},\"true_course\":",
        fix.lat, fix.lon, fix.speed_knots
    )
    .expect("fix formatting fits");
    let true_course = fix.true_course.get();
    if true_course.is_finite() {
        write!(sink, "{}", libm::roundf(true_course) as i32).expect("course formatting fits");
    } else {
        write!(sink, "null").expect("null course fits");
    }
    write!(sink, ",\"satellites\":{}}}", fix.satellites).expect("satellites formatting fits");
    sink.len
}

fn format_pair(buf: &mut [u8], lat: f32, lon: f32) -> usize {
    use core::fmt::Write;
    struct Sink<'a> {
        buf: &'a mut [u8],
        len: usize,
    }
    impl Write for Sink<'_> {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let bytes = text.as_bytes();
            let end = self.len + bytes.len();
            if end > self.buf.len() {
                return Err(core::fmt::Error);
            }
            self.buf[self.len..end].copy_from_slice(bytes);
            self.len = end;
            Ok(())
        }
    }
    let mut sink = Sink { buf, len: 0 };
    write!(sink, "[{lat:.6},{lon:.6}]").expect("point formatting fits");
    sink.len
}

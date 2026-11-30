//! Sole consumer of [`GPS_CHANNEL`](crate::gps::GPS_CHANNEL).
//!
//! Fixes update the live marker. Vertices are the points kept in the ring.
//! A new page connection replaces the previous one.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex},
    pubsub::{PubSubChannel, Subscriber},
};
use heapless::Deque;

use crate::gps::{GPS_CHANNEL, GpsData};
use crate::ring::{CAPACITY, Point, Ring};

const QUEUE: usize = 16;
const SUBSCRIBERS: usize = 4;
const PUBLISHERS: usize = 2;

static SESSION: AtomicU32 = AtomicU32::new(0);
static WAKE: PubSubChannel<CriticalSectionRawMutex, (), 4, SUBSCRIBERS, PUBLISHERS> =
    PubSubChannel::new();
static STATE: Mutex<CriticalSectionRawMutex, State> = Mutex::new(State::new());

struct State {
    ring: Ring,
    seq: u32,
    queue: Deque<LiveEvent, QUEUE>,
    overflow: bool,
    owner: u32,
    published: [Point; CAPACITY],
}

#[derive(Clone, Copy)]
struct LiveEvent {
    seq: u32,
    body: Body,
}

#[derive(Clone, Copy)]
enum Body {
    Fix(FixView),
    Vertex(Point),
    Reset,
}

#[derive(Clone, Copy)]
pub struct FixView {
    pub lat: f64,
    pub lon: f64,
    pub speed_knots: f32,
    pub true_course: f32,
    pub satellites: u8,
}

pub enum Step {
    Idle,
    Displaced,
    Fix {
        seq: u32,
        fix: FixView,
    },
    Vertex {
        seq: u32,
        point: Point,
    },
    /// The open page must replace its line with a fresh `history` snapshot.
    Reload,
}

pub struct HistoryHold {
    session: u32,
    len: usize,
    seq: u32,
}

pub struct WakeSub {
    inner: Subscriber<'static, CriticalSectionRawMutex, (), 4, SUBSCRIBERS, PUBLISHERS>,
}

impl State {
    const fn new() -> Self {
        Self {
            ring: Ring::new(),
            seq: 0,
            queue: Deque::new(),
            overflow: false,
            owner: 0,
            published: [Point { lat: 0.0, lon: 0.0 }; CAPACITY],
        }
    }
}

impl WakeSub {
    pub async fn wait(&mut self) {
        self.inner.next_message_pure().await;
    }
}

/// Critical-section access to the track.
///
/// Callers must not lock [`STATE`] again from `f`. `lock_mut` is undefined if it re-enters.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    // SAFETY: every closure only touches `state` and returns before the next lock.
    unsafe { STATE.lock_mut(f) }
}

impl HistoryHold {
    pub fn try_begin(session: u32) -> Option<Self> {
        with_state(|state| {
            if state.owner != 0 && state.owner != session {
                return None;
            }
            let len = state.ring.copy_into(&mut state.published);
            state.owner = session;
            Some(Self {
                session,
                len,
                seq: state.seq,
            })
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn seq(&self) -> u32 {
        self.seq
    }
}

impl Drop for HistoryHold {
    fn drop(&mut self) {
        with_state(|state| {
            if state.owner == self.session {
                state.owner = 0;
            }
        });
        poke();
    }
}

pub fn subscribe() -> Option<WakeSub> {
    WAKE.subscriber().ok().map(|inner| WakeSub { inner })
}

pub fn claim_session() -> u32 {
    let id = SESSION.fetch_add(1, Ordering::AcqRel) + 1;
    poke();
    id
}

pub fn is_current(session: u32) -> bool {
    SESSION.load(Ordering::Acquire) == session
}

pub fn poll(session: u32, cursor: u32) -> Step {
    if !is_current(session) {
        return Step::Displaced;
    }
    with_state(|state| {
        if state.owner != 0 && state.owner != session {
            return Step::Idle;
        }
        if state.overflow {
            state.overflow = false;
            state.queue.clear();
            return Step::Reload;
        }
        while let Some(event) = state.queue.front().copied() {
            state.queue.pop_front();
            if event.seq <= cursor {
                continue;
            }
            return match event.body {
                Body::Fix(fix) => Step::Fix {
                    seq: event.seq,
                    fix,
                },
                Body::Vertex(point) => Step::Vertex {
                    seq: event.seq,
                    point,
                },
                Body::Reset => Step::Reload,
            };
        }
        Step::Idle
    })
}

pub fn clear() {
    with_state(|state| {
        state.ring.clear();
        enqueue(state, Body::Reset);
    });
    poke();
}

pub fn point_text(index: usize, buf: &mut [u8]) -> usize {
    let point = with_state(|state| state.published[index]);
    format_pair(buf, point.lat, point.lon)
}

#[embassy_executor::task]
pub async fn track_task() {
    let receiver = GPS_CHANNEL.receiver();
    loop {
        ingest(receiver.receive().await);
    }
}

fn ingest(fix: GpsData) {
    let lat = fix.lat.get();
    let lon = fix.lon.get();
    let view = FixView {
        lat,
        lon,
        speed_knots: fix.speed_knots.get(),
        true_course: fix.true_course.get(),
        satellites: fix.satellites,
    };
    with_state(|state| {
        let stored = state.ring.observe(lat as f32, lon as f32);
        enqueue(state, Body::Fix(view));
        if stored {
            let point = state.ring.point(state.ring.len() - 1);
            enqueue(state, Body::Vertex(point));
        }
    });
    poke();
}

fn enqueue(state: &mut State, body: Body) {
    state.seq = state.seq.wrapping_add(1);
    let event = LiveEvent {
        seq: state.seq,
        body,
    };
    if state.queue.push_back(event).is_err() {
        state.overflow = true;
    }
}

fn poke() {
    if let Ok(publisher) = WAKE.publisher() {
        publisher.publish_immediate(());
    }
}

pub fn format_pair(buf: &mut [u8], lat: f32, lon: f32) -> usize {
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

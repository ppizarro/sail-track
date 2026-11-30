//! Decimated track of the current power cycle.
//!
//! The first accepted fix is stored. Later fixes are stored only after the
//! boat has moved at least [`MIN_SPACING_M`] from the last stored point.
//! The buffer keeps the newest [`CAPACITY`] points.

pub const CAPACITY: usize = 2048;
pub const MIN_SPACING_M: f32 = 3.0; // 25.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub lat: f32,
    pub lon: f32,
}

#[derive(Clone, Debug)]
pub struct Ring {
    points: [Point; CAPACITY],
    start: usize,
    len: usize,
}

impl Ring {
    pub const fn new() -> Self {
        Self {
            points: [Point { lat: 0.0, lon: 0.0 }; CAPACITY],
            start: 0,
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn point(&self, index: usize) -> Point {
        self.points[(self.start + index) % CAPACITY]
    }

    pub fn copy_into(&self, dest: &mut [Point]) -> usize {
        let len = self.len.min(dest.len());
        for (index, dest) in dest.iter_mut().enumerate().take(len) {
            *dest = self.point(index);
        }
        len
    }

    /// Stores `lat`/`lon` when it starts the track or moves at least 25 m.
    /// Returns whether a vertex was added.
    pub fn observe(&mut self, lat: f32, lon: f32) -> bool {
        if !lat.is_finite() || !lon.is_finite() {
            return false;
        }
        let point = Point { lat, lon };
        if self.len > 0 {
            let last = self.point(self.len - 1);
            if distance_m(last, point) < MIN_SPACING_M {
                return false;
            }
        }
        if self.len == CAPACITY {
            self.start = (self.start + 1) % CAPACITY;
            self.len -= 1;
        }
        let index = (self.start + self.len) % CAPACITY;
        self.points[index] = point;
        self.len += 1;
        true
    }
}

pub fn distance_m(a: Point, b: Point) -> f32 {
    let lat1 = f64::from(a.lat).to_radians();
    let lat2 = f64::from(b.lat).to_radians();
    let dlat = f64::from(b.lat - a.lat).to_radians();
    let dlon = f64::from(b.lon - a.lon).to_radians();
    let sin_dlat = libm::sin(dlat * 0.5);
    let sin_dlon = libm::sin(dlon * 0.5);
    let h = sin_dlat * sin_dlat + libm::cos(lat1) * libm::cos(lat2) * sin_dlon * sin_dlon;
    let h = h.clamp(0.0, 1.0);
    (2.0 * 6_371_000.0 * libm::asin(libm::sqrt(h))) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn north(meters: f32) -> f32 {
        meters / 111_320.0
    }

    #[test]
    fn first_fix_starts_the_track_and_a_short_move_does_not() {
        let mut ring = Ring::new();
        assert!(ring.observe(0.0, 0.0));
        assert!(!ring.observe(0.0, 0.0));
        let shy = north(10.0);
        assert!(distance_m(ring.point(0), Point { lat: shy, lon: 0.0 }) < MIN_SPACING_M);
        assert!(!ring.observe(shy, 0.0));
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn a_move_of_at_least_25m_adds_a_vertex() {
        let mut ring = Ring::new();
        assert!(ring.observe(0.0, 0.0));
        let far = north(30.0);
        assert!(distance_m(ring.point(0), Point { lat: far, lon: 0.0 }) >= MIN_SPACING_M);
        assert!(ring.observe(far, 0.0));
        assert_eq!(ring.len(), 2);
        assert_eq!(ring.point(1).lat, far);
    }

    #[test]
    fn the_oldest_point_drops_once_the_ring_is_full() {
        let mut ring = Ring::new();
        for i in 0..CAPACITY + 1 {
            assert!(ring.observe(north(30.0 * i as f32), 0.0));
        }
        assert_eq!(ring.len(), CAPACITY);
        let oldest = ring.point(0);
        let expected = north(30.0);
        assert!((oldest.lat - expected).abs() < 1.0e-5);
    }

    #[test]
    fn clear_starts_a_new_track() {
        let mut ring = Ring::new();
        assert!(ring.observe(1.0, 2.0));
        ring.clear();
        assert!(ring.is_empty());
        assert!(ring.observe(1.0, 2.0));
        assert_eq!(ring.len(), 1);
    }

    #[test]
    fn non_finite_positions_are_ignored() {
        let mut ring = Ring::new();
        assert!(!ring.observe(f32::NAN, 0.0));
        assert!(ring.is_empty());
    }
}

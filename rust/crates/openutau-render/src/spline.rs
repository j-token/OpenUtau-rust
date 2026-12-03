//! Catmull-Rom segment for spline pitch points (C# `Util/SplineInterpolate.cs`).

pub(crate) struct CubicSplineSegment {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    a: f64,
    b: f64,
    c: f64,
    d: f64,
}

impl CubicSplineSegment {
    #[allow(clippy::too_many_arguments)]
    pub fn new(x_1: f64, y_1: f64, x0: f64, y0: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let m0 = (y1 - y_1) * (x1 - x0) / (x1 - x_1);
        let m1 = (y2 - y0) * (x1 - x0) / (x2 - x0);
        Self {
            x0,
            y0,
            x1,
            y1,
            a: 2.0 * y0 - 2.0 * y1 + m0 + m1,
            b: -3.0 * y0 + 3.0 * y1 - 2.0 * m0 - m1,
            c: m0,
            d: y0,
        }
    }

    pub fn y_at(&self, x: f64) -> f64 {
        if x <= self.x0 {
            return self.y0;
        }
        if x >= self.x1 {
            return self.y1;
        }
        let t = (x - self.x0) / (self.x1 - self.x0);
        ((self.a * t + self.b) * t + self.c) * t + self.d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_passes_through_its_end_points() {
        let segment = CubicSplineSegment::new(-10.0, 0.0, 0.0, 0.0, 10.0, 100.0, 20.0, 100.0);

        assert_eq!(segment.y_at(0.0), 0.0);
        assert_eq!(segment.y_at(10.0), 100.0);
        assert_eq!(segment.y_at(5.0), 50.0);
    }
}

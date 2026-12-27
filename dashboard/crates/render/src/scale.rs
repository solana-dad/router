//! An axis: where a value stands on it, and which values it names.

/// Values from `least` to `most` over `length` pixels, or their logarithms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scale {
    pub least: f64,
    pub most: f64,
    pub length: f64,
    /// Each ten times as far from the last: `least` is above zero, and what
    /// is under it stands on it.
    pub log: bool,
}

impl Scale {
    pub fn at(&self, value: f64) -> f64 {
        let part = if self.log {
            let ratio = value.max(self.least) / self.least;
            ratio.ln() / (self.most / self.least).ln()
        } else {
            (value - self.least) / (self.most - self.least)
        };
        part * self.length
    }

    pub fn value(&self, at: f64) -> f64 {
        let part = at / self.length;
        if self.log {
            self.least * (self.most / self.least).powf(part)
        } else {
            self.least + part * (self.most - self.least)
        }
    }

    /// Round values of `unit`, `apart` pixels from one to the next at least.
    pub fn ticks(&self, apart: f64, unit: &str) -> Vec<f64> {
        let is_bytes = unit == "bytes";
        if self.log {
            return self.powers(apart, is_bytes);
        }
        let least = (self.most - self.least) * apart / self.length;
        let second = match unit {
            "ms" => 1e3,
            "us" => 1e6,
            _ => f64::INFINITY,
        };
        if least > second {
            return self.every(whole(least / second * 1e3) * second / 1e3);
        }
        if is_bytes {
            // A half and a quarter of one of its units are whole in the
            // unit under it.
            return self.every(least.max(1.0).log2().ceil().exp2());
        }
        let power = 10f64.powf(least.log10().floor());
        let step = [1.0, 2.0, 5.0, 10.0].map(|s| s * power);
        self.every(step.into_iter().find(|s| *s >= least).unwrap_or(least))
    }

    /// 1, 2 and 5 of each power of ten where they have the room; else the
    /// powers, or every other one, or fewer. Of bytes, 1, 10 and 100 of
    /// each unit, which is 1,024 of the last.
    fn powers(&self, apart: f64, is_bytes: bool) -> Vec<f64> {
        let (first, last) = (self.least.log10().floor(), self.most.log10().ceil());
        let powers = last - first;
        if powers.is_nan() || powers >= 100.0 {
            return Vec::new();
        }
        let ten = self.length / (self.most / self.least).log10();
        let every = (apart / ten).ceil().max(1.0) as i32;
        let of: &[f64] = if ten * 0.3 >= apart {
            &[1.0, 2.0, 5.0]
        } else {
            &[1.0]
        };
        let power = |p: i32| match is_bytes && p > 0 {
            true => 1024f64.powi(p / 3) * 10f64.powi(p % 3),
            false => 10f64.powi(p),
        };
        (first as i32..=last as i32)
            .filter(|p| p % every == 0)
            .flat_map(|p| of.iter().map(move |n| n * power(p)))
            .filter(|v| (self.least..=self.most).contains(v))
            .collect()
    }

    /// Round moments (Unix milliseconds), as [`Scale::ticks`].
    pub fn moments(&self, apart: f64) -> Vec<f64> {
        self.every(whole((self.most - self.least) * apart / self.length))
    }

    fn every(&self, step: f64) -> Vec<f64> {
        if !(step.is_finite() && step > 0.0) {
            return Vec::new();
        }
        let first = (self.least / step).ceil();
        let last = (self.most / step + 1e-9).floor();
        (0..=(last - first).max(-1.0) as i64)
            .map(|i| (first + i as f64) * step)
            .collect()
    }
}

/// The least step of a clock that is no shorter than `ms`.
fn whole(ms: f64) -> f64 {
    const STEPS: [f64; 19] = [
        1e3, 2e3, 5e3, 1e4, 1.5e4, 3e4, 6e4, 1.2e5, 3e5, 6e5, 9e5, 1.8e6, 3.6e6, 7.2e6, 1.08e7,
        2.16e7, 4.32e7, 8.64e7, 6.048e8,
    ];
    STEPS.into_iter().find(|s| *s >= ms).unwrap_or(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_axis_names_round_values_inside_it() {
        let s = Scale {
            least: 0.0,
            most: 97.0,
            length: 200.0,
            log: false,
        };
        assert_eq!(s.ticks(40.0, ""), [0.0, 20.0, 40.0, 60.0, 80.0]);
        assert_eq!((s.at(97.0), s.value(200.0)), (200.0, 97.0));
        let hour = Scale {
            least: 1_000.0,
            most: 3_601_000.0,
            length: 600.0,
            log: false,
        };
        assert_eq!(hour.moments(100.0).first(), Some(&600_000.0));
        assert_eq!(hour.moments(100.0).len(), 6);
    }

    #[test]
    fn a_time_is_cut_as_a_clock_is() {
        let s = |most| Scale {
            least: 0.0,
            most,
            length: 200.0,
            log: false,
        };
        assert_eq!(
            s(1e5).ticks(40.0, "ms"),
            [0.0, 3e4, 6e4, 9e4],
            "and not 60 s and 80 s"
        );
        assert_eq!(s(1e8).ticks(40.0, "us"), [0.0, 3e7, 6e7, 9e7]);
        assert_eq!(s(100.0).ticks(40.0, "ms").len(), 6);
    }

    #[test]
    fn a_scale_of_powers_gives_each_ten_the_same_room() {
        let s = Scale {
            least: 1.0,
            most: 1_000.0,
            length: 300.0,
            log: true,
        };
        assert!((s.at(10.0) - 100.0).abs() < 1e-9 && (s.at(100.0) - 200.0).abs() < 1e-9);
        assert_eq!(s.at(0.0), 0.0, "what is under stands on it");
        assert!((s.value(100.0) - 10.0).abs() < 1e-9);
        assert_eq!(s.ticks(40.0, ""), [1.0, 10.0, 100.0, 1_000.0]);
        assert_eq!(s.ticks(20.0, "").len(), 10);
        assert_eq!(s.ticks(150.0, ""), [1.0, 100.0]);
    }

    #[test]
    fn sizes_are_round_in_the_unit_they_are_read_in() {
        const KIB: f64 = 1024.0;
        let s = |least, most, log| Scale {
            least,
            most,
            length: 300.0,
            log,
        };
        assert_eq!(
            s(50.0 * KIB, 20.0 * KIB * KIB, true).ticks(40.0, "bytes"),
            [100.0 * KIB, KIB * KIB, 10.0 * KIB * KIB]
        );
        assert_eq!(
            s(0.0, 1_200_000.0, false).ticks(50.0, "bytes"),
            [0.0, 256.0 * KIB, 512.0 * KIB, 768.0 * KIB, KIB * KIB]
        );
    }
}

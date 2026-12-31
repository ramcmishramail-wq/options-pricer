//! Numerical building blocks: the normal distribution, complex numbers,
//! Gauss-Legendre quadrature and a small linear solver.

use std::ops::{Add, Div, Mul, Neg, Sub};

const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;

/// Standard normal density.
pub fn norm_pdf(x: f64) -> f64 {
    INV_SQRT_2PI * (-0.5 * x * x).exp()
}

/// Standard normal distribution function.
///
/// Hart's rational approximation as given by West (2005), "Better
/// approximations to cumulative normal functions", in the middle. Its relative
/// error grows in the tail, so beyond three standard deviations a continued
/// fraction takes over, which matters for deep out-of-the-money options.
pub fn norm_cdf(x: f64) -> f64 {
    let z = x.abs();
    let tail = if z < TAIL {
        central_tail(z)
    } else {
        norm_pdf(z) * mills_ratio(z)
    };
    if x > 0.0 {
        1.0 - tail
    } else {
        tail
    }
}

/// Logarithm of [`norm_cdf`], which stays finite long after the probability
/// itself has become too small to represent.
pub fn norm_ln_cdf(x: f64) -> f64 {
    if x < -TAIL {
        -0.5 * x * x + (INV_SQRT_2PI * mills_ratio(-x)).ln()
    } else if x > TAIL {
        (-norm_cdf(-x)).ln_1p()
    } else {
        norm_cdf(x).ln()
    }
}

/// Where the continued fraction takes over from the rational approximation.
const TAIL: f64 = 3.0;

/// Upper tail probability for `0 <= z < TAIL`.
fn central_tail(z: f64) -> f64 {
    let n = poly(
        z,
        &[
            3.526_249_659_989_11e-2,
            0.700_383_064_443_688,
            6.373_962_203_531_65,
            33.912_866_078_383,
            112.079_291_497_871,
            221.213_596_169_931,
            220.206_867_912_376,
        ],
    );
    let d = poly(
        z,
        &[
            8.838_834_764_831_84e-2,
            1.755_667_163_182_64,
            16.064_177_579_207,
            86.780_732_202_946_1,
            296.564_248_779_674,
            637.333_633_378_831,
            793.826_512_519_948,
            440.413_735_824_752,
        ],
    );
    (-0.5 * z * z).exp() * n / d
}

/// Upper tail probability divided by the density, for `z >= TAIL`.
fn mills_ratio(z: f64) -> f64 {
    // Continued fraction z + 1/(z + 2/(z + 3/...)), from the inside out.
    let f = (1..=30).rev().fold(z, |f, k| z + k as f64 / f);
    1.0 / f
}

/// Horner evaluation, highest power first.
fn poly(x: f64, coefficients: &[f64]) -> f64 {
    coefficients.iter().fold(0.0, |acc, c| acc * x + c)
}

/// Inverse of [`norm_cdf`] for `p` in (0, 1).
///
/// Acklam's approximation followed by one Halley step.
pub fn norm_inv(p: f64) -> f64 {
    if !(p > 0.0 && p < 1.0) {
        return if p == 0.0 {
            f64::NEG_INFINITY
        } else if p == 1.0 {
            f64::INFINITY
        } else {
            f64::NAN
        };
    }
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239,
    ];
    const B: [f64; 6] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
        1.0,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838,
        -2.549_732_539_343_734,
        4.374_664_141_464_968,
        2.938_163_982_698_783,
    ];
    const D: [f64; 5] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996,
        3.754_408_661_907_416,
        1.0,
    ];
    let tail = |q: f64| {
        let t = (-2.0 * q.ln()).sqrt();
        poly(t, &C) / poly(t, &D)
    };
    let x = if p < 0.02425 {
        tail(p)
    } else if p > 1.0 - 0.02425 {
        -tail(1.0 - p)
    } else {
        let q = p - 0.5;
        let r = q * q;
        poly(r, &A) * q / poly(r, &B)
    };
    let density = norm_pdf(x);
    if density == 0.0 {
        return x;
    }
    let u = (norm_cdf(x) - p) / density;
    x - u / (1.0 + 0.5 * x * u)
}

/// A complex number with just the operations that characteristic functions need.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const ZERO: Complex = Complex { re: 0.0, im: 0.0 };
    pub const ONE: Complex = Complex { re: 1.0, im: 0.0 };

    pub fn new(re: f64, im: f64) -> Self {
        Complex { re, im }
    }

    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    pub fn exp(self) -> Self {
        let r = self.re.exp();
        Complex::new(r * self.im.cos(), r * self.im.sin())
    }

    /// Principal logarithm of `1 + self`, accurate when `self` is small.
    pub fn ln_1p(self) -> Self {
        Complex::new(
            0.5 * (2.0 * self.re + self.re * self.re + self.im * self.im).ln_1p(),
            self.im.atan2(1.0 + self.re),
        )
    }

    /// Principal square root (non-negative real part).
    pub fn sqrt(self) -> Self {
        let r = self.abs();
        if r == 0.0 {
            return Complex::new(0.0, 0.0);
        }
        let t = (0.5 * (r + self.re.abs())).sqrt();
        if self.re >= 0.0 {
            Complex::new(t, self.im / (2.0 * t))
        } else {
            Complex::new(self.im.abs() / (2.0 * t), t.copysign(self.im))
        }
    }

    pub fn scale(self, k: f64) -> Self {
        Complex::new(self.re * k, self.im * k)
    }
}

impl Add for Complex {
    type Output = Complex;
    fn add(self, o: Complex) -> Complex {
        Complex::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for Complex {
    type Output = Complex;
    fn sub(self, o: Complex) -> Complex {
        Complex::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for Complex {
    type Output = Complex;
    fn mul(self, o: Complex) -> Complex {
        Complex::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

impl Div for Complex {
    type Output = Complex;
    fn div(self, o: Complex) -> Complex {
        let d = o.re * o.re + o.im * o.im;
        Complex::new(
            (self.re * o.re + self.im * o.im) / d,
            (self.im * o.re - self.re * o.im) / d,
        )
    }
}

impl Neg for Complex {
    type Output = Complex;
    fn neg(self) -> Complex {
        Complex::new(-self.re, -self.im)
    }
}

/// Nodes and weights of an n-point Gauss-Legendre rule on [-1, 1].
pub fn gauss_legendre(n: usize) -> Vec<(f64, f64)> {
    let mut rule = Vec::with_capacity(n);
    for i in 0..n {
        let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (n as f64 + 0.5)).cos();
        let mut slope = 1.0;
        for _ in 0..100 {
            let (mut previous, mut current) = (1.0, x);
            for k in 2..=n {
                let k = k as f64;
                let next = ((2.0 * k - 1.0) * x * current - (k - 1.0) * previous) / k;
                previous = current;
                current = next;
            }
            slope = n as f64 * (x * current - previous) / (x * x - 1.0);
            let step = current / slope;
            x -= step;
            if step.abs() < 1e-15 {
                break;
            }
        }
        rule.push((x, 2.0 / ((1.0 - x * x) * slope * slope)));
    }
    rule
}

/// The value that a `share` of the others, between 0 and 1, lie below.
pub(crate) fn quantile(mut values: Vec<f64>, share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[(share * values.len() as f64) as usize]
}

/// Solves `a x = b` by Gaussian elimination with partial pivoting.
/// Returns `None` when the matrix is singular to working precision.
pub fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    let scale = a.iter().flatten().fold(0.0_f64, |m, v| m.max(v.abs()));
    for col in 0..N {
        let pivot = (col..N).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        // Written so that a NaN pivot also counts as singular.
        if a[pivot][col].is_nan() || a[pivot][col].abs() <= 1e-14 * scale {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let pivot_row = a[col];
        for row in col + 1..N {
            let factor = a[row][col] / pivot_row[col];
            for (target, source) in a[row].iter_mut().zip(pivot_row).skip(col) {
                *target -= factor * source;
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..N).rev() {
        let known: f64 = (row + 1..N).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - known) / a[row][row];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} vs {b}");
    }

    #[test]
    fn normal_distribution_matches_tables() {
        // Reference values: 0.5 * erfc(-x / sqrt(2)) in double precision.
        for (x, p) in [
            (0.0, 0.5),
            (1.0, 0.841_344_746_068_542_9),
            (-1.96, 0.024_997_895_148_220_435),
            (3.0, 0.998_650_101_968_369_9),
        ] {
            close(norm_cdf(x), p, 1e-14);
        }
        for (x, p) in [
            (-6.0, 9.865_876_450_376_98e-10),
            (-8.0, 6.220_960_574_271_78e-16),
            (-20.0, 2.753_624_118_606_233e-89),
        ] {
            close(norm_cdf(x) / p, 1.0, 1e-12);
            close(norm_ln_cdf(x), f64::ln(p), 1e-12);
        }
        assert!(norm_cdf(f64::NAN).is_nan());
        assert_eq!(norm_cdf(-100.0), 0.0);
        // ln N(-100), from mpmath.
        close(norm_ln_cdf(-100.0), -5_005.524_208_694_205, 1e-9);
        close(norm_ln_cdf(5.0), -2.866_516_129_637_636e-7, 1e-20);
    }

    #[test]
    fn normal_inverse_round_trips() {
        for p in [1e-12, 1e-5, 0.02, 0.3, 0.5, 0.77, 0.99, 1.0 - 1e-9] {
            close(norm_cdf(norm_inv(p)) / p, 1.0, 1e-11);
        }
        assert_eq!(norm_inv(0.0), f64::NEG_INFINITY);
        assert!(norm_inv(1.5).is_nan());
    }

    #[test]
    fn complex_functions() {
        for z in [
            Complex::new(-3.0, 4.0),
            Complex::new(-3.0, -4.0),
            Complex::new(2.0, 1e-9),
        ] {
            let r = z.sqrt();
            let back = r * r;
            close(back.re, z.re, 1e-12);
            close(back.im, z.im, 1e-12);
            assert!(r.re >= 0.0);
            let e = z.ln_1p().exp();
            close(e.re, z.re + 1.0, 1e-12);
            close(e.im, z.im, 1e-12);
        }
    }

    #[test]
    fn quadrature_is_exact_for_polynomials() {
        let rule = gauss_legendre(8);
        close(rule.iter().map(|(_, w)| w).sum(), 2.0, 1e-14);
        // Degree 14 is below the 2n - 1 = 15 limit.
        close(
            rule.iter().map(|(x, w)| w * x.powi(14)).sum(),
            2.0 / 15.0,
            1e-14,
        );
    }

    #[test]
    fn linear_solver() {
        let x = solve([[0.0, 2.0], [3.0, 1.0]], [4.0, 5.0]).unwrap();
        close(x[0], 1.0, 1e-14);
        close(x[1], 2.0, 1e-14);
        assert!(solve([[1.0, 2.0], [2.0, 4.0]], [1.0, 2.0]).is_none());
    }
}

//! xoshiro256++ generator (Blackman and Vigna) with normal deviates.

/// A small, fast generator. Not suitable for cryptography.
#[derive(Debug, Clone)]
pub struct Rng {
    state: [u64; 4],
    spare: Option<f64>,
}

impl Rng {
    /// Seeds the state with SplitMix64, so nearby seeds give unrelated streams.
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let state = std::array::from_fn(|_| {
            z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        });
        Rng { state, spare: None }
    }

    pub fn next_u64(&mut self) -> u64 {
        let s = &mut self.state;
        let out = s[0].wrapping_add(s[3]).rotate_left(23).wrapping_add(s[0]);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        out
    }

    /// Advances by 2^128 draws, giving a stream that cannot overlap this one in
    /// practice. Used to hand each batch of paths its own generator.
    pub fn jump(&mut self) {
        const JUMP: [u64; 4] = [
            0x180e_c6d3_3cfd_0aba,
            0xd5a6_1266_f0c9_392c,
            0xa958_2618_e03f_c9aa,
            0x39ab_dc45_29b1_661c,
        ];
        let mut next = [0u64; 4];
        for word in JUMP {
            for bit in 0..64 {
                if word >> bit & 1 == 1 {
                    for (n, s) in next.iter_mut().zip(self.state) {
                        *n ^= s;
                    }
                }
                self.next_u64();
            }
        }
        self.state = next;
        self.spare = None;
    }

    /// Uniform on [0, 1) with 53 random bits.
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// How many of the events happen that come at random, `mean` of them on average.
    pub fn poisson(&mut self, mean: f64) -> usize {
        // Times between events are exponential, so their sum passes the mean when a
        // product of uniforms falls below exp(-mean). Many are counted in parts,
        // because that number could become too small to represent.
        let mut count = 0;
        let mut left = mean;
        while left > 0.0 {
            let part = left.min(500.0);
            let end = (-part).exp();
            let mut product = self.uniform();
            while product > end {
                product *= self.uniform();
                count += 1;
            }
            left -= part;
        }
        count
    }

    /// Standard normal deviate (Marsaglia's polar method).
    pub fn normal(&mut self) -> f64 {
        if let Some(z) = self.spare.take() {
            return z;
        }
        loop {
            let u = 2.0 * self.uniform() - 1.0;
            let v = 2.0 * self.uniform() - 1.0;
            let r = u * u + v * v;
            if r > 0.0 && r < 1.0 {
                let scale = (-2.0 * r.ln() / r).sqrt();
                self.spare = Some(v * scale);
                return u * scale;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_reference_implementation() {
        let mut rng = Rng {
            state: [1, 2, 3, 4],
            spare: None,
        };
        let expected = [
            41_943_041,
            58_720_359,
            3_588_806_011_781_223,
            3_591_011_842_654_386,
        ];
        for e in expected {
            assert_eq!(rng.next_u64(), e);
        }
    }

    #[test]
    fn normal_moments() {
        let mut rng = Rng::new(7);
        let n = 1_000_000;
        let mut m = [0.0; 4];
        for _ in 0..n {
            let z = rng.normal();
            for (k, total) in m.iter_mut().enumerate() {
                *total += z.powi(k as i32 + 1) / n as f64;
            }
        }
        for (got, want) in m.iter().zip([0.0, 1.0, 0.0, 3.0]) {
            assert!((got - want).abs() < 0.03, "{m:?}");
        }
    }

    #[test]
    fn poisson_moments() {
        // The mean and the variance of the counts are both the expected number. The
        // last one is counted in parts.
        let mut rng = Rng::new(9);
        for expected in [0.0, 0.05, 3.0, 40.0, 1200.0] {
            let n = 20_000;
            let counts: Vec<f64> = (0..n).map(|_| rng.poisson(expected) as f64).collect();
            let mean = counts.iter().sum::<f64>() / n as f64;
            let variance = counts.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / n as f64;
            let error = (expected / n as f64).sqrt();
            assert!((mean - expected).abs() <= 4.0 * error, "{expected}: {mean}");
            // The variance of the squares is expected + 2 expected².
            let error = ((expected + 2.0 * expected * expected) / n as f64).sqrt();
            assert!(
                (variance - expected).abs() <= 4.0 * error,
                "{expected}: {variance}"
            );
        }
    }

    #[test]
    fn jump_changes_the_stream() {
        let mut a = Rng::new(1);
        let mut b = a.clone();
        b.jump();
        assert_ne!(a.next_u64(), b.next_u64());
    }
}

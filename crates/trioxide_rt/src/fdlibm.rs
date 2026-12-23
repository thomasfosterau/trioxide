//! The functions of fdlibm that V8 uses and the `libm` crate computes differently.
//!
//! `libm` is a port of musl, which keeps some of fdlibm's functions, revises others (`sin` and
//! `cos` evaluate their polynomials in another order) and replaces the rest. V8 kept fdlibm's
//! originals, whose results differ in the last bit for a few inputs in a hundred. These are
//! the originals, with V8's one change (see [`pow`]), so results match V8's bit for bit. The
//! order of the operations matters: do not simplify them.
//!
//! Based on fdlibm 5.3 and FreeBSD's msun:
//!
//! > Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//! >
//! > Developed at SunSoft, a Sun Microsystems, Inc. business.
//! > Permission to use, copy, modify, and distribute this software is freely granted, provided
//! > that this notice is preserved.

#![expect(
    clippy::excessive_precision,
    clippy::unreadable_literal,
    clippy::many_single_char_names,
    reason = "constants and names are fdlibm's"
)]
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "the algorithms take doubles apart into words"
)]

use core::f64::consts::{E, FRAC_2_PI, FRAC_PI_2, LN_2 as LN2, LOG2_E, LOG10_E, PI};

use libm::{atan, expm1, scalbn};

use crate::fpu::{floor, sqrt};

/// The high word: sign, exponent and the top 20 bits of the mantissa.
fn high(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}

fn with_high(x: f64, high: i32) -> f64 {
    f64::from_bits((u64::from(high as u32) << 32) | (x.to_bits() & 0xffff_ffff))
}

/// `x` with its low 32 bits cleared, so that products of two such numbers are nearly exact.
fn head(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & !0xffff_ffff)
}

const TWO54: f64 = 18014398509481984.0;
const LN2_HI: f64 = 6.93147180369123816490e-01;
const LN2_LO: f64 = 1.90821492927058770002e-10;

/// `Math.sin`.
pub(crate) fn sin(x: f64) -> f64 {
    let magnitude = high(x) & 0x7fffffff;
    if magnitude <= 0x3fe921fb {
        return kernel_sin(x, None);
    }
    if magnitude >= 0x7ff00000 {
        return f64::NAN;
    }
    let (quadrant, y0, y1) = rem_pio2(x);
    match quadrant & 3 {
        0 => kernel_sin(y0, Some(y1)),
        1 => kernel_cos(y0, y1),
        2 => -kernel_sin(y0, Some(y1)),
        _ => -kernel_cos(y0, y1),
    }
}

/// `Math.cos`.
pub(crate) fn cos(x: f64) -> f64 {
    let magnitude = high(x) & 0x7fffffff;
    if magnitude <= 0x3fe921fb {
        return kernel_cos(x, 0.0);
    }
    if magnitude >= 0x7ff00000 {
        return f64::NAN;
    }
    let (quadrant, y0, y1) = rem_pio2(x);
    match quadrant & 3 {
        0 => kernel_cos(y0, y1),
        1 => -kernel_sin(y0, Some(y1)),
        2 => -kernel_cos(y0, y1),
        _ => kernel_sin(y0, Some(y1)),
    }
}

/// `sin(x + tail)` for |x| ≤ π/4.
fn kernel_sin(x: f64, tail: Option<f64>) -> f64 {
    const S1: f64 = -1.66666666666666324348e-01;
    const S2: f64 = 8.33333333332248946124e-03;
    const S3: f64 = -1.98412698298579493134e-04;
    const S4: f64 = 2.75573137070700676789e-06;
    const S5: f64 = -2.50507602534068634195e-08;
    const S6: f64 = 1.58969099521155010221e-10;

    if high(x) & 0x7fffffff < 0x3e400000 {
        return x;
    }
    let z = x * x;
    let v = z * x;
    let r = S2 + z * (S3 + z * (S4 + z * (S5 + z * S6)));
    match tail {
        None => x + v * (S1 + z * r),
        Some(y) => x - ((z * (0.5 * y - v * r) - y) - v * S1),
    }
}

/// `cos(x + y)` for |x| ≤ π/4 and a tail `y`.
fn kernel_cos(x: f64, y: f64) -> f64 {
    const C1: f64 = 4.16666666666666019037e-02;
    const C2: f64 = -1.38888888888741095749e-03;
    const C3: f64 = 2.48015872894767294178e-05;
    const C4: f64 = -2.75573143513906633035e-07;
    const C5: f64 = 2.08757232129817482790e-09;
    const C6: f64 = -1.13596475577881948265e-11;

    let magnitude = high(x) & 0x7fffffff;
    if magnitude < 0x3e400000 {
        return 1.0;
    }
    let z = x * x;
    let r = z * (C1 + z * (C2 + z * (C3 + z * (C4 + z * (C5 + z * C6)))));
    if magnitude < 0x3fd33333 {
        return 1.0 - (0.5 * z - (z * r - x * y));
    }
    let qx = if magnitude > 0x3fe90000 {
        0.28125
    } else {
        with_high(0.0, magnitude - 0x00200000)
    };
    let hz = 0.5 * z - qx;
    let a = 1.0 - qx;
    a - (hz - (z * r - x * y))
}

/// The quadrant of `x`, and its remainder modulo π/2 as a head and a tail. `x` is finite.
fn rem_pio2(x: f64) -> (i32, f64, f64) {
    const TO_INT: f64 = 1.5 / f64::EPSILON;
    /// π/2 in pieces of 33 bits, each with what remains after it.
    const PIO2_1: f64 = 1.57079632673412561417e+00;
    const PIO2_1T: f64 = 6.07710050650619224932e-11;
    const PIO2_2: f64 = 6.07710050630396597660e-11;
    const PIO2_2T: f64 = 2.02226624879595063154e-21;
    const PIO2_3: f64 = 2.02226624871116645580e-21;
    const PIO2_3T: f64 = 8.47842766036889956997e-32;

    let exponent = |x: f64| (high(x) >> 20) & 0x7ff;
    if high(x) & 0x7fffffff > 0x413921fb {
        // |x| > 2^19 π
        return rem_pio2_large(x);
    }
    let n = (x * FRAC_2_PI + TO_INT) - TO_INT;
    let mut r = x - n * PIO2_1;
    let mut w = n * PIO2_1T;
    let mut y = r - w;
    // For a small multiple whose high word isn't `x`'s, too few bits cancel to matter.
    let near = n.abs() >= 32.0 || high(n * FRAC_PI_2) == high(x);
    if near && exponent(x) - exponent(y) > 16 {
        let t = r;
        w = n * PIO2_2;
        r = t - w;
        w = n * PIO2_2T - ((t - r) - w);
        y = r - w;
        if exponent(x) - exponent(y) > 49 {
            let t = r;
            w = n * PIO2_3;
            r = t - w;
            w = n * PIO2_3T - ((t - r) - w);
            y = r - w;
        }
    }
    (n as i32, y, (r - y) - w)
}

/// [`rem_pio2`] for large `x`, by multiplying with as many bits of 2/π as it takes (Payne and
/// Hanek's method). Numbers are in chunks of 24 bits.
fn rem_pio2_large(x: f64) -> (i32, f64, f64) {
    /// 2/π.
    const TWO_OVER_PI: [i32; 66] = [
        0xA2F983, 0x6E4E44, 0x1529FC, 0x2757D1, 0xF534DD, 0xC0DB62, 0x95993C, 0x439041, 0xFE5163,
        0xABDEBB, 0xC561B7, 0x246E3A, 0x424DD2, 0xE00649, 0x2EEA09, 0xD1921C, 0xFE1DEB, 0x1CB129,
        0xA73EE8, 0x8235F5, 0x2EBB44, 0x84E99C, 0x7026B4, 0x5F7E41, 0x3991D6, 0x398353, 0x39F49C,
        0x845F8B, 0xBDF928, 0x3B1FF8, 0x97FFDE, 0x05980F, 0xEF2F11, 0x8B5A0A, 0x6D1F6D, 0x367ECF,
        0x27CB09, 0xB74F46, 0x3F669E, 0x5FEA2D, 0x7527BA, 0xC7EBE5, 0xF17B3D, 0x0739F7, 0x8A5292,
        0xEA6BFB, 0x5FB11F, 0x8D5D08, 0x560330, 0x46FC7B, 0x6BABF0, 0xCFBC20, 0x9AF436, 0x1DA9E3,
        0x91615E, 0xE61B08, 0x659985, 0x5F14A0, 0x68408D, 0xFFD880, 0x4D7327, 0x310606, 0x1556CA,
        0x73A8C9, 0x60E27B, 0xC08C6B,
    ];
    const PIO2: [f64; 8] = [
        1.57079625129699707031e+00,
        7.54978941586159635335e-08,
        5.39030252995776476554e-15,
        3.28200341580791294123e-22,
        1.27065575308067607349e-29,
        1.22933308981111328932e-36,
        2.73370053816464559624e-44,
        2.16741683877804819444e-51,
    ];
    /// How many chunks of 2/π to start with, less one.
    const FIRST: usize = 4;
    const TWO24: f64 = 16777216.0;
    const TWO_24: f64 = 1.0 / TWO24;

    // |x| = (chunks[0] + chunks[1] 2^-24 + chunks[2] 2^-48) 2^scale
    let magnitude = high(x) & 0x7fffffff;
    let scale = (magnitude >> 20) - 1046;
    let mut rest = with_high(x, magnitude - (scale << 20));
    let mut chunks = [0.0; 3];
    for chunk in &mut chunks[..2] {
        *chunk = f64::from(rest as i32);
        rest = (rest - *chunk) * TWO24;
    }
    chunks[2] = rest;
    let last = chunks.iter().rposition(|&chunk| chunk != 0.0).unwrap_or(0);

    let start = ((scale - 3) / 24).max(0);
    let mut q0 = scale - 24 * (start + 1);
    let chunk_of_pi = |i: usize| {
        usize::try_from(start + i as i32 - last as i32).map_or(0.0, |i| f64::from(TWO_OVER_PI[i]))
    };
    // The product's chunk `i`, where `chunks[j]` meets chunk `i - j` of 2/π.
    let product =
        |i: usize| (0..=last).fold(0.0, |sum, j| sum + chunks[j] * chunk_of_pi(last + i - j));

    let mut q = [0.0; 20];
    for (i, q) in q.iter_mut().enumerate().take(FIRST + 1) {
        *q = product(i);
    }
    let mut iq = [0_i32; 20];
    let mut jz = FIRST;
    let (n, half, mut z) = loop {
        let mut z = q[jz];
        for (i, j) in (1..=jz).rev().enumerate() {
            let carry = f64::from((TWO_24 * z) as i32);
            iq[i] = (z - TWO24 * carry) as i32;
            z = q[j - 1] + carry;
        }
        z = scalbn(z, q0);
        z -= 8.0 * floor(z * 0.125);
        let mut n = z as i32;
        z -= f64::from(n);
        // 0 if the fraction is below a half, 2 if only `z` says that it isn't, else positive.
        let mut half = 0;
        if q0 > 0 {
            let top = iq[jz - 1] >> (24 - q0);
            n += top;
            iq[jz - 1] -= top << (24 - q0);
            half = iq[jz - 1] >> (23 - q0);
        } else if q0 == 0 {
            half = iq[jz - 1] >> 23;
        } else if z >= 0.5 {
            half = 2;
        }
        if half > 0 {
            // Take the fraction from one.
            n += 1;
            let mut carry = false;
            for chunk in &mut iq[..jz] {
                if carry {
                    *chunk = 0xffffff - *chunk;
                } else if *chunk != 0 {
                    carry = true;
                    *chunk = 0x1000000 - *chunk;
                }
            }
            match q0 {
                1 => iq[jz - 1] &= 0x7fffff,
                2 => iq[jz - 1] &= 0x3fffff,
                _ => {}
            }
            if half == 2 {
                z = 1.0 - z;
                if carry {
                    z -= scalbn(1.0, q0);
                }
            }
        }
        if z == 0.0 && iq[FIRST..jz].iter().all(|&chunk| chunk == 0) {
            // Everything cancelled: use more of 2/π.
            let more = 1 + iq[..FIRST]
                .iter()
                .rev()
                .take_while(|&&chunk| chunk == 0)
                .count();
            for (i, q) in q.iter_mut().enumerate().skip(jz + 1).take(more) {
                *q = product(i);
            }
            jz += more;
            continue;
        }
        break (n, half, z);
    };

    if z == 0.0 {
        loop {
            jz -= 1;
            q0 -= 24;
            if iq[jz] != 0 {
                break;
            }
        }
    } else {
        z = scalbn(z, -q0);
        if z >= TWO24 {
            let carry = f64::from((TWO_24 * z) as i32);
            iq[jz] = (z - TWO24 * carry) as i32;
            jz += 1;
            q0 += 24;
            iq[jz] = carry as i32;
        } else {
            iq[jz] = z as i32;
        }
    }

    // Multiply the fraction by π/2.
    let mut unit = scalbn(1.0, q0);
    for i in (0..=jz).rev() {
        q[i] = unit * f64::from(iq[i]);
        unit *= TWO_24;
    }
    let mut parts = [0.0; 20];
    for i in 0..=jz {
        parts[i] = (0..=i.min(FIRST)).fold(0.0, |sum, k| sum + PIO2[k] * q[jz - i + k]);
    }
    let sum = parts[..=jz].iter().rev().fold(0.0, |sum, part| sum + part);
    let tail = parts[1..=jz]
        .iter()
        .fold(parts[0] - sum, |sum, part| sum + part);
    let sign = if (half == 0) == (x > 0.0) { 1.0 } else { -1.0 };
    (
        if x > 0.0 { n & 7 } else { -(n & 7) },
        sign * sum,
        sign * tail,
    )
}

/// The coefficients of log(1+s) - log(1-s), after 2s.
const LG: [f64; 7] = [
    6.666666666666735130e-01,
    3.999999999940941908e-01,
    2.857142874366239149e-01,
    2.222219843214978396e-01,
    1.818357216161805012e-01,
    1.531383769920937332e-01,
    1.479819860511658591e-01,
];

/// `Math.log`.
pub(crate) fn log(mut x: f64) -> f64 {
    if !(x > 0.0) {
        return if x == 0.0 {
            f64::NEG_INFINITY
        } else {
            f64::NAN
        };
    }
    if x == f64::INFINITY {
        return x;
    }
    let mut k = 0;
    if high(x) < 0x00100000 {
        k = -54;
        x *= TWO54;
    }
    // x = 2^k (1 + f), with √2/2 < 1 + f < √2
    k += (high(x) >> 20) - 1023;
    let hx = high(x) & 0xfffff;
    let i = (hx + 0x95f64) & 0x100000;
    let f = with_high(x, hx | (i ^ 0x3ff00000)) - 1.0;
    k += i >> 20;
    let dk = f64::from(k);
    if 0xfffff & (2 + hx) < 3 {
        // |f| < 2^-20
        if f == 0.0 {
            return if k == 0 {
                0.0
            } else {
                dk * LN2_HI + dk * LN2_LO
            };
        }
        let r = f * f * (0.5 - 0.33333333333333333 * f);
        return if k == 0 {
            f - r
        } else {
            dk * LN2_HI - ((r - dk * LN2_LO) - f)
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * (LG[1] + w * (LG[3] + w * LG[5]));
    let t2 = z * (LG[0] + w * (LG[2] + w * (LG[4] + w * LG[6])));
    let r = t2 + t1;
    if (hx - 0x6147a) | (0x6b851 - hx) > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            f - (hfsq - s * (hfsq + r))
        } else {
            dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - r)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

/// `Math.log10`.
pub(crate) fn log10(mut x: f64) -> f64 {
    const LOG10_2_HI: f64 = 3.01029995663611771306e-01;
    const LOG10_2_LO: f64 = 3.69423907715893078616e-13;

    if !(x > 0.0 && x < f64::INFINITY) || x == 1.0 {
        return log(x);
    }
    let mut k = 0;
    if high(x) < 0x00100000 {
        k = -54;
        x *= TWO54;
    }
    k += (high(x) >> 20) - 1023;
    let i = i32::from(k < 0);
    let y = f64::from(k + i);
    let x = with_high(x, (high(x) & 0xfffff) | ((0x3ff - i) << 20));
    let z = y * LOG10_2_LO + LOG10_E * log(x);
    z + y * LOG10_2_HI
}

/// `Math.log1p`.
pub(crate) fn log1p(x: f64) -> f64 {
    let hx = high(x);
    let magnitude = hx & 0x7fffffff;
    if x <= -1.0 {
        return if x == -1.0 {
            f64::NEG_INFINITY
        } else {
            f64::NAN
        };
    }
    if magnitude >= 0x7ff00000 {
        return x;
    }
    if magnitude < 0x3e200000 {
        return if magnitude < 0x3c900000 {
            x
        } else {
            x - x * x * 0.5
        };
    }
    // 1 + x = 2^k (1 + f), and `c` corrects for rounding 1 + x.
    let (mut k, mut f, mut c, mut hu) = (0, x, 0.0, 1);
    if hx >= 0x3fda827a || (hx < 0 && magnitude >= 0x3fd2bec4) {
        let mut u = x;
        if hx < 0x43400000 {
            u = 1.0 + x;
            k = (high(u) >> 20) - 1023;
            c = if k > 0 { 1.0 - (u - x) } else { x - (u - 1.0) };
            c /= u;
        } else {
            k = (hx >> 20) - 1023;
        }
        hu = high(u) & 0xfffff;
        if hu < 0x6a09e {
            u = with_high(u, hu | 0x3ff00000);
        } else {
            k += 1;
            u = with_high(u, hu | 0x3fe00000);
            hu = (0x100000 - hu) >> 2;
        }
        f = u - 1.0;
    }
    let hfsq = 0.5 * f * f;
    let dk = f64::from(k);
    if hu == 0 {
        // |f| < 2^-20
        if f == 0.0 {
            return if k == 0 {
                0.0
            } else {
                dk * LN2_HI + (c + dk * LN2_LO)
            };
        }
        let r = hfsq * (1.0 - 0.66666666666666666 * f);
        return if k == 0 {
            f - r
        } else {
            dk * LN2_HI - ((r - (dk * LN2_LO + c)) - f)
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let r = z * LG.iter().rev().fold(0.0, |sum, lg| lg + z * sum);
    if k == 0 {
        f - (hfsq - s * (hfsq + r))
    } else {
        dk * LN2_HI - ((hfsq - (s * (hfsq + r) + (dk * LN2_LO + c))) - f)
    }
}

/// `Math.exp`. V8 returns exactly `Math.E` for 1, where fdlibm is an ulp off.
pub(crate) fn exp(x: f64) -> f64 {
    if x == 1.0 { E } else { libm::exp(x) }
}

/// `Math.atan2`.
pub(crate) fn atan2(y: f64, x: f64) -> f64 {
    const PI_LO: f64 = 1.2246467991473531772e-16;

    if !(y.is_finite() && x.is_finite()) || x == 0.0 || y == 0.0 {
        return libm::atan2(y, x);
    }
    if x == 1.0 {
        return atan(y);
    }
    // How much larger `y`'s exponent is.
    let k = (high(y.abs()) - high(x.abs())) >> 20;
    if k > 60 {
        return (FRAC_PI_2 + 0.5 * PI_LO).copysign(y);
    }
    let z = if x < 0.0 && k < -60 {
        0.0
    } else {
        atan((y / x).abs())
    };
    match (x > 0.0, y > 0.0) {
        (true, true) => z,
        (true, false) => -z,
        (false, true) => PI - (z - PI_LO),
        (false, false) => (z - PI_LO) - PI,
    }
}

/// Above this, e^x overflows but e^x / 2 may not.
const EXP_OVERFLOW: f64 = 709.7822265625;
/// Above this, e^x / 2 overflows.
const HALF_EXP_OVERFLOW: f64 = 710.4758600739439;

/// `half * e^x` for x ≥ 22.
fn scaled_exp(half: f64, x: f64) -> f64 {
    if x < EXP_OVERFLOW {
        half * exp(x)
    } else if x <= HALF_EXP_OVERFLOW {
        let w = exp(0.5 * x);
        half * w * w
    } else {
        half * f64::INFINITY
    }
}

/// `Math.sinh`.
pub(crate) fn sinh(x: f64) -> f64 {
    const TWO_M28: f64 = 3.725290298461914e-9;
    let magnitude = x.abs();
    let half = 0.5_f64.copysign(x);
    if x.is_nan() || magnitude < TWO_M28 {
        x
    } else if magnitude < 1.0 {
        let t = expm1(magnitude);
        half * (2.0 * t - t * t / (t + 1.0))
    } else if magnitude < 22.0 {
        let t = expm1(magnitude);
        half * (t + t / (t + 1.0))
    } else {
        scaled_exp(half, magnitude)
    }
}

/// `Math.cosh`.
pub(crate) fn cosh(x: f64) -> f64 {
    let x = x.abs();
    if x.is_nan() {
        x
    } else if high(x) < 0x3fd62e43 {
        let t = expm1(x);
        let w = 1.0 + t;
        if high(x) < 0x3c800000 {
            w
        } else {
            1.0 + (t * t) / (w + w)
        }
    } else if x < 22.0 {
        let t = exp(x);
        0.5 * t + 0.5 / t
    } else {
        scaled_exp(0.5, x)
    }
}

/// `Math.tanh`.
pub(crate) fn tanh(x: f64) -> f64 {
    let magnitude = x.abs();
    if x.is_nan() || high(magnitude) < 0x3e300000 {
        return x;
    }
    let z = if magnitude >= 22.0 {
        1.0
    } else if magnitude >= 1.0 {
        1.0 - 2.0 / (expm1(2.0 * magnitude) + 2.0)
    } else {
        let t = expm1(-2.0 * magnitude);
        -t / (t + 2.0)
    };
    z.copysign(x)
}

/// `Math.asinh`.
pub(crate) fn asinh(x: f64) -> f64 {
    let magnitude = x.abs();
    let hx = high(magnitude);
    if !(0x3e300000..0x7ff00000).contains(&hx) {
        return x;
    }
    let w = if hx > 0x41b00000 {
        log(magnitude) + LN2
    } else if hx > 0x40000000 {
        log(2.0 * magnitude + 1.0 / (sqrt(x * x + 1.0) + magnitude))
    } else {
        let t = x * x;
        log1p(magnitude + t / (1.0 + sqrt(1.0 + t)))
    };
    w.copysign(x)
}

/// `Math.acosh`.
pub(crate) fn acosh(x: f64) -> f64 {
    let hx = high(x);
    if !(x >= 1.0) {
        f64::NAN
    } else if x == f64::INFINITY {
        x
    } else if hx >= 0x41b00000 {
        log(x) + LN2
    } else if x == 1.0 {
        0.0
    } else if hx > 0x40000000 {
        let t = x * x;
        log(2.0 * x - 1.0 / (x + sqrt(t - 1.0)))
    } else {
        let t = x - 1.0;
        log1p(t + sqrt(2.0 * t + t * t))
    }
}

/// `Math.atanh`.
pub(crate) fn atanh(x: f64) -> f64 {
    let magnitude = x.abs();
    if !(magnitude <= 1.0) {
        return f64::NAN;
    }
    if magnitude == 1.0 {
        return f64::INFINITY.copysign(x);
    }
    let hx = high(magnitude);
    if hx < 0x3e300000 {
        return x;
    }
    let double = magnitude + magnitude;
    let t = if hx < 0x3fe00000 {
        0.5 * log1p(double + double * magnitude / (1.0 - magnitude))
    } else {
        0.5 * log1p(double / (1.0 - magnitude))
    };
    t.copysign(x)
}

/// `Math.cbrt`.
pub(crate) fn cbrt(x: f64) -> f64 {
    const B1: u32 = 715094163;
    const B2: u32 = 696219795;
    const P0: f64 = 1.87595182427177009643;
    const P1: f64 = -1.88497979543377169875;
    const P2: f64 = 1.621429720105354466140;
    const P3: f64 = -0.758397934778766047437;
    const P4: f64 = 0.145996192886612446982;

    let magnitude = x.abs();
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    // Within 5 bits, from dividing the exponent by 3.
    let estimate = if high(magnitude) < 0x00100000 {
        high(magnitude * TWO54) as u32 / 3 + B2
    } else {
        high(magnitude) as u32 / 3 + B1
    };
    let mut t = with_high(0.0, estimate as i32).copysign(x);
    // To 23 bits, by a polynomial.
    let r = (t * t) * (t / x);
    t *= (P0 + r * (P1 + r * P2)) + ((r * r) * r) * (P3 + r * P4);
    t = f64::from_bits((t.to_bits() + 0x80000000) & 0xffffffffc0000000);
    // To 53 bits, by a step of Newton's method.
    let s = t * t;
    let r = x / s;
    t + t * ((r - t) / (t + t + r))
}

/// `x` to the power `y`, by C's rules; `math::pow` handles where JavaScript's differ.
///
/// Computes y·log2(x) in extra precision and raises 2 to it. fdlibm then adjusts the result by
/// the rounding error of the argument, which V8's copy leaves out.
pub(crate) fn pow(x: f64, y: f64) -> f64 {
    let magnitude = x.abs();
    let ordinary = magnitude != 0.0 && magnitude.is_finite() && magnitude != 1.0;
    // `libm` agrees on every special case. From |y| = 2^64 on, the result is 0, 1 or ∞.
    if !ordinary || !(y.abs() < 18446744073709551616.0) || y == 0.0 {
        return libm::pow(x, y);
    }
    if y == 1.0 {
        return x;
    } else if y == -1.0 {
        return 1.0 / x;
    } else if y == 2.0 {
        return x * x;
    } else if y == 0.5 && x > 0.0 {
        return sqrt(x);
    }
    let mut sign = 1.0;
    if x < 0.0 {
        if y != floor(y) {
            return f64::NAN;
        }
        if y * 0.5 != floor(y * 0.5) {
            sign = -1.0;
        }
    }
    sign * pow_positive(magnitude, y)
}

/// [`pow`] for a positive, finite `x` other than 1 and |y| < 2^64.
fn pow_positive(x: f64, y: f64) -> f64 {
    /// -(1024 - log2(the largest finite double + half an ulp))
    const OVERFLOW_TAIL: f64 = 8.0085662595372944372e-17;
    let (t1, t2) = if y.abs() > 2147483648.0 {
        // Overflows or underflows unless `x` is very close to 1.
        let hx = high(x);
        if !(0x3fefffff..=0x3ff00000).contains(&hx) {
            return if (hx < 0x3ff00000) == (y < 0.0) {
                f64::INFINITY
            } else {
                0.0
            };
        }
        log2_near_one(x)
    } else {
        log2_in_two(x)
    };

    // z + p_l = y log2(x), to more than 53 bits
    let y1 = head(y);
    let p_l = (y - y1) * t1 + y * t2;
    let p_h = y1 * t1;
    let z = p_l + p_h;
    if z > 1024.0 || (z == 1024.0 && p_l + OVERFLOW_TAIL > z - p_h) {
        return f64::INFINITY;
    }
    if z < -1075.0 || (z == -1075.0 && p_l <= z - p_h) {
        return 0.0;
    }
    exp2_of_two(p_h, p_l, z)
}

/// log2(x) as a head of 32 bits and a tail, for |x - 1| ≤ 2^-20.
fn log2_near_one(x: f64) -> (f64, f64) {
    const IVLN2_H: f64 = 1.44269502162933349609e+00;
    const IVLN2_L: f64 = 1.92596299112661746887e-08;
    let t = x - 1.0;
    let w = (t * t) * (0.5 - t * (0.3333333333333333333333 - t * 0.25));
    let u = IVLN2_H * t;
    let v = t * IVLN2_L - w * LOG2_E;
    let t1 = head(u + v);
    (t1, v - (t1 - u))
}

/// log2(x) as a head of 32 bits and a tail.
fn log2_in_two(x: f64) -> (f64, f64) {
    const TWO53: f64 = 9007199254740992.0;
    /// 1 and 1.5, and log2 of them as a head and a tail.
    const BP: [f64; 2] = [1.0, 1.5];
    const DP_H: [f64; 2] = [0.0, 5.84962487220764160156e-01];
    const DP_L: [f64; 2] = [0.0, 1.35003920212974897128e-08];
    const L1: f64 = 5.99999999999994648725e-01;
    const L2: f64 = 4.28571428578550184252e-01;
    const L3: f64 = 3.33333329818377432918e-01;
    const L4: f64 = 2.72728123808534006489e-01;
    const L5: f64 = 2.30660745775561754067e-01;
    const L6: f64 = 2.06975017800338417784e-01;
    /// 2 / (3 ln 2), and as a head and a tail.
    const CP: f64 = 9.61796693925975554329e-01;
    const CP_H: f64 = 9.61796700954437255859e-01;
    const CP_L: f64 = -7.02846165095275826516e-09;

    let (mut x, mut n) = if high(x) < 0x00100000 {
        (x * TWO53, -53)
    } else {
        (x, 0)
    };
    n += (high(x) >> 20) - 0x3ff;
    let j = high(x) & 0xfffff;
    let mut hx = j | 0x3ff00000;
    let k = usize::from((0x3988f..0xbb67a).contains(&j));
    if j >= 0xbb67a {
        n += 1;
        hx -= 0x00100000;
    }
    x = with_high(x, hx);

    // ss = s_h + s_l = (x - BP[k]) / (x + BP[k])
    let u = x - BP[k];
    let v = 1.0 / (x + BP[k]);
    let ss = u * v;
    let s_h = head(ss);
    let t_h = with_high(
        0.0,
        ((hx >> 1) | 0x20000000) + 0x00080000 + ((k as i32) << 18),
    );
    let t_l = x - (t_h - BP[k]);
    let s_l = v * ((u - s_h * t_h) - s_h * t_l);
    let s2 = ss * ss;
    let r =
        s2 * s2 * (L1 + s2 * (L2 + s2 * (L3 + s2 * (L4 + s2 * (L5 + s2 * L6))))) + s_l * (s_h + ss);
    let s2 = s_h * s_h;
    let t_h = head(3.0 + s2 + r);
    let t_l = r - ((t_h - 3.0) - s2);
    let u = s_h * t_h;
    let v = s_l * t_h + t_l * ss;
    let p_h = head(u + v);
    let p_l = v - (p_h - u);
    let z_h = CP_H * p_h;
    let z_l = CP_L * p_h + p_l * CP + DP_L[k];
    let t = f64::from(n);
    let t1 = head(((z_h + z_l) + DP_H[k]) + t);
    (t1, z_l - (((t1 - t) - DP_H[k]) - z_h))
}

/// `2^(p_h + p_l)`, where `z` is their rounded sum, between -1075 and 1024.
fn exp2_of_two(mut p_h: f64, p_l: f64, z: f64) -> f64 {
    const P1: f64 = 1.66666666666666019037e-01;
    const P2: f64 = -2.77777777770155933842e-03;
    const P3: f64 = 6.61375632143793436117e-05;
    const P4: f64 = -1.65339022054652515390e-06;
    const P5: f64 = 4.13813679705723846039e-08;
    const LG2_H: f64 = 6.93147182464599609375e-01;
    const LG2_L: f64 = -1.90465429995776804525e-09;

    // Split off the integer nearest to the exponent.
    let hz = high(z);
    let mut n = 0;
    if hz & 0x7fffffff > 0x3fe00000 {
        let k = ((hz & 0x7fffffff) >> 20) - 0x3ff;
        n = hz + (0x00100000 >> (k + 1));
        let k = ((n & 0x7fffffff) >> 20) - 0x3ff;
        p_h -= with_high(0.0, n & !(0x000fffff >> k));
        n = ((n & 0x000fffff) | 0x00100000) >> (20 - k);
        if hz < 0 {
            n = -n;
        }
    }
    let t = head(p_l + p_h);
    let u = t * LG2_H;
    let v = (p_l - (t - p_h)) * LN2 + t * LG2_L;
    let z = u + v;
    let t = z * z;
    let t1 = z - t * (P1 + t * (P2 + t * (P3 + t * (P4 + t * P5))));
    // fdlibm subtracts (w + z * w) from this, where w = v - (z - u). V8 doesn't.
    let r = (z * t1) / (t1 - 2.0);
    let z = 1.0 - (r - z);
    let hz = high(z) + (n << 20);
    if hz >> 20 <= 0 {
        scalbn(z, n)
    } else {
        with_high(z, hz)
    }
}

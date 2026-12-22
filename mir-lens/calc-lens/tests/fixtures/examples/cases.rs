//! Prints `name<TAB>arg...<TAB>=><TAB>result[<TAB>out-argument]`, floats as raw bits.
use fixtures::history::*;
use fixtures::*;
struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn f(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    fn v(&mut self, n: usize) -> Vec<f64> {
        (0..n).map(|_| self.f(-5.0, 5.0)).collect()
    }
}
fn f(x: f64) -> String {
    format!("d{:x}", x.to_bits())
}
fn s(x: f32) -> String {
    format!("s{:x}", x.to_bits())
}
fn l(x: &[f64]) -> String {
    format!("[{}]", x.iter().map(|x| f(*x)).collect::<Vec<_>>().join(","))
}
macro_rules! case { ($name:ident, [$($a:expr),*], $r:expr) => { println!("{}\t{}\t=>\t{}", stringify!($name), [$($a),*].join("\t"), $r) } }
fn main() {
    let mut r = Rng(0x9E3779B97F4A7C15);
    for n in 0..200 {
        let (a, b, c, d) = (r.f(-9.0, 9.0), r.f(-9.0, 9.0), r.f(0.1, 50.0), r.f(0.1, 3.0));
        let (xs, ys) = (r.v(2 + n % 23), r.v(2 + n % 23));
        case!(update, [f(a), f(b), f(d)], f(update(a, b, d)));
        case!(sqrt_newton, [f(c)], f(sqrt_newton(c)));
        case!(newton_capped, [f(c), format!("{}", n % 12)], f(newton_capped(c, n % 12)));
        case!(bisect, [f(c)], f(bisect(c)));
        case!(std_dev, [l(&xs)], f(std_dev(&xs)));
        case!(trimmed_mean, [l(&xs), format!("{}", n % 3)], f(trimmed_mean(&xs, (n % 3) as usize)));
        case!(must_have_a_root, [f(c)], f(must_have_a_root(c)));
        case!(average_step, [f(a), format!("{}", 1 + n % 9)], f(average_step(a, 1 + n as u32 % 9)));
        case!(dot, [l(&xs), l(&ys[..ys.len() - n % 2])], f(dot(&xs, &ys[..ys.len() - n % 2])));
        case!(horner, [l(&xs), f(d)], f(horner(&xs, d)));
        let x32: Vec<f32> = xs.iter().map(|x| *x as f32).collect();
        case!(
            sum_f32,
            [format!("[{}]", x32.iter().map(|x| s(*x)).collect::<Vec<_>>().join(","))],
            s(sum_f32(&x32))
        );
        let mut out = vec![0.0; xs.len()];
        let before = l(&out);
        cumsum(&xs, &mut out);
        case!(cumsum, [l(&xs), before], format!("()\t{}", l(&out)));
        case!(rescaled_sum, [f(a), f(b), f(c), f(d)], f(rescaled_sum(a, b, c, d)));
        let m = |r: &mut Rng| -> [[f64; 3]; 3] {
            std::array::from_fn(|_| std::array::from_fn(|_| r.f(-2.0, 2.0)))
        };
        let (p, q) = (m(&mut r), m(&mut r));
        let lm = |m: &[[f64; 3]; 3]| {
            format!("[{}]", m.iter().map(|x| l(x)).collect::<Vec<_>>().join(","))
        };
        case!(trace_of_product, [lm(&p), lm(&q)], f(trace_of_product(&p, &q)));
        case!(pair_energy, [l(&xs)], f(pair_energy(&xs)));
        let vals = r.v(20);
        let x = r.f(a - d, a + 21.0 * d);
        case!(linear1d, [f(a), f(d), l(&vals), f(x)], f(linear1d(a, d, &vals, x)));
        let (st, sp) = ([a, b], [d, d * 0.7]);
        let pt = [r.f(a - d, a + 5.0 * d), r.f(b - d, b + 5.0 * d)];
        case!(
            multilinear2d,
            [l(&st), l(&sp), l(&vals), l(&pt)],
            f(multilinear2d(st, sp, &vals, pt))
        );
        let t = if n % 3 == 0 {
            a * 1e7
        } else if n % 3 == 1 {
            a * 1e-7
        } else {
            a
        };
        case!(asinh_2019, [f(t)], f(asinh_2019(t)));
        case!(asinh_2020, [f(t)], f(asinh_2020(t)));
        case!(asinh_2022, [f(t)], f(asinh_2022(t)));
        case!(horner_table, [f(t)], f(horner_table(t)));
        let u = r.f(-3.0, 3.0);
        case!(upper_tail, [f(u)], f(upper_tail(u)));
        let u = if t < 1e-11 { f64::NAN } else { u };
        case!(side, [f(u)], f(side(u)));
        let t = 10f64.powf(r.f(-12.0, 1.0));
        case!(acosh_old, [f(1.0 + t)], f(acosh_old(1.0 + t)));
        case!(acosh_new, [f(1.0 + t)], f(acosh_new(1.0 + t)));
        case!(to_degrees_old, [s(t as f32)], s(to_degrees_old(t as f32)));
        case!(yeo_johnson_old, [f(t), f(d)], f(yeo_johnson_old(t, d)));
        case!(yeo_johnson_new, [f(t), f(d)], f(yeo_johnson_new(t, d)));
        case!(l1_loss_old, [f(t)], f(l1_loss_old(t)));
        case!(cauchy_loss_old, [f(t), f(d)], f(cauchy_loss_old(t, d)));
        case!(welsch_loss_new, [f(t), f(d)], f(welsch_loss_new(t, d)));
        case!(weibull_cdf_old, [f(t), f(c), f(d)], f(weibull_cdf_old(t, c, d)));
        case!(rayleigh_quantile_new, [f(t / 20.0), f(d)], f(rayleigh_quantile_new(t / 20.0, d)));
        case!(pmt_old, [f(t / 20.0), f(c), f(a)], f(pmt_old(t / 20.0, c, a)));
        case!(pmt_new, [f(t / 20.0), f(c), f(a)], f(pmt_new(t / 20.0, c, a)));
    }
}

//! Compare JVM-number formatting against a live JVM over the source bit corpus.
use even_protocol::numeric::format_java_double;
use std::{
    collections::HashSet,
    env,
    error::Error,
    io::{self, BufRead, BufReader, BufWriter, Write},
    process::{Command, Stdio},
    thread,
};

fn samples(n: usize) -> Vec<u64> {
    let mut values = vec![
        0,
        1 << 63,
        0x7ff0_0000_0000_0000,
        0xfff0_0000_0000_0000,
        0x7ff8_0000_0000_0000,
        1,
        (1 << 63) + 1,
        (1 << 52) - 1,
        1 << 52,
        0x7fef_ffff_ffff_ffff,
    ];
    for center in [1_f64, 1e-3, 1e7, 1e23] {
        let bits = center.to_bits();
        values.extend([bits - 1, bits, bits + 1]);
    }
    // The original seed list includes repeated thresholds before deduplication.
    values.extend([0.1, 2.675, 36.15, 1e-3, 1e7, 1e21, 1e22, 1e23].map(f64::to_bits));
    let mut seen: HashSet<_> = values.iter().copied().collect();
    let mut state = 0xd1b5_4a32_d192_ed03_u64;
    let random = std::iter::repeat_with(move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    });
    let exponents = [
        1u64, 2, 3, 511, 512, 513, 1021, 1022, 1023, 1024, 1025, 1074, 1075, 1076, 1534, 1535,
        1536, 2044, 2045, 2046,
    ];
    let fractions = [
        0,
        1,
        2,
        3,
        0x0007_ffff_ffff_ffff,
        0x0008_0000_0000_0000,
        0x0008_0000_0000_0001,
        0x000a_aaaa_aaaa_aaaa,
        0x0005_5555_5555_5555,
        0x000f_ffff_ffff_fffe,
        0x000f_ffff_ffff_ffff,
    ];
    let boundaries = exponents
        .into_iter()
        .flat_map(|exp| fractions.map(|mantissa| (exp << 52) | mantissa));
    let subnormal = (0..52).flat_map(|k| {
        let b = 1_u64 << k;
        [b - 1, b, b + 1]
    });
    for bits in (2..=64).chain(subnormal).chain(boundaries).chain(random) {
        if values.len() >= n {
            break;
        }
        if f64::from_bits(bits).is_finite() && seen.insert(bits) {
            values.push(bits);
        }
    }
    values.truncate(n);
    values
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let n = match args.as_slice() {
        [] => 2000,
        [flag, n] if flag == "--count" => n.parse()?,
        _ => return Err("usage: differential_jvm_double [--count N]".into()),
    };
    if !(1..=1_000_000).contains(&n) {
        return Err("count must be 1..=1000000".into());
    }
    let bits = samples(n);
    let mut oracle = Command::new("java")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/DoubleOracle.java"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = BufWriter::new(oracle.stdin.take().unwrap());
    let stdout = BufReader::new(oracle.stdout.take().unwrap());
    let mut differences = 0;
    // Read and write concurrently so neither end can fill its pipe.
    let comparison = thread::scope(|scope| -> io::Result<()> {
        let input = &bits;
        let sender = scope.spawn(move || -> io::Result<()> {
            for b in input {
                writeln!(stdin, "{b:016x}")?;
            }
            stdin.flush()
        });
        let mut lines = stdout.lines();
        for &b in &bits {
            let expected = lines
                .next()
                .ok_or_else(|| io::Error::other("incomplete JVM output"))??;
            let actual = format_java_double(f64::from_bits(b));
            if expected != actual {
                differences += 1;
                if differences <= 10 {
                    eprintln!("{b:016x}  JVM={expected}  Rust={actual}");
                }
            }
        }
        if lines.next().is_some() {
            return Err(io::Error::other("extra JVM output"));
        }
        sender.join().unwrap()
    });
    let status = oracle.wait()?;
    comparison?;
    if !status.success() {
        return Err(format!("JVM exited with {status}").into());
    }
    if differences != 0 {
        return Err(format!("{differences}/{n} formatter mismatches").into());
    }
    println!("{n} JVM and Rust renderings matched.");
    Ok(())
}

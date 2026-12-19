//! Inflate throughput: ours against miniz_oxide, on text-like and binary-like data.
use std::time::Instant;

fn main() {
    let mut text = Vec::new();
    for i in 0..400_000u32 {
        text.extend_from_slice(format!("{} {} Td ({}) Tj\n", i % 612, i % 792, i * 7).as_bytes());
    }
    let mut noise = Vec::with_capacity(8 << 20);
    let mut x = 1u32;
    for _ in 0..(8 << 20) {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        noise.push((x >> 24) as u8 & 0x3f);
    }
    for (name, data) in [("content-stream-like", &text), ("image-like", &noise)] {
        for level in [1u8, 6, 9] {
            let packed = miniz_oxide::deflate::compress_to_vec_zlib(data, level);
            let reps = 5;
            let t = Instant::now();
            for _ in 0..reps {
                let out = mainsheet_flate::zlib(&packed, usize::MAX);
                assert_eq!(out.data.len(), data.len());
            }
            let ours = t.elapsed().as_secs_f64() / f64::from(reps);
            let t = Instant::now();
            for _ in 0..reps {
                let out = miniz_oxide::inflate::decompress_to_vec_zlib(&packed).unwrap();
                assert_eq!(out.len(), data.len());
            }
            let theirs = t.elapsed().as_secs_f64() / f64::from(reps);
            let mb = data.len() as f64 / 1e6;
            println!(
                "{name:<20} level {level}: ours {:>6.0} MB/s, miniz_oxide {:>6.0} MB/s ({:.2}x)",
                mb / ours,
                mb / theirs,
                theirs / ours
            );
        }
    }
}

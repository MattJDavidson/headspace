pub fn bench(folder: &Path) {
    use std::hint::black_box;
    let mut dsp = Dsp::default();
    let mut pcm = [0.; 2048];
    for (name, eq) in [
        ("flat", [0.; 10]),
        ("ten", [3., -2., 1., 2., -3., 4., -1., -2., 3., 1.]),
    ] {
        let controls = Controls { eq, ..Default::default() };
        let input: [f32; 2048] = std::array::from_fn(|i| (i as f32 * 0.01).sin() * 0.3);
        let us = crate::measure(name, 1000, || {
            pcm.copy_from_slice(black_box(&input));
            dsp.process(black_box(controls), 44100, black_box(&mut pcm));
            black_box(&pcm);
        });
        println!("{name} {:.2} Msamples/s", pcm.len() as f64 / us);
        if name == "ten" {
            crate::dsp::bench_apple_eq(eq, &input);
        }
    }
    for ext in ["mp3", "flac", "m4a", "m4b", "wav", "aac"] {
        let file = folder.join(format!("track.{ext}"));
        crate::measure(&format!("{ext} decode"), 2, || {
            let (mut stream, rate) = Stream::open(&file).unwrap();
            let mut total = 0;
            loop {
                let n = stream.read(&mut pcm);
                assert!(n >= 0);
                if n == 0 {
                    break;
                }
                black_box(&pcm);
                total += n as u32;
            }
            assert!(total > 11 * rate);
        });
        let (mut stream, rate) = Stream::open(&file).unwrap();
        let mut i = 0;
        crate::measure(&format!("{ext} seek"), 30, || {
            i = (i + 7) % 11;
            assert!(stream.seek(((i as f64 + 0.3) * rate as f64) as i64));
            assert!(stream.read(&mut pcm) > 0);
        });
    }
}

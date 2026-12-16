pub fn bench(folder: &Path) {
    use std::hint::black_box;
    let e = Engine::new();
    let mut dsp = Dsp::new(44100, 2);
    let mut pcm = [0.0; 2048];
    for (name, gains) in [
        ("flat", [0.; 10]),
        ("ten", [3., -2., 1., 2., -3., 4., -1., -2., 3., 1.]),
    ] {
        e.set_eq(&gains);
        let input: [f32; 2048] = std::array::from_fn(|i| (i as f32 * 0.01).sin() * 0.3);
        let us = crate::measure(name, 1000, || {
            pcm.copy_from_slice(black_box(&input));
            dsp.process(&e.shared, black_box(&mut pcm));
            black_box(&pcm);
        });
        println!("{name} {:.2} Msamples/s", pcm.len() as f64 / us);
        if name == "ten" {
            crate::dsp::bench_apple_eq(gains, &input);
        }
    }
    for ext in ["mp3", "flac", "m4a", "m4b", "wav", "aac"] {
        let file = folder.join(format!("track.{ext}"));
        let mut samples = Default::default();
        let mut packet = |s: &mut Stream| {
            while let Ok(p) = s.format.next_packet() {
                if p.track_id() != s.track {
                    continue;
                }
                let Ok(_) = s.decode(&p, &mut samples) else { continue };
                black_box(&samples);
                return Some((p.ts(), samples.len() / 2));
            }
            None
        };
        crate::measure(&format!("{ext} decode"), 2, || {
            let mut stream = open_stream(&file).unwrap();
            let mut n = 0;
            while let Some((_, frames)) = packet(&mut stream) {
                n += frames;
            }
            assert!(n > 11 * 44100);
        });
        let mut s = open_stream(&file).unwrap();
        let mut i = 0;
        crate::measure(&format!("{ext} seek"), 30, || {
            i = (i + 7) % 11;
            let to = SeekTo::Time {
                time: Time::from(i as f64 + 0.3),
                track_id: Some(s.track),
            };
            let seek = s.format.seek(SeekMode::Accurate, to).unwrap();
            s.decoder.reset();
            loop {
                let (ts, n) = packet(&mut s).unwrap();
                if ts + n as u64 > seek.required_ts {
                    break;
                }
            }
        });
    }
}

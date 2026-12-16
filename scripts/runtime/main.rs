use std::{hint::black_box, sync::Arc, time::Instant};

fn measure(name: &str, n: usize, mut run: impl FnMut()) -> f64 {
    run();
    let mut times = [0.0; 7];
    for t in &mut times {
        let start = Instant::now();
        for _ in 0..n {
            run();
        }
        *t = start.elapsed().as_secs_f64() * 1e6 / n as f64;
    }
    times.sort_by(f64::total_cmp);
    println!("{name} {:.4} us", times[3]);
    times[3]
}

#[unsafe(no_mangle)]
extern "C" fn micro() {
    use dsp::{Analyzer, FFT_SIZE};
    use layout::Hit;
    use library::ScanMsg;
    let home = config::home().unwrap();
    let mut an = Analyzer::new();
    let mut samples = [0f32; FFT_SIZE];
    for (i, x) in samples.iter_mut().enumerate() {
        *x = 0.4 * (i as f32 * 0.04).sin() + 0.2 * (i as f32 * 0.15).cos();
    }
    measure("analyzer", 2000, || {
        an.update(black_box(&samples), 44100, 1. / 30.);
        black_box(&an);
    });
    let mask = skin::Skin::load().screen;
    let mut v = viz::Viz::new(mask);
    v.set_cover(Some(vec![173; mask.w * mask.h * 4]));
    let mut reference = Vec::new();
    for preset in [0, 1, 2, 3, 2, 1, 3, 4, 5] {
        for i in 0..60 {
            for j in 0..dsp::BINS {
                an.bins[j] = ((i * 7 + j * 13) % 101) as f32 / 100.;
                an.peaks[j] = (an.bins[j] + 0.1).min(1.);
            }
            an.bass = an.bins[0];
            an.treble = an.bins[10];
            an.wave.rotate_left(17);
            v.render(preset, &an, 1. / 30.);
            reference.extend_from_slice(v.rgba());
        }
    }
    // Collapse all 240 sparks onto the center, then let the saturated
    // echoes spread and fade. Repeated low-precision additions drift here.
    let mut tunnel = viz::Viz::new(mask);
    let mut burst = Analyzer::new();
    burst.treble = 1.;
    for i in 0..180 {
        burst.wave.fill(if i < 90 { -1. / 3. } else { 0. });
        tunnel.render(3, &burst, 1. / 30.);
        reference.extend_from_slice(tunnel.rgba());
    }
    std::fs::write(home.join("pixels"), reference).unwrap();
    for (preset, name) in viz::PRESETS.iter().enumerate() {
        let mut i = 0;
        measure(name, 500, || {
            i = (i + 1) % dsp::BINS;
            an.bins.rotate_left(1);
            an.peaks.rotate_left(1);
            an.bass = an.bins[i];
            an.treble = an.bins[(i + 3) % dsp::BINS];
            v.render(preset, black_box(&an), 1. / 30.);
            black_box(v.rgba());
        });
        if matches!(preset, 1 | 3) {
            measure(&format!("{name} moving"), 500, || {
                an.wave.rotate_left(17);
                i = (i + 1) % dsp::BINS;
                an.bass = an.bins[i];
                an.treble = an.bins[(i + 3) % dsp::BINS];
                v.render(preset, black_box(&an), 1. / 30.);
                black_box(v.rgba());
            });
        }
    }
    let mut s = player::State::new(config::Config {
        pl_open: true,
        eq_open: true,
        music_dir: None,
        volume: 0.,
        ..Default::default()
    });
    let root = home.join("Music");
    let scan = |cached| {
        let rx = library::spawn_scan(root.clone(), cached, Arc::new(|| {}));
        rx.into_iter().find(|msg| !matches!(msg, ScanMsg::Progress(_))).unwrap()
    };
    measure("cold scan", 1, || {
        let ScanMsg::Done(tracks) = scan(Arc::default()) else {
            panic!()
        };
        assert_eq!(tracks.len(), 1200);
        s.library = Arc::new(tracks);
    });
    measure("warm scan", 2, || {
        assert!(matches!(scan(s.library.clone()), ScanMsg::Unchanged))
    });
    measure("cache load", 20, || assert_eq!(library::load_cache(&root).len(), 1200));
    measure("cache save", 20, || library::save_cache(&root, &s.library));
    let mut tracks = s.library.to_vec();
    measure("sort", 50, || {
        for i in 0..tracks.len() {
            tracks.swap(i, (i * 37 + 41) % 1200);
        }
        library::sort(black_box(&mut tracks));
    });
    s.list.rebuild(&s.library, &[]);
    s.notice = None;
    unsafe extern "C" {
        fn present_screen();
        fn native(path: *const std::ffi::c_char);
    }
    measure("present", 500, || unsafe { present_screen() });
    let mut toggle = false;
    measure("hover", 150, || {
        toggle = !toggle;
        s.hover = Some(if toggle { Hit::Play } else { Hit::Next });
        view::draw(&mut s, true);
    });
    measure("scroll", 100, || {
        s.list.scroll = (s.list.scroll + 1) % 100;
        view::draw(&mut s, true);
    });
    measure("full", 100, || {
        // FORCE_FULL
        s.screen_dirty = true;
        view::draw(&mut s, true);
    });
    unsafe extern "C" {
        fn capture();
    }
    s.list.scroll = 0;
    s.queue = vec![0, 1];
    s.current = Some(1);
    for hit in [
        Hit::Next,
        Hit::EqButton,
        Hit::Row(0),
        Hit::ListHeader,
        Hit::EqReset,
        Hit::PlClose,
        Hit::Seek,
        Hit::VizNext,
    ] {
        s.hover = Some(hit);
        s.pressed = None;
        view::draw(&mut s, true);
        unsafe {
            capture();
        }
        s.pressed = Some(hit);
        view::draw(&mut s, true);
        unsafe {
            capture();
        }
    }
    s.cfg.eq[3] = 5.;
    s.cfg.balance = 32.;
    s.cfg.viz = 2;
    s.vis_open = true;
    s.seek_preview = Some(0.6);
    s.list.select(25);
    s.notice = Some(player::Notice {
        title: "Test".into(),
        detail: "Second line".into(),
        until: 10.,
    });
    view::draw(&mut s, true);
    unsafe {
        capture();
    }
    // Include non-grey screen pixels in the retained-layer comparison to
    // catch channel-order or stride errors in the IOSurface path.
    an.bins.fill(0.8);
    s.viz.render(0, &an, 1. / 30.);
    s.screen_dirty = true;
    s.cfg.eq_open = false;
    s.cfg.pl_open = false;
    view::draw(&mut s, true);
    unsafe {
        capture();
    }
    measure("hit", 100000, || {
        black_box(s.hit(black_box(370.), 40.));
    });
    measure("chapters", 100, || {
        black_box(chapters::read(&home.join("audio/track.m4b"), 12.));
    });
    audio::bench(&home.join("audio"));
    for ext in ["mp3", "flac", "m4a", "m4b", "wav", "aac"] {
        let p = std::ffi::CString::new(home.join(format!("audio/track.{ext}")).to_str().unwrap()).unwrap();
        println!("native {ext}");
        unsafe {
            native(p.as_ptr());
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn live_position(tap: bool) -> f64 {
    macos::PLAYER.with_borrow(|s| {
        if tap {
            let mut wave = [0.; dsp::FFT_SIZE];
            measure("tap", 5000, || {
                s.engine.heard_samples(&mut wave).unwrap();
                black_box(&wave);
            });
        }
        s.engine.position()
    })
}

static WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[unsafe(no_mangle)]
extern "C" fn waits() -> u64 {
    WAITS.load(std::sync::atomic::Ordering::Relaxed)
}

#[unsafe(no_mangle)]
extern "C" fn pause_playback() {
    macos::PLAYER.with_borrow_mut(|s| s.toggle_play());
}

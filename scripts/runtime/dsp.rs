// Benchmark the same coefficients, interleaved input and clipping with
// Accelerate. Keep its state private to this probe.
pub fn bench_apple_eq(gains: [f32; 10], input: &[f32; 2048]) {
    use std::{ffi::c_void, hint::black_box};
    #[link(name = "Accelerate", kind = "framework")]
    unsafe extern "C" {
        fn vDSP_biquadm_CreateSetup(coeffs: *const f64, sections: usize, channels: usize) -> *mut c_void;
        fn vDSP_biquadm(
            setup: *mut c_void,
            input: *const *const f32,
            stride_in: isize,
            output: *const *mut f32,
            stride_out: isize,
            frames: usize,
        );
        fn vDSP_biquadm_DestroySetup(setup: *mut c_void);
    }
    let mut bank = [[Biquad::default(); 2]; 10];
    let mut coeffs = Vec::new();
    for (i, section) in bank.iter_mut().enumerate() {
        for filter in section {
            filter.set_peaking(44100., EQ_FREQS[i], gains[i]);
            coeffs.extend([filter.b0, filter.b1, filter.b2, filter.a1, filter.a2].map(f64::from));
        }
    }
    let setup = unsafe { vDSP_biquadm_CreateSetup(coeffs.as_ptr(), 10, 2) };
    assert!(!setup.is_null());
    let run = |pcm: &mut [f32; 2048]| {
        pcm.copy_from_slice(black_box(input));
        let p = pcm.as_mut_ptr();
        let channels = [p, p.wrapping_add(1)];
        unsafe {
            vDSP_biquadm(setup, channels.as_ptr().cast(), 2, channels.as_ptr(), 2, 1024);
        }
        pcm.iter_mut().for_each(|x| *x = x.clamp(-1., 1.));
    };
    let mut pcm = [0.; 2048];
    let mut worst = 0f32;
    for _ in 0..32 {
        run(&mut pcm);
        for (i, (&sample, &actual)) in input.iter().zip(&pcm).enumerate() {
            let mut reference = sample;
            for section in &mut bank {
                reference = section[i % 2].process(reference);
            }
            assert!(actual.is_finite());
            worst = worst.max((actual - reference.clamp(-1., 1.)).abs());
        }
    }
    println!("vDSP peak error {worst:.8}");
    crate::measure("vDSP ten", 1000, || {
        run(&mut pcm);
        black_box(&pcm);
    });
    unsafe {
        vDSP_biquadm_DestroySetup(setup);
    }
}

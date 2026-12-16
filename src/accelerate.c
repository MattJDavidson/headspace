// Accelerate's packed real FFT stores the Nyquist value in imagp[0] and
// scales forward results by two. The visualizer excludes Nyquist.
#include <Accelerate/Accelerate.h>
#include <dispatch/dispatch.h>

static FFTSetup setup;

static void prepare(void *context __attribute__((unused))) {
    setup = vDSP_create_fftsetup(10, kFFTRadix2);
}

void hs_spectrum(const float samples[1024], const float window[1024],
                 const uint16_t bands[64][2], float scale, float levels[64]) {
    static dispatch_once_t once;
    dispatch_once_f(&once, NULL, prepare);
    float input[1024], re[512], im[512], power[512], peaks[64];
    DSPSplitComplex z = {re, im};
    vDSP_vmul(samples, 1, window, 1, input, 1, 1024);
    vDSP_ctoz((const DSPComplex *)input, 2, &z, 1, 512);
    vDSP_fft_zrip(setup, &z, 1, 10, FFT_FORWARD);
    im[0] = 0;
    vDSP_zvmags(&z, 1, power, 1, 512);
    for (int b = 0; b < 64; ++b) {
        float peak = 0;
        for (int k = bands[b][0]; k < bands[b][1]; ++k)
            peak = fmaxf(peak, power[k]);
        peaks[b] = fmaxf(sqrtf(peak) * scale, 1e-9f);
    }
    vvlog10f(levels, peaks, &(int){64});
}

#ifdef __arm64__
#include <arm_neon.h>

// Convert eight interleaved float pixels with the same saturating,
// truncating conversion as Rust's "as u8". Mask the corners in Rust.
static inline uint8x8_t bytes(float32x4_t a, float32x4_t b) {
    uint16x4_t lo = vqmovn_u32(vcvtq_u32_f32(vmulq_n_f32(a, 255)));
    uint16x4_t hi = vqmovn_u32(vcvtq_u32_f32(vmulq_n_f32(b, 255)));
    return vqmovn_u16(vcombine_u16(lo, hi));
}

void hs_pack(const float *src, uint8_t *dst, size_t groups) {
    for (; groups; --groups, src += 24, dst += 32) {
        float32x4x3_t a = vld3q_f32(src), b = vld3q_f32(src + 12);
        uint8x8x4_t pixels = {{bytes(a.val[0], b.val[0]), bytes(a.val[1], b.val[1]),
                               bytes(a.val[2], b.val[2]), vdup_n_u8(255)}};
        vst4_u8(dst, pixels);
    }
}
#endif

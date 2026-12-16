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

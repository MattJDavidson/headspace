// Feedback pixels store linear RGB / 8 plus a spare lane in 64 bits.
// Leave headroom for all 720 additive sparks and their decaying echoes.
// The shift on conversion restores byte units, saturating only the display.
#include <math.h>
#include <stdint.h>

typedef _Float16 Trail __attribute__((ext_vector_type(4)));
typedef uint8_t RGBA __attribute__((ext_vector_type(4), aligned(1)));

#ifdef __arm64__
#include <arm_neon.h>
#endif
static inline RGBA rgba(Trail p) {
#ifdef __arm64__
    uint16x4_t rgb = vcvt_n_u16_f16(p, 3);
    uint8x8_t value = vqmovn_u16(vcombine_u16(rgb, rgb));
    return __builtin_bit_cast(RGBA, vget_lane_u32(vreinterpret_u32_u8(value), 0) | 0xff000000);
#else
    p *= (Trail)8;
    return (RGBA){fminf(p[0], 255), fminf(p[1], 255), fminf(p[2], 255), 255};
#endif
}

void hs_column(Trail *dst, const Trail *src, uint8_t *out, const uint8_t *color) {
    *dst = (Trail){color[0], color[1], color[2], 0} * (Trail)0.125;
    *(RGBA *)out = rgba(*src);
}

#ifdef __arm64__
// a - a*loss gives a finer half-precision multiplier than rounding 0.9
// or 0.72 directly. Pack while the decayed values are still in registers.
static inline uint8x16_t fade(float16x8_t a, float16x8_t b, float16_t loss, Trail *dst) {
    a = vfmaq_n_f16(a, a, loss);
    b = vfmaq_n_f16(b, b, loss);
    vst1q_f16((float16_t *)dst, a);
    vst1q_f16((float16_t *)(dst + 2), b);
    uint8x8_t lo = vqmovn_u16(vcvtq_n_u16_f16(a, 3));
    uint8x8_t hi = vqmovn_u16(vcvtq_n_u16_f16(b, 3));
    return vorrq_u8(vcombine_u8(lo, hi), vreinterpretq_u8_u32(vdupq_n_u32(0xff000000)));
}
#endif

void hs_scope(Trail *pixels, RGBA *out, int w, int h, const uint16_t (*lines)[2], uint8_t *life,
              uint8_t duration) {
    int i = 0;
#ifdef __arm64__
    for (; i + 8 <= w * h; i += 8) {
        // A dormant group is already black in the output. Only a stroke
        // can make it visible again. Rust resets all timers on entry.
        if (!life[i / 8])
            continue;
        --life[i / 8];
        const float16_t *p = (const float16_t *)(pixels + i);
        float16x8_t a = vld1q_f16(p), b = vld1q_f16(p + 8), c = vld1q_f16(p + 16), d = vld1q_f16(p + 24);
        vst1q_u8((uint8_t *)(out + i), fade(a, b, -0.28, pixels + i));
        vst1q_u8((uint8_t *)(out + i + 4), fade(c, d, -0.28, pixels + i + 4));
    }
#endif
    for (; i < w * h; ++i) {
        pixels[i] *= (Trail)0.72;
        out[i] = rgba(pixels[i]);
    }
    const Trail ink = (Trail){174, 255, 43, 0} * (Trail)0.125, glow = ink * (Trail)0.3;
    for (int x = 0; x < w; x++) {
        int a = lines[x][0], b = lines[x][1];
        for (int y = a; y <= b + 1 && y < h; y++) {
            int p = y * w + x;
            life[p / 8] = duration;
            pixels[p] += y == a ? ink : y == b + 1 ? glow : ink + glow;
            out[p] = rgba(pixels[p]);
        }
    }
}

void hs_tunnel(const Trail *src, Trail *dst, RGBA *out, int w, int h, float sn, float cs, float zoom) {
    float cx = w * 0.5f, cy = h * 0.5f;
#ifdef __arm64__
    // Compute the x terms once per column. Keep the original f32 order
    // for nearest-neighbour sampling. Even a one-ulp change near an integer
    // can copy a different pixel into every subsequent frame.
    float32x4_t xx[w / 4], xy[w / 4];
    for (int i = 0; i < w / 4; ++i) {
        float32x4_t dx = (float32x4_t){0, 1, 2, 3} + (float)(i * 4) - cx;
        xx[i] = dx * cs;
        xy[i] = dx * sn;
    }
#endif
    for (int y = 0; y < h; ++y) {
        float dy = y - cy;
        int x = 0;
#ifdef __arm64__
        for (; x + 4 <= w; x += 4) {
            float32x4_t u = cx + (xx[x / 4] - dy * sn) * zoom;
            float32x4_t v = cy + (xy[x / 4] + dy * cs) * zoom;
            uint32x4_t sx = vcvtq_u32_f32(u);
            uint32x4_t sy = vcvtq_u32_f32(v);
            uint32x4_t idx = vminq_u32(vmlaq_n_u32(sx, sy, w), vdupq_n_u32(w * h - 1));
            float16x8_t a = vcombine_f16(src[idx[0]], src[idx[1]]);
            float16x8_t b = vcombine_f16(src[idx[2]], src[idx[3]]);
            vst1q_u8((uint8_t *)(out + x), fade(a, b, -0.1, dst + x));
        }
#endif
        for (; x < w; ++x) {
            float dx = x - cx;
            int sx = cx + (dx * cs - dy * sn) * zoom, sy = cy + (dx * sn + dy * cs) * zoom;
            Trail c = sx >= 0 && sy >= 0 && sx < w && sy < h ? src[sy * w + sx] : (Trail)0;
            dst[x] = c * (Trail)0.9;
            out[x] = rgba(dst[x]);
        }
        out += w;
        dst += w;
    }
}

void hs_sparks(Trail *pixels, RGBA *out, const uint32_t *indices, int n, const float *rgb) {
    // Multiple sparks can land on the same pixel. Combine them in float
    // before rounding the additive result to the trail representation.
    // The screen size is checked in Viz::new. Each of the 240 sparks
    // covers three distinct pixels, so a per-pixel count fits in one byte.
    uint8_t count[216 * 159] = {0};
    for (int i = 0; i < n; ++i)
        ++count[indices[i]];
    typedef float Light __attribute__((ext_vector_type(4)));
    Light ink = (Light){rgb[0], rgb[1], rgb[2], 0} * 0.125f;
    for (int i = 0; i < n; ++i) {
        uint32_t p = indices[i];
        if (!count[p]) continue;
        Light sum = __builtin_convertvector(pixels[p], Light) + ink * (float)count[p];
        pixels[p] = __builtin_convertvector(sum, Trail);
        count[p] = 0;
        out[p] = rgba(pixels[p]);
    }
}

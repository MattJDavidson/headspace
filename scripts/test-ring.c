// Exercise the real callback without starting a device. A short ring forces
// both copies and history reads to straddle the end during the test.
#include "../src/audio.c"
#include <assert.h>

int main(void) {
    enum { capacity = 13, history = 4 };
    Output *out = calloc(1, sizeof(Output) + 2 * capacity * sizeof(float));
    assert(out);
    out->capacity = capacity;
    out->history = history;
    hs_volume(out, 0.25f);

    float input[24], output[24], mono[6];
    AudioBufferList data = {1, {{2, sizeof(output), output}}};
    uint64_t written = 0, heard = 0;
    for (unsigned step = 0; step < 80; ++step) {
        for (unsigned i = 0; i < 12; ++i) {
            input[2 * i] = written + i;
            input[2 * i + 1] = written + i + 1;
        }
        unsigned room = capacity - history - (written - heard);
        assert(hs_push(out, input, 12) == room);
        written += room;
        // Filling the ring must preserve the entire previous FFT window.
        hs_samples(out, mono, 6);
        for (unsigned i = 0; i < 6; ++i) {
            unsigned back = 6 - i;
            float expected = back <= heard && back <= history ? (heard - back) + 0.5f : 0;
            assert(mono[i] == expected);
        }
        unsigned request = 1 + step % 12;
        unsigned count = request < written - heard ? request : written - heard;
        assert(render(out, NULL, NULL, 0, request, &data) == noErr);
        for (unsigned i = 0; i < 2 * request; ++i) {
            float expected = i / 2 < count ? (heard + i / 2 + i % 2) * 0.25f : 0;
            assert(output[i] == expected);
        }
        heard += count;
        assert(hs_heard(out) == heard);
    }
    // Resetting the cursors after a seek hides stale PCM immediately.
    out->written = out->read = 0;
    hs_samples(out, mono, 6);
    for (unsigned i = 0; i < 6; ++i)
        assert(mono[i] == 0);
    free(out);
}

// The box filter on an NVIDIA GPU, for NVENC on Linux (shim/nvenc.c): the
// same one the CPU runs (src/encode/shrink.rs). Picture pixel (x, y) of a
// dst_w by dst_h picture is the average of source pixels x * src_w / dst_w
// up to (x + 1) * src_w / dst_w across (integer division), and the same
// down. Both pictures are packed BGRX.
//
// The driver compiles the PTX it is turned into when the encoder opens, so
// no CUDA toolkit is needed to build or run the host. scale.ptx is that
// PTX, checked in; scripts/build-scale-ptx.sh makes it again from this
// file with clang, which needs no CUDA toolkit either.

#define GLOBAL extern "C" __attribute__((global))

static __attribute__((device)) unsigned thread_x(void) {
    return __nvvm_read_ptx_sreg_ctaid_x() * __nvvm_read_ptx_sreg_ntid_x() +
           __nvvm_read_ptx_sreg_tid_x();
}

static __attribute__((device)) unsigned thread_y(void) {
    return __nvvm_read_ptx_sreg_ctaid_y() * __nvvm_read_ptx_sreg_ntid_y() +
           __nvvm_read_ptx_sreg_tid_y();
}

// Draws the picture's pixels x0..x0+w, y0..y0+h: one thread a pixel.
GLOBAL void pace_scale(const unsigned char *src, unsigned long long src_pitch, unsigned src_w,
                        unsigned src_h, unsigned char *dst, unsigned long long dst_pitch,
                        unsigned dst_w, unsigned dst_h, unsigned x0, unsigned y0, unsigned w,
                        unsigned h) {
    unsigned dx = thread_x(), dy = thread_y();
    if (dx >= w || dy >= h) return;
    unsigned x = x0 + dx, y = y0 + dy;
    unsigned a = (unsigned)((unsigned long long)x * src_w / dst_w);
    unsigned b = (unsigned)((unsigned long long)(x + 1) * src_w / dst_w);
    unsigned c = (unsigned)((unsigned long long)y * src_h / dst_h);
    unsigned d = (unsigned)((unsigned long long)(y + 1) * src_h / dst_h);
    if (b <= a) b = a + 1;
    if (d <= c) d = c + 1;
    unsigned s0 = 0, s1 = 0, s2 = 0;
    for (unsigned row = c; row < d; row++) {
        const unsigned *line = (const unsigned *)(src + row * src_pitch);
        for (unsigned col = a; col < b; col++) {
            unsigned p = line[col];
            s0 += p & 0xff;
            s1 += (p >> 8) & 0xff;
            s2 += (p >> 16) & 0xff;
        }
    }
    unsigned n = (b - a) * (d - c);
    unsigned half = n / 2;
    unsigned out = ((s0 + half) / n) | ((s1 + half) / n) << 8 | ((s2 + half) / n) << 16 |
                   0xffu << 24;
    ((unsigned *)(dst + y * dst_pitch))[x] = out;
}

# VA-API Headers

The files in `va/` are copied unchanged from
[intel/libva](https://github.com/intel/libva), tag `2.22.0`, directory
`va/` (`va_drm.h` from `va/drm/`). They are MIT-licensed; the notice is
at the top of each file and in `COPYING`, copied from the same tag.

`va/va_version.h` is the one file that is not a copy: libva's build
generates it from `va/va_version.h.in`. It is that template with the
values the build puts in for this tag (VA-API 1.22.0).

Only what `va.h` includes is here, and `va_drmcommon.h`: the encoder
(`shim/vaapi.c`) uses `va.h` and `va_drm.h`, `va.h` pulls in the rest,
and `va_drmcommon.h` describes a DMA-BUF the encoder takes in place
(`VADRMPRIMESurfaceDescriptor`).

Only the headers are here. The libraries (`libva.so.2`, `libva-drm.so.2`)
and the GPU's own driver are the system's, opened at run time and never
linked: a machine without them builds and runs the host, and its VA-API
encoder says they are missing. The host uses nothing newer than VA-API
1.13 (libva 2.13), which is where a driver began to say which block sizes
and tools its HEVC hardware uses.

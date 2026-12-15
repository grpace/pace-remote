# AMD AMF Headers

The files in `core/` and `components/` are copied unchanged from
[GPUOpen-LibrariesAndSDKs/AMF](https://github.com/GPUOpen-LibrariesAndSDKs/AMF),
tag `v1.5.3`, directory `amf/public/include`. They are MIT-licensed; the
notice is at the top of each file and in `LICENSE.txt`, copied from the
same tag. That file also carries AMD's notice that it grants no license
to codec standards: an AMD GPU's encoder is licensed with the GPU.

`core/` is whole; of `components/` only what the H.264, HEVC and AV1
encoders need is here (`Component.h`, `ComponentCaps.h`, `VideoEncoderVCE.h`,
`VideoEncoderHEVC.h`, `VideoEncoderAV1.h`, `ColorSpace.h`, `PreAnalysis.h`). The shim
(`shim/amf.c`) uses the headers' C interface.

Only the headers are here. AMF's runtime (`amfrt64.dll`) comes with AMD's
graphics driver on Windows and is opened at run time from System32, never
linked. The shim asks the runtime for no newer an interface than it has,
so a driver older than these headers still serves it.

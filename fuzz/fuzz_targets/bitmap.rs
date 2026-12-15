//! A clipboard image from a peer as a Windows host or viewer puts it on
//! its clipboard (`pace_protocol::bitmap`): a PNG turned into a bitmap
//! (`CF_DIB`), and a bitmap another program copied turned into a PNG.
//! Built on every system for this target alone; the programs build it on
//! Windows.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::bitmap::{dib_refusal, dib_to_png, png_to_dib};

fuzz_target!(|data: &[u8]| {
    if let Some(dib) = png_to_dib(data) {
        // What it made reads back as the same picture's size.
        let png = dib_to_png(&dib).expect("a bitmap it made reads back");
        assert_eq!(
            pace_protocol::share::png_size(&png),
            pace_protocol::share::png_size(data)
        );
    }
    let _ = (dib_to_png(data), dib_refusal(data));
});

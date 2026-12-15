//! A shell's output, which whoever runs on the computer chooses: read by
//! the terminal parser both terminals use (`vte`, from `third_party/vte`),
//! by the host's copy of a kept shell's screen (`vt100`), and by the app's
//! and phone's terminal (`alacritty_terminal`). No command the bytes start
//! may be kept longer than `pace_ssh::osc::OSC_MAX`, and none of the three
//! may panic or grow without bound.
#![no_main]

use alacritty_terminal::{
    event::VoidListener,
    grid::Dimensions,
    term::{Config, Osc52, Term},
    vte::ansi,
};
use libfuzzer_sys::fuzz_target;

struct Longest(usize);

impl vte::Perform for Longest {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let len = params.iter().map(|p| p.len()).sum::<usize>() + params.len().saturating_sub(1);
        self.0 = self.0.max(len);
    }
}

struct Size(usize, usize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.0
    }
    fn screen_lines(&self) -> usize {
        self.0
    }
    fn columns(&self) -> usize {
        self.1
    }
}

fuzz_target!(|data: &[u8]| {
    // The first byte cuts the output where a read would.
    let Some((&cut, output)) = data.split_first() else {
        return;
    };
    let cut = usize::from(cut).max(1);

    let mut parser = vte::Parser::new();
    let mut longest = Longest(0);
    for piece in output.chunks(cut) {
        parser.advance(&mut longest, piece);
    }
    assert!(
        longest.0 <= pace_ssh::osc::OSC_MAX,
        "a command of {} bytes was kept",
        longest.0
    );

    let n = |v: u16| std::num::NonZero::new(v).expect("not zero");
    let mut screen = vt100::Parser::new(n(24), n(80), 100);
    for piece in output.chunks(cut) {
        screen.process(piece);
    }
    let _ = screen.screen().contents();

    let config = Config {
        scrolling_history: 100,
        osc52: Osc52::Disabled,
        ..Config::default()
    };
    let mut term = Term::new(config, &Size(24, 80), VoidListener);
    let mut processor: ansi::Processor = ansi::Processor::new();
    for piece in output.chunks(cut) {
        processor.advance(&mut term, piece);
    }
    let _ = term.grid().total_lines();
});

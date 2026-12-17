//! The one part of a terminal's input whose length its sender chooses:
//! an operating system command (a title, a hyperlink, a color).
//!
//! A terminal parser keeps such a command in memory until it ends. Both
//! terminals in this crate read with the same parser, `vte`: the one that
//! draws a shell for a person (the app's and the phone's, through
//! `alacritty_terminal`) and the one a host keeps a kept shell's screen
//! with, so a device that attaches later can be shown it (through
//! `vt100`). As published, that parser gives the command no limit, so a
//! file that starts one and never ends it would fill the memory of
//! whichever read it: the device's, or the host's, which would be stopped
//! with every session and kept shell it held.
//!
//! The limit is in the parser itself, where it keeps the bytes: this
//! repository builds `vte` from a copy with that one change
//! (`third_party/vte`). A filter in front of the parser would be a
//! second state machine that has to agree with the parser's about when a
//! command starts, and one tried did not: after an escape the parser
//! stays in its escape state through a zero byte and a hundred and sixty
//! other bytes, the filter goes back to plain text, and `ESC`, a zero
//! byte and `]` begin a command the filter never sees. Two machines that
//! must agree on every byte drift; one cannot.
//!
//! What is here is the number, for the documents and the tests, and the
//! test that holds the parser to it from every state it has.

/// The longest operating system command a terminal keeps, in bytes; the
/// rest of a longer one is dropped by the parser, and the command ends
/// where it ended.
pub const OSC_MAX: usize = 4096;

#[cfg(test)]
mod tests {
    use super::OSC_MAX;

    /// The longest command the parser handed over whole, and how many.
    #[derive(Default)]
    struct Handed {
        longest: usize,
        commands: usize,
    }

    impl vte::Perform for Handed {
        fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
            self.commands += 1;
            self.longest = self.longest.max(params.iter().map(|p| p.len()).sum());
        }
    }

    /// The limit this crate documents is the one the parser was built
    /// with. Published `vte` has no such constant: if the build ever stops
    /// using the copy in `third_party/vte`, this does not compile.
    #[test]
    fn the_limit_is_the_parsers_own() {
        assert_eq!(vte::MAX_OSC_RAW_STD, OSC_MAX);
    }

    /// No road into a command gets around the limit: from every state the
    /// parser has, after every byte there is, a `]` and then twice the
    /// limit never leaves the parser holding more than the limit.
    ///
    /// The states are reached by the shortest bytes that reach them, and
    /// a parser that is in the middle of a character. Whether a given
    /// byte then leads into a command is the parser's business, and this
    /// test does not say: it only counts what the parser kept. The road
    /// the filter missed is one of these (`ESC`, a zero byte, `]`), and is
    /// named, since it must be a command, cut at the limit.
    #[test]
    fn no_state_and_no_byte_leads_around_the_limit() {
        let states: [(&str, &[u8]); 17] = [
            ("ground", b""),
            ("ground, inside a character", b"\xe2"),
            ("ground, further inside one", b"\xf0\x9f\x98"),
            ("escape", b"\x1b"),
            ("escape intermediate", b"\x1b "),
            ("control sequence entry", b"\x1b["),
            ("control sequence parameter", b"\x1b[1"),
            ("control sequence intermediate", b"\x1b[ "),
            ("control sequence ignored", b"\x1b[ 0"),
            ("device control entry", b"\x1bP"),
            ("device control parameter", b"\x1bP1"),
            ("device control intermediate", b"\x1bP "),
            ("device control passed through", b"\x1bPq"),
            ("device control ignored", b"\x1bP 0"),
            ("operating system command", b"\x1b]"),
            ("operating system command, full", b"\x1b]FULL"),
            ("string to ignore", b"\x1bX"),
        ];
        let long = vec![b'x'; OSC_MAX * 2];
        let filled = vec![b'y'; OSC_MAX * 2];
        let (mut commands, mut at_the_limit) = (0, 0);
        for (name, lead) in states {
            for byte in 0..=255u8 {
                // Straight on with `]`, and after one more escape, which
                // is the ordinary way in.
                for way in [&b"]"[..], &b"\x1b]"[..]] {
                    let mut parser = vte::Parser::new();
                    let mut handed = Handed::default();
                    if lead.ends_with(b"FULL") {
                        parser.advance(&mut handed, &lead[..lead.len() - 4]);
                        parser.advance(&mut handed, &filled);
                    } else {
                        parser.advance(&mut handed, lead);
                    }
                    parser.advance(&mut handed, &[byte]);
                    parser.advance(&mut handed, way);
                    parser.advance(&mut handed, &long);
                    parser.advance(&mut handed, b"\x07");
                    assert!(
                        handed.longest <= OSC_MAX,
                        "{name}, then byte {byte:#04x}: the parser kept {} bytes",
                        handed.longest
                    );
                    commands += handed.commands;
                    at_the_limit += usize::from(handed.longest == OSC_MAX);
                }
            }
        }
        // Not vacuous: thousands of those were commands, cut at the limit.
        assert!(
            commands > 4096 && at_the_limit > 4096,
            "{commands} {at_the_limit}"
        );

        // The road around a filter standing in front of the parser.
        let mut parser = vte::Parser::new();
        let mut handed = Handed::default();
        parser.advance(&mut handed, b"\x1b\x00]");
        parser.advance(&mut handed, &long);
        parser.advance(&mut handed, b"\x07");
        assert_eq!((handed.commands, handed.longest), (1, OSC_MAX));
    }
}

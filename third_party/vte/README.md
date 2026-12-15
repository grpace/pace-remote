# vte, With a Limit on an Operating System Command

`src/`, `LICENSE-APACHE` and `LICENSE-MIT` are copied from
[alacritty/vte](https://github.com/alacritty/vte), version 0.15.0 as
published on crates.io, licensed Apache-2.0 or MIT. `Cargo.toml` is
written by hand from the crate's own: the same features and
dependencies, without its example. The workspace builds every use of
`vte` from this copy (`[patch.crates-io]` in the root `Cargo.toml`).

## The One Change

`vte` is the terminal parser under both terminals in Pace Remote: the
host's copy of a kept shell's screen (through `vt100`) and the terminal
in the desktop app and on the phone (through `alacritty_terminal`).

It keeps an Operating System Command (a title, a link, a color) in
memory until the command ends. Built without `std`, the buffer is a
fixed array and the rest of a long command is dropped. Built with `std`,
which `alacritty_terminal` asks for, the buffer is a `Vec` with no
limit: a file that starts a command and never ends it grows the program
that reads it for as long as bytes arrive. For a host that is every
kept shell's output; `cat` of such a file stopped the host and every
session it held.

`src/lib.rs` has two additions, both marked `Pace Remote:`. A constant,
`MAX_OSC_RAW_STD` (4096), and in `action_osc_put` the same check the
array already had: past the limit, a byte is dropped. Nothing else
differs from the published source:

```sh
diff -r ~/.cargo/registry/src/*/vte-0.15.0/src third_party/vte/src
```

## Why a Copy and Not a Filter

There was a filter in front of the parser first. It had to know when the
parser was inside a command, so it was a second state machine that had
to agree with the parser's on every byte, and it did not: after an
escape the parser stays in its escape state through a zero byte, the
filter did not, and `ESC`, a zero byte, `]` began a command the filter
never saw. The parser's state is private, so nothing outside it can ask
where it is. The limit belongs where the bytes are kept.

## Updating

When `vt100` or `alacritty_terminal` moves to another `vte`, cargo says
the patch was not used and builds the published crate, without the
limit. The tests in `crates/pace-ssh/src/osc.rs` then fail to compile
(one names `MAX_OSC_RAW_STD`), and the others there and in `hold/mirror.rs`
and `terminal.rs` fail if the limit is ever missing. To move: copy the new
version's `src/` and licenses here, make the two additions again, set
the version in `Cargo.toml`, and run `cargo test -p pace-ssh --features
session`. If upstream gains a limit of its own, delete this directory
and the patch.

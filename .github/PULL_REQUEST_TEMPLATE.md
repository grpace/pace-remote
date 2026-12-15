**What changed, and why**

<!-- One or two sentences. Link the issue or the docs/backlog.md row. -->

**What I ran**

<!-- The real programs, once, end to end: the commands or the steps in the app, on which platform, on real hardware or stand-ins (scripts/standin.sh), and what you saw. For the stream path, scripts/measure.sh before and after. -->

**Screenshot**

<!-- For anything visible: before and after, in light and dark where it differs. Use example names, not your real tailnet's. -->

**Not checked**

<!-- What you did not run, on which platforms, and the line you added to docs/verification.md for it. "Nothing" is a fine answer. -->

- [ ] `scripts/ci.sh --quick` passes
- [ ] Built for every platform the change applies to (Linux, Windows, macOS, iPhone and iPad, Android), falling back safely where it could not be run
- [ ] Tests only where a mistake would be invisible and costly: the wire format, loss recovery, security decisions
- [ ] Docs and README changed in this pull request, if anything a person sees or runs changed
- [ ] No GPL or AGPL code copied or linked; new dependencies permissively licensed

# The Windows Display Driver

## For Humans

When you open a computer from a tablet, the picture looks best if the
computer has a screen of exactly the tablet's shape. Windows makes a
screen only through a display driver, a small piece of software that tells
Windows a monitor is plugged in. This folder holds Pace Remote's: it adds
a pretend monitor of the size asked for, and takes it away when the
session ends, or when Pace Remote stops for any reason.

Installing a driver is a matter of trust, so this one does little. It runs
outside the core of Windows, it sends no pictures anywhere, and nothing on
the network can reach it. It is optional and is installed only when you
turn it on; without it, Pace Remote shows the PC's real monitors as usual.
Microsoft has not signed it yet, so it is signed on your own computer when
you install it. The rest of this page is for people who build it or want
to check what it does.

---

The driver is a small [indirect display driver](https://learn.microsoft.com/windows-hardware/drivers/display/indirect-display-driver-model-overview)
(IddCx, user mode, UMDF 2) that adds a monitor of a given size and refresh for
as long as the program that asked keeps its handle open. It sends no pictures
anywhere: Windows composes the monitor's desktop, and the host captures it the
way it captures any monitor.

It is installed only when a person turns it on. See
[docs/windows.md](../../../docs/windows.md#add-screens-on-this-computer) for what
that looks like, and
[docs/security.md](../../../docs/security.md#the-display-driver-on-windows) for
what it means to trust it.

| File | What |
|---|---|
| `pace-display.cpp` | The driver, written for Pace Remote against the public IddCx and WDF headers |
| `pace-display.inf` | How Windows installs it |

Both are this project's own work, under its Apache 2.0 license. Microsoft's
IddCx sample is under the Microsoft Public License, which this project does not
take in, so nothing here is copied from it.

## Build

From Linux, with no Windows machine:

```sh
scripts/build-windows-driver.sh   # writes target/windows-driver/
```

It uses `clang-cl` and `lld-link`, the Windows SDK and C runtime that
`cargo-xwin` downloads, `msiextract` (msitools), and the headers and libraries
of Microsoft's Windows Driver Kit. The script downloads the three parts of the
kit it needs from the released WDK installer's own folder on Microsoft's
download site, checks each file against a fixed hash, and unpacks them into
your cache folder; none of the kit is in this repository. Two builds of the
same source give the same file, byte for byte. `scripts/package.sh windows`
runs this and puts the driver in the installer, and `--no-driver` leaves it
out.

The catalog (`pace-display.cat`) is not built here. It is made and signed on
the computer that installs the driver, by
`crates/pace-host/src/windows/display_driver.rs`.

## The Kit and Its Terms

**Version:** the Windows Driver Kit 10.0.26100.6584 (Windows 11, version
25H2), from the installer Microsoft's
[WDK download page](https://learn.microsoft.com/windows-hardware/drivers/other-wdk-downloads)
links for that version (`wdksetup.exe`). Of its packages the build uses three:
Windows Driver Kit Headers and Libs, Windows Driver Kit Headers and Libs
OnecoreUAP, and Windows Driver Framework Headers and Libs OnecoreUAP. Their
headers and libraries are byte for byte those of the NuGet package of the same
version, and the driver built from either is the same file.

**Not the NuGet packages.** Every version of `Microsoft.Windows.WDK.x64` on
NuGet, 10.0.26100.1 through 10.0.28000.2526, carries Microsoft's *pre-release*
license terms, which allow designing, developing and testing only, and not use
"in a live operating environment". The installer carries Microsoft's released
terms, "MICROSOFT SOFTWARE LICENSE TERMS, MICROSOFT WINDOWS DRIVER KIT (WDK)
FOR WINDOWS 11". Their use right:

> b. WDK. Subject to the terms of this agreement, one user may install and use
> any number of copies of the software on your devices to design, develop and
> test your programs (e.g., software, drivers, tools, etc.) for use with
> Windows operating systems.

and their distribution clause:

> 3\. ADDITIONAL LICENSE RIGHTS.
> a. Distributable Code. The software contains code that you are permitted to
> distribute in programs you develop if you comply with the terms below [...]
> i. Right to Use and Distribute. The code and text files listed below are
> Distributable Code.
> 1\. WDK
> a. REDIST.TXT Files. You may copy and distribute the object code form of code
> listed in REDIST.TXT files plus any of the files listed on the REDIST list
> located at http://go.microsoft.com/fwlink/?LinkId=294840.
> [...]
> ii. Distribution Requirements. For any Distributable Code you distribute, you
> must
> 1\. add significant primary functionality to it in your programs;
> 2\. for any Distributable Code having a filename extension of .lib,
> distribute only the results of running such Distributable Code through a
> linker with your programs;
> [...]
> 5\. display your valid copyright notice on your programs; and
> 6\. indemnify, defend, and hold harmless Microsoft from any claims,
> including attorneys' fees, related to the distribution or use of your
> programs.

What the driver takes from the kit is two stub libraries, linked into
`pace-display.dll`: `iddcxstub.lib` and `WdfDriverStubUm.lib`. Nothing else
of the kit is shipped. The REDIST list names "the .lib files under"
`Lib\<version>\um\x64`, which holds `iddcxstub.lib` (in `iddcx\1.4`);
`WdfDriverStubUm.lib` is under `Lib\wdf\umdf\x64\2.25`, which the list does
not name. Every UMDF 2 driver links that stub, and the kit exists to build
drivers that are distributed, but the list's words do not cover it by name.
The maintainer decided to ship the driver in releases on that reading. A build
made with `--no-driver` leaves it out, and Add Screens on This Computer then
says that copy has no driver.

**Control Flow Guard is on**, and the build stops if the finished DLL lacks
it. The driver links the C runtime that Windows carries (`ucrt.lib`) rather
than the static one: the static library's objects list their call targets in
an older section (`.gfids$x`) that `lld-link` does not read, so a guarded DLL
built with it fails its first checked call as it loads.

## The Interface

Open the device interface `{738DC6F9-827D-4A8F-9E4E-F3CFCA23EBFC}`, then send
`IOCTL_PACE_DISPLAY_ADD` with the width, height and refresh rate. The answer
names the adapter and target, which `QueryDisplayConfig` turns into a monitor.
One handle holds one monitor. Closing the handle removes it, and so does the
program ending in any way, so a crashed host never leaves a monitor behind.

The system, administrators and whoever is signed in at the computer may open
it. Nobody on the network can.

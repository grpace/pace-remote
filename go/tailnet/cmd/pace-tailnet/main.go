// pace-tailnet is Pace Remote's built-in Tailscale node on a desktop: one
// process for a data folder, started by whichever Pace Remote program
// needs the tailnet first and shared by all of them (the host, the app,
// a viewer window, the `pace` command). It leaves when none of them
// holds it any longer.
//
//	pace-tailnet --dir FOLDER
//
// A computer's system service also opens a door for the account it was
// installed for (--door-socket and --door-uid, or --door-file on Windows):
// see ../../node/door.go.
//
// See ../../node for what it serves.
package main

import (
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"time"

	"paceremote.example/tailnet/node"
)

func main() {
	dir := flag.String("dir", "", "the tailnet folder: the node's identity, and node.json while it runs")
	socket := flag.String("door-socket", "", "a system service's: the Unix socket the owner's programs knock at")
	uid := flag.Int("door-uid", -1, "a system service's: the one account answered at --door-socket")
	file := flag.String("door-file", "", "a system service's, on Windows: the file the owner's programs read the door from")
	flag.Parse()
	if *dir == "" {
		fmt.Fprintln(os.Stderr, "pace-tailnet: name the tailnet folder with --dir. Pace Remote's programs start this by themselves.")
		os.Exit(2)
	}
	if err := os.MkdirAll(*dir, 0o700); err != nil {
		fmt.Fprintf(os.Stderr, "pace-tailnet: cannot make %s: %v\n", *dir, err)
		os.Exit(1)
	}
	// One node for a folder: two would be one tailnet device in two
	// places. The second to start leaves, and its program finds the first.
	held, err := lock(filepath.Join(*dir, "node.lock"))
	if err != nil {
		fmt.Fprintf(os.Stderr, "pace-tailnet: another one serves %s already (%v)\n", *dir, err)
		os.Exit(3)
	}
	defer held.Close()

	n, err := node.Open(*dir)
	if err != nil {
		fmt.Fprintf(os.Stderr, "pace-tailnet: %v\n", err)
		os.Exit(1)
	}
	if err := n.OpenDoor(node.Door{Socket: *socket, UID: *uid, File: *file}); err != nil {
		fmt.Fprintf(os.Stderr, "pace-tailnet: cannot open the door for the owner's programs: %v\n", err)
		n.Close()
		os.Exit(1)
	}
	n.OnQuit = func() {
		n.Close()
		held.Close()
		os.Exit(0)
	}
	go n.Serve()
	go leaveWhenReplaced(n)
	// The program that started this takes hold within moments. After the
	// last one lets go, a short wait covers one command following another.
	n.Unheld(30*time.Second, 20*time.Second)
	n.Close()
}

// leaveWhenReplaced ends this process once an update has put another
// program at its path. The programs holding it start the new one within
// seconds, so Tailscale's fixes reach a computer that never stops holding
// its node.
func leaveWhenReplaced(n *node.Node) {
	path, err := os.Executable()
	if err != nil {
		return
	}
	first, err := os.Stat(path)
	if err != nil {
		return
	}
	for {
		time.Sleep(30 * time.Second)
		now, err := os.Stat(path)
		// Gone for a moment is an update in the middle of its swap.
		if err == nil && !os.SameFile(first, now) {
			n.Close()
			os.Exit(0)
		}
	}
}
